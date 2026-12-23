//! RL-16: real Python guests, one sandbox each, on one virtual switch.
//!
//! The tests marked `ignore` need `examples/python--python@3.13.5.webc` of the pinned
//! wasmer-test-files under `$WASMER_TEST_FILES`:
//! `cargo test -p wasmer-multi-agent -- --include-ignored`.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use wasmer_multi_agent::{
    Config, DenialReason, Environment, Error, Fault, Grant, SERVICE_PORT, Step, Transport, World,
};
use wasmer_sdk::{Package, PackageSource, Wasmer, WasmerConfig};

const GATHER: &str = include_str!("../examples/worlds/gather.py");
const SCRAMBLE: &str = include_str!("../examples/worlds/scramble.py");
const NIM: &str = include_str!("../examples/worlds/nim.py");

async fn python() -> (Wasmer, Package) {
    let files = std::env::var_os("WASMER_TEST_FILES").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../wasmer-test-files"),
        PathBuf::from,
    );
    let mut config = WasmerConfig::default();
    config.registry.offline = true;
    // Kept between tests, so the guest is compiled once.
    config.cache.root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("multi-agent-cache");
    let client = Wasmer::with_config(config).unwrap();
    let source = PackageSource::path(files.join("examples/python--python@3.13.5.webc"));
    let package = client.packages().load(source).await.unwrap();
    (client, package)
}

fn udp(from: &str, to: &str) -> Grant {
    Grant {
        from: from.into(),
        to: to.into(),
        port: SERVICE_PORT,
        transport: Transport::Udp,
    }
}

/// `count` agents running `source`, each allowed to reach the referee and every other agent.
fn full_mesh(package: &Package, source: &str, count: usize) -> Config {
    let names: Vec<_> = (0..count).map(|i| format!("agent_{i}")).collect();
    let mut grants = Vec::new();
    for from in &names {
        grants.push(udp(from, "referee"));
        grants.extend(
            names
                .iter()
                .filter(|to| *to != from)
                .map(|to| udp(from, to)),
        );
    }
    let role = |role: &str| World::python(package.clone(), format!("{source}\nmain({role})\n"));
    Config {
        referee: role("Referee"),
        agents: names.into_iter().map(|n| (n, role("Agent"))).collect(),
        grants,
        step_timeout: Duration::from_secs(30),
        start_timeout: Duration::from_secs(300),
    }
}

fn all(env: &Environment, action: Value) -> BTreeMap<String, Value> {
    let agents = env.agents().into_iter();
    agents.map(|a| (a.to_owned(), action.clone())).collect()
}

/// Runs the scramble for its five rounds with fixed, unequal claims.
async fn scramble(env: &mut Environment, seed: u64) -> Vec<Step> {
    env.reset(Some(seed)).await.unwrap();
    let mut steps = Vec::new();
    while !env.agents().is_empty() {
        let actions = env.agents().into_iter().enumerate();
        let actions = actions
            .map(|(i, a)| (a.to_owned(), json!(i % 3 + 1)))
            .collect();
        steps.push(env.step(actions).await.unwrap());
    }
    steps
}

fn json_of(steps: &[Step]) -> String {
    serde_json::to_string(steps).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn cooperating_agents_share_what_they_know() {
    let (client, package) = python().await;
    for count in [2, 5] {
        let mut env = Environment::new(&client, full_mesh(&package, GATHER, count))
            .await
            .unwrap();
        env.reset(Some(3)).await.unwrap();
        // Nobody has heard anything when the first totals are reported.
        let first = env.step(all(&env, json!(1))).await.unwrap();
        assert_eq!(first.messages.len(), count * count, "{first:?}");
        assert!(
            first
                .agents
                .values()
                .all(|a| a.reward == -0.1 && !a.terminated)
        );
        let second = env.step(all(&env, json!(0))).await.unwrap();
        for (name, agent) in &second.agents {
            assert_eq!((agent.reward, agent.terminated), (1.0, true), "{second:?}");
            // Messages arrived in the order of the turns, whoever the receiver is.
            let turns = first.order.iter().filter(|sender| *sender != name);
            assert_eq!(
                agent.info["world"]["heard"],
                json!(turns.collect::<Vec<_>>())
            );
        }
        assert!(env.agents().is_empty());
        assert!(matches!(
            env.step(BTreeMap::new()).await,
            Err(Error::Step(_))
        ));
        env.close().await.unwrap();
    }
    client.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn a_seed_replays_message_order_outcomes_and_states() {
    let (client, package) = python().await;
    let mut first = Environment::new(&client, full_mesh(&package, SCRAMBLE, 5))
        .await
        .unwrap();
    let reference = scramble(&mut first, 11).await;
    assert_eq!(reference.len(), 5);
    for step in &reference {
        // The network saw the senders in the order of the turns, 5 messages each.
        let senders: Vec<_> = step.messages.iter().map(|m| m.from.clone()).collect();
        let expected: Vec<_> = step
            .order
            .iter()
            .flat_map(|name| std::iter::repeat_n(name.clone(), 5))
            .collect();
        assert_eq!(senders, expected);
        let rewards: f64 = step.agents.values().map(|a| a.reward).sum();
        assert!(rewards.abs() < 1e-9, "a zero-sum game: {step:?}");
        assert!(step.denials.is_empty() && step.dropped == 0);
    }
    assert!(reference.windows(2).any(|w| w[0].order != w[1].order));

    // The same environment again, and new sandboxes on a new switch.
    for _ in 0..3 {
        assert_eq!(
            json_of(&scramble(&mut first, 11).await),
            json_of(&reference)
        );
    }
    let mut second = Environment::new(&client, full_mesh(&package, SCRAMBLE, 5))
        .await
        .unwrap();
    assert_eq!(
        json_of(&scramble(&mut second, 11).await),
        json_of(&reference)
    );
    let other = scramble(&mut second, 12).await;
    assert_ne!(
        other.last().unwrap().digest,
        reference.last().unwrap().digest
    );
    assert!(
        other
            .iter()
            .zip(&reference)
            .any(|(a, b)| a.order != b.order)
    );
    first.close().await.unwrap();
    second.close().await.unwrap();
    client.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn one_agent_at_a_time_plays_a_turn_based_game() {
    let (client, package) = python().await;
    let mut env = Environment::new(&client, full_mesh(&package, NIM, 2))
        .await
        .unwrap();
    env.reset(Some(0)).await.unwrap();
    let mut last = None;
    // 10 stones: 2, 3, 1, 3, 1. The first player takes the last stone.
    for (turn, take) in [2, 3, 1, 3, 1].into_iter().enumerate() {
        let player = format!("agent_{}", turn % 2);
        let step = env
            .step(BTreeMap::from([(player.clone(), json!(take))]))
            .await
            .unwrap();
        assert_eq!(step.order, std::slice::from_ref(&player));
        // The player's own count agrees with the referee's: it heard its rival's moves.
        let agent = &step.agents[&player];
        assert_eq!(agent.info["world"]["stones"], agent.observation);
        last = Some(step);
    }
    let last = last.unwrap();
    assert_eq!(last.agents["agent_0"].reward, 1.0);
    assert_eq!(last.agents["agent_1"].reward, -1.0);
    assert!(env.agents().is_empty());
    env.close().await.unwrap();
    client.shutdown().await.unwrap();
}

/// Each probe is `[name, function, address, port]` and reports `ok` or the error's name.
const PROBER: &str = r#"
import errno, socket
from unified_agents import run

def attempt(probe, address, port):
    try:
        return probe(address, port) or "ok"
    except OSError as e:
        return errno.errorcode.get(e.errno, type(e).__name__)

def tcp(address, port):
    # Blocking: a refusal after a connect with a timeout reads as success in this guest.
    with socket.socket() as s:
        s.connect((address, port))

def udp(address, port):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.sendto(b'"probe"', (address, port))

def pose(address, port):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.bind((address, port))
        s.sendto(b'"forged"', REFEREE)

def resolve(address, port):
    socket.getaddrinfo("example.com", 80)

def raw(address, family):
    socket.socket(family, socket.SOCK_RAW, 0).close()

class Agent:
    def reset(self, net, seed):
        global REFEREE
        REFEREE = net.peers["referee"]
    def act(self, step, action):
        return {name: attempt(globals()[f], a, p) for name, f, a, p in action}

class Referee:
    def reset(self, net, seed, agents):
        self.socket = net.socket
        return {a: None for a in agents}
    def resolve(self, step, order, lost):
        # The raw queue, with addresses that belong to no peer.
        heard = []
        self.socket.setblocking(False)
        while True:
            try:
                data, address = self.socket.recvfrom(100)
            except BlockingIOError:
                break
            heard.append([data.decode(), address[0]])
        return {a: {"observation": heard} for a in order}

def main(role):
    run(role())
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn an_agent_reaches_only_what_it_was_granted() {
    let (client, package) = python().await;
    // A host service, on every address the host has.
    let host = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
    host.set_nonblocking(true).unwrap();
    let port = host.local_addr().unwrap().port();

    let mut config = full_mesh(&package, PROBER, 3);
    // agent_0 may reach the referee and agent_1 over UDP. agent_2 may reach nothing.
    config.grants = vec![udp("agent_0", "referee"), udp("agent_0", "agent_1")];
    let mut env = Environment::new(&client, config).await.unwrap();
    // No seed: every world may send at any time, so only the grants can refuse.
    env.reset(None).await.unwrap();
    let refused = [
        ("other_port", "udp", "10.77.0.3", 7001),
        ("other_transport", "tcp", "10.77.0.3", 7000),
        ("ungranted_peer", "udp", "10.77.0.4", 7000),
        ("ungranted_peer_tcp", "tcp", "10.77.0.4", 7000),
        ("ungranted_ephemeral_tcp", "tcp", "10.77.0.4", 40000),
        ("broadcast", "udp", "10.77.0.255", 7000),
        ("host_alias", "tcp", "10.0.2.2", port),
        ("metadata", "tcp", "169.254.169.254", 80),
        ("internet", "tcp", "198.51.100.7", 443),
        ("pose_as_peer", "pose", "10.77.0.3", 7000),
        ("netlink", "raw", "", 16),
        ("packet", "raw", "", 17),
        ("raw_ip", "raw", "", 2),
        ("dns", "resolve", "", 0),
        ("host_through_loopback", "tcp", "127.0.0.1", port),
    ];
    let mut probes = refused.to_vec();
    probes.push(("granted_referee", "udp", "10.77.0.1", 7000));
    probes.push(("granted_peer", "udp", "10.77.0.3", 7000));
    let actions = BTreeMap::from([
        ("agent_0".to_owned(), json!(probes)),
        (
            "agent_2".to_owned(),
            json!([("referee", "udp", "10.77.0.1", 7000)]),
        ),
    ]);
    let step = env.step(actions).await.unwrap();
    let seen = &step.agents["agent_0"].info["world"];
    for (name, ..) in refused {
        assert_ne!(seen[name], "ok", "{name}: {seen:#}");
    }
    assert_eq!(
        (&seen["granted_referee"], &seen["granted_peer"]),
        (&json!("ok"), &json!("ok"))
    );
    assert_eq!(step.agents["agent_2"].info["world"]["referee"], "EPERM");
    // One datagram reached the referee, from its real sender.
    assert_eq!(
        step.agents["agent_0"].observation,
        json!([["\"probe\"", "10.77.0.2"]])
    );
    assert!(
        step.denials
            .iter()
            .all(|d| d.reason == DenialReason::NotGranted)
    );
    assert!(matches!(host.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    env.close().await.unwrap();
    client.shutdown().await.unwrap();
}

/// Agents that follow an order given as their action.
const UNRULY: &str = r#"
import os, sys, time
from unified_agents import run

class Agent:
    def reset(self, net, seed):
        self.net = net
    def act(self, step, action):
        if action == "crash":
            raise RuntimeError("deliberate")
        if action == "exit":
            os._exit(7)
        if action == "hang":
            time.sleep(3600)
        if action == "spin":
            while True: pass
        if action == "garbage":
            os.write(1, b"not json\n")
        if action == "flood":
            os.write(1, b"x" * (2 << 20))
        if action == "print":
            print("this is not a reply")
        if action == "early":
            # Straight to the socket, ahead of its turn.
            try:
                self.net.socket.sendto(b'"early"', self.net.peers["referee"])
                return "sent"
            except PermissionError:
                return "refused"
        if action == "malformed":
            referee = self.net.peers["referee"]
            deep = b'["]",' * 10000
            self.net._pending += [(b"\xff{", referee), (b"[" * 60000, referee), (deep, referee)]
            # Wide is not deep.
            self.net.send("referee", [[]] * 1000)
        if action == "hang_in_turn":
            self.net.flush = lambda: time.sleep(3600)
        self.net.send("referee", action)

class Referee:
    def reset(self, net, seed, agents):
        self.net = net
        return {a: None for a in agents}
    def resolve(self, step, order, lost):
        heard = self.net.receive()
        if ["die"] in [[m] for _, m in heard]:
            sys.exit(3)
        return {a: {"observation": [heard, lost], "reward": 1} for a in order if a not in lost}

def main(role):
    run(role())
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn a_failing_agent_is_truncated_and_the_others_go_on() {
    let (client, package) = python().await;
    let deadline = Duration::from_secs(2);
    let mut config = full_mesh(&package, UNRULY, 3);
    config.step_timeout = deadline;
    let mut env = Environment::new(&client, config).await.unwrap();
    for (order, fault) in [
        ("crash", "crashed"),
        ("exit", "crashed"),
        ("hang", "timed_out"),
        ("spin", "timed_out"),
        ("hang_in_turn", "timed_out"),
        ("garbage", "protocol"),
        ("flood", "protocol"),
    ] {
        // A reset brings a failed world back.
        env.reset(Some(1)).await.unwrap();
        let mut actions = all(&env, json!("hello"));
        actions.insert("agent_1".into(), json!(order));
        let started = Instant::now();
        let step = env.step(actions).await.unwrap();
        let took = started.elapsed();
        assert!(
            took < deadline + Duration::from_secs(5),
            "{order} held the step for {took:?}"
        );
        let failed = &step.agents["agent_1"];
        assert_eq!(failed.info["fault"], fault, "{order}: {failed:?}");
        assert_eq!(
            (failed.reward, failed.truncated, failed.terminated),
            (0.0, true, false)
        );
        for name in ["agent_0", "agent_2"] {
            let agent = &step.agents[name];
            assert_eq!(
                (agent.reward, agent.truncated),
                (1.0, false),
                "{order}: {agent:?}"
            );
            assert_eq!(agent.observation[0].as_array().unwrap().len(), 2, "{order}");
            assert_eq!(agent.observation[1], json!(["agent_1"]));
        }
        assert_eq!(env.agents(), ["agent_0", "agent_2"]);
        if order == "crash" {
            let message = failed.info["message"].as_str().unwrap();
            assert!(message.contains("RuntimeError: deliberate"), "{message}");
        }
        // The survivors keep playing, and the lost agent cannot be asked to.
        env.step(all(&env, json!("hello"))).await.unwrap();
        let lost = BTreeMap::from([("agent_1".to_owned(), json!("hello"))]);
        assert!(matches!(env.step(lost).await, Err(Error::Step(_))));
    }
    // What a guest prints is not a reply.
    env.reset(Some(1)).await.unwrap();
    let step = env.step(all(&env, json!("print"))).await.unwrap();
    assert!(step.agents.values().all(|a| !a.truncated));

    // Nor can an agent stop the referee with a message that json cannot read.
    let mut actions = all(&env, json!("hello"));
    actions.insert("agent_1".into(), json!("malformed"));
    let step = env.step(actions).await.unwrap();
    assert_eq!(step.messages.len(), 7);
    assert_eq!(
        step.agents["agent_0"].observation[0]
            .as_array()
            .unwrap()
            .len(),
        4
    );

    // Without a referee there is no outcome, until the next reset.
    let died = env.step(all(&env, json!("die"))).await;
    assert!(
        matches!(died, Err(Error::Referee(Fault::Crashed(_)))),
        "{died:?}"
    );
    assert!(matches!(
        env.step(all(&env, json!("hello"))).await,
        Err(Error::Step(_))
    ));
    env.reset(Some(1)).await.unwrap();
    env.step(all(&env, json!("hello"))).await.unwrap();
    env.close().await.unwrap();
    client.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn a_step_ends_when_no_agent_answers_and_when_its_caller_gives_up() {
    let (client, package) = python().await;
    let mut config = full_mesh(&package, UNRULY, 4);
    config.step_timeout = Duration::from_secs(2);
    let mut env = Environment::new(&client, config).await.unwrap();
    env.reset(Some(1)).await.unwrap();
    let started = Instant::now();
    // More spinning guests than the runtime has threads.
    let step = env.step(all(&env, json!("spin"))).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "{:?}",
        started.elapsed()
    );
    assert!(step.agents.values().all(|a| a.info["fault"] == "timed_out"));
    assert!(env.agents().is_empty());

    // The caller drops the step while every agent owes a reply.
    env.reset(Some(1)).await.unwrap();
    let actions = all(&env, json!("hang"));
    let abandoned = tokio::time::timeout(Duration::from_millis(200), env.step(actions)).await;
    assert!(abandoned.is_err());
    let next = all(&env, json!("hello"));
    assert!(next.is_empty(), "the episode is over");
    env.reset(Some(1)).await.unwrap();
    let step = env.step(all(&env, json!("hello"))).await.unwrap();
    assert!(step.agents.values().all(|a| a.reward == 1.0), "{step:?}");
    env.close().await.unwrap();
    client.shutdown().await.unwrap();
}

/// A namespace has its policy already, so the sandbox's own rules must not be dropped quietly.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn a_namespace_takes_no_second_policy() {
    #[derive(Debug)]
    struct Nothing;
    impl wasmer_sdk::NetworkRules for Nothing {
        fn allows_socket(&self, _: std::net::SocketAddr, _: wasmer_sdk::Direction) -> bool {
            false
        }
        fn allows_domain(&self, _: &str) -> bool {
            false
        }
        fn resolved_domain(&self, _: &str, _: &[std::net::IpAddr]) {}
    }
    let (client, package) = python().await;
    let switch = wlk_vnet_switch::Switch::new(Default::default()).unwrap();
    let net = switch.network("192.0.2.1".parse().unwrap(), 24).unwrap();
    let network = wasmer_sdk::net::Network::namespace(net);
    let sandbox = client
        .sandboxes()
        .create()
        .package(package)
        .network(network);
    let refused = sandbox.network_rules(std::sync::Arc::new(Nothing)).await;
    assert!(matches!(
        refused,
        Err(wasmer_sdk::Error::InvalidArgument { .. })
    ));
    client.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn a_seeded_step_refuses_datagrams_sent_out_of_turn() {
    let (client, package) = python().await;
    let mut env = Environment::new(&client, full_mesh(&package, UNRULY, 2))
        .await
        .unwrap();
    env.reset(Some(5)).await.unwrap();
    let step = env.step(all(&env, json!("early"))).await.unwrap();
    assert!(step.messages.is_empty());
    assert_eq!(step.denials.len(), 2);
    assert!(
        step.denials
            .iter()
            .all(|d| d.reason == DenialReason::OutOfTurn)
    );
    assert!(step.agents.values().all(|a| a.info["world"] == "refused"));

    env.reset(None).await.unwrap();
    let step = env.step(all(&env, json!("early"))).await.unwrap();
    assert_eq!(step.messages.len(), 2);
    assert!(step.agents.values().all(|a| a.info["world"] == "sent"));
    env.close().await.unwrap();
    client.shutdown().await.unwrap();
}

/// An agent serves one TCP connection and answers in capitals.
const SHOUT: &str = r#"
import socket, threading
from unified_agents import run

class Agent:
    def reset(self, net, seed):
        self.net = net
        if not hasattr(self, "listener"):
            self.listener = socket.create_server((net.socket.getsockname()[0], 7100))
    def act(self, step, action):
        if action == "serve":
            with self.listener.accept()[0] as client:
                client.sendall(client.recv(100).upper())
            return None
        try:
            with socket.create_connection((self.net.peers[action][0], 7100), timeout=10) as s:
                s.sendall(b"hello")
                return s.recv(100).decode()
        except OSError as e:
            return type(e).__name__

class Referee:
    def reset(self, net, seed, agents):
        return {a: None for a in agents}
    def resolve(self, step, order, lost):
        return {a: {} for a in order}

def main(role):
    run(role())
"#;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn a_tcp_grant_works_in_one_direction() {
    let (client, package) = python().await;
    let mut config = full_mesh(&package, SHOUT, 2);
    config.grants = vec![Grant {
        from: "agent_0".into(),
        to: "agent_1".into(),
        port: 7100,
        transport: Transport::Tcp,
    }];
    let mut env = Environment::new(&client, config).await.unwrap();
    env.reset(None).await.unwrap();
    let step = env
        .step(BTreeMap::from([
            ("agent_0".to_owned(), json!("agent_1")),
            ("agent_1".to_owned(), json!("serve")),
        ]))
        .await
        .unwrap();
    assert_eq!(step.agents["agent_0"].info["world"], "HELLO", "{step:?}");
    let back = BTreeMap::from([("agent_1".to_owned(), json!("agent_0"))]);
    let step = env.step(back).await.unwrap();
    assert_eq!(
        step.agents["agent_1"].info["world"], "PermissionError",
        "{step:?}"
    );
    env.close().await.unwrap();
    client.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs Python guests from WASMER_TEST_FILES"]
async fn an_impossible_environment_is_refused() {
    let (client, package) = python().await;
    let valid = full_mesh(&package, GATHER, 2);
    let refused = async |change: fn(&mut Config)| {
        let mut config = valid.clone();
        change(&mut config);
        matches!(
            Environment::new(&client, config).await,
            Err(Error::Config(_))
        )
    };
    assert!(refused(|c| c.agents.clear()).await);
    assert!(refused(|c| c.agents[1].0 = "agent_0".into()).await);
    assert!(refused(|c| c.agents[0].0 = "referee".into()).await);
    assert!(refused(|c| c.agents[0].0.clear()).await);
    assert!(refused(|c| c.grants[0].to = "nobody".into()).await);
    assert!(refused(|c| c.step_timeout = Duration::ZERO).await);
    assert!(
        refused(|c| {
            let agent = c.agents[0].1.clone();
            c.agents = (0..254).map(|i| (i.to_string(), agent.clone())).collect();
        })
        .await
    );
    // Before the first reset there is no episode to step.
    let mut env = Environment::new(&client, valid).await.unwrap();
    let early = BTreeMap::from([("agent_0".to_owned(), json!(1))]);
    assert!(matches!(env.step(early).await, Err(Error::Step(_))));
    env.close().await.unwrap();
    client.shutdown().await.unwrap();
}
