//! The step coordinator.
use crate::{
    Denial, Error, Fault, Grant, MAX_AGENTS, Message, REFEREE, SERVICE_PORT, World,
    grants::{Link, Peer, Traffic, Turns},
    seat::Seat,
};
use futures::future::{join_all, try_join_all};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::time::Instant;
use wasmer_sdk::{SandboxBuilder, Wasmer, net::Network};
use wlk_vnet_switch::Switch;

/// The switch's subnet. The referee has the first address, agents the ones after it.
const SUBNET: [u8; 3] = [10, 77, 0];
const PREFIX: u8 = 24;
/// The referee's index among the seats; agent `i` is seat `i + 1`.
const REFEREE_SEAT: usize = 0;

#[derive(Clone, Debug)]
pub struct Config {
    pub referee: World,
    /// Agents by name, in the order the environment lists them.
    pub agents: Vec<(String, World)>,
    /// Everything a world may reach outside itself. Empty means nothing.
    pub grants: Vec<Grant>,
    /// How long all agents together have to act, and each world to take its turn.
    pub step_timeout: Duration,
    /// How long worlds have to start or reset. The first start compiles the guest.
    pub start_timeout: Duration,
}

/// One agent's outcome.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AgentStep {
    pub observation: Value,
    pub reward: f64,
    pub terminated: bool,
    pub truncated: bool,
    /// The referee's `info`, with what the agent's own world returned under `world` and a
    /// failure of that world under `fault`.
    pub info: Map<String, Value>,
}

/// The outcome of one step.
#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub number: u64,
    /// The order in which the acting agents had their turn to send.
    pub order: Vec<String>,
    /// What the network admitted, in order. Without a seed the order is the host's.
    pub messages: Vec<Message>,
    pub denials: Vec<Denial>,
    /// Entries left out of `messages` and `denials` because a world sent too many.
    pub dropped: u64,
    /// Every agent that was live when the step began and that the referee reported on.
    pub agents: BTreeMap<String, AgentStep>,
    /// SHA-256 over the episode so far: orders, messages, outcomes and world states.
    pub digest: String,
}

/// What a referee returns for one agent.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Verdict {
    observation: Value,
    reward: f64,
    terminated: bool,
    truncated: bool,
    info: Map<String, Value>,
}

struct Episode {
    seed: Option<u64>,
    step: u64,
    live: BTreeSet<String>,
    digest: [u8; 32],
}

/// A referee and its agents, each in a sandbox of its own.
pub struct Environment {
    seats: Vec<Seat>,
    names: Vec<String>,
    addresses: BTreeMap<String, SocketAddr>,
    listen: Vec<SocketAddr>,
    turns: Arc<Turns>,
    step_timeout: Duration,
    start_timeout: Duration,
    /// `None` before the first reset, and after a step that did not complete.
    episode: Option<Episode>,
}

fn address(seat: usize) -> Option<IpAddr> {
    let host = u8::try_from(seat + 1).ok()?;
    let [a, b, c] = SUBNET;
    Some(Ipv4Addr::new(a, b, c, host).into())
}

fn check(config: &Config) -> Result<(), Error> {
    let bad = |message: String| Err(Error::Config(message));
    if config.agents.is_empty() || config.agents.len() > MAX_AGENTS {
        return bad(format!("expected 1 to {MAX_AGENTS} agents"));
    }
    if config.step_timeout.is_zero() || config.start_timeout.is_zero() {
        return bad("deadlines must be positive".into());
    }
    let mut names = BTreeSet::from([REFEREE]);
    for (name, _) in &config.agents {
        if name.is_empty() || !names.insert(name) {
            return bad(format!("agent name `{name}` is empty or taken"));
        }
    }
    for grant in &config.grants {
        for name in [&grant.from, &grant.to] {
            if !names.contains(name.as_str()) {
                return bad(format!("a grant names `{name}`, which is not a world"));
            }
        }
    }
    Ok(())
}

impl Environment {
    /// Creates every sandbox on a new switch. Guests start at the first [`Self::reset`].
    pub async fn new(client: &Wasmer, config: Config) -> Result<Self, Error> {
        check(&config)?;
        let switch = Switch::new(wlk_vnet_switch::Config::default())?;
        let turns = Turns::new();
        let names: Vec<_> = std::iter::once(REFEREE)
            .chain(config.agents.iter().map(|(name, _)| name.as_str()))
            .collect();
        let hosts: BTreeMap<_, _> = names
            .iter()
            .enumerate()
            .filter_map(|(seat, name)| Some((*name, address(seat)?)))
            .collect();
        let mut builders = Vec::with_capacity(names.len());
        let mut listen = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let address = hosts[name];
            let link = Link {
                index,
                name: (*name).into(),
                address,
                reaches: config
                    .grants
                    .iter()
                    .filter(|g| g.from == *name)
                    .map(|g| Peer {
                        name: g.to.clone(),
                        address: hosts[g.to.as_str()],
                        port: g.port,
                        transport: g.transport,
                    })
                    .collect(),
                accepts: config
                    .grants
                    .iter()
                    .filter(|g| g.to == *name && g.transport == crate::Transport::Tcp)
                    .map(|g| hosts[g.from.as_str()])
                    .collect(),
                turns: turns.clone(),
            };
            let net = switch.network_with_policy(address, PREFIX, Some(Arc::new(link)))?;
            builders.push(client.sandboxes().create().network(Network::namespace(net)));
            listen.push(SocketAddr::new(address, SERVICE_PORT));
        }
        let addresses = listen.clone();
        Self::assemble(config, builders, listen, addresses, turns).await
    }

    /// The benchmark's baseline: the same worlds over UDP sockets of the host's loopback.
    /// There is no switch, no grant is enforced and any process of the host can take part.
    #[cfg(feature = "host-baseline")]
    pub async fn on_host_loopback(client: &Wasmer, config: Config) -> Result<Self, Error> {
        check(&config)?;
        // The guest's name for the host's loopback.
        let gateway = wlk_vnet::NetConfig::host_default()
            .host_loopback_alias
            .ok_or_else(|| Error::Config("the host network has no loopback alias".into()))?;
        let mut builders = Vec::new();
        let mut addresses = Vec::new();
        // Held together until all are chosen, so that no port is given out twice.
        let free = (0..=config.agents.len())
            .map(|_| std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)))
            .collect::<Result<Vec<_>, _>>()?;
        for socket in free {
            let free = socket.local_addr()?;
            builders.push(
                client
                    .sandboxes()
                    .create()
                    .network(Network::host())
                    .publish(free, SERVICE_PORT, wasmer_sdk::PortProtocol::Udp),
            );
            addresses.push(SocketAddr::new(gateway, free.port()));
        }
        let listen = vec![SocketAddr::from(([0, 0, 0, 0], SERVICE_PORT)); addresses.len()];
        Self::assemble(config, builders, listen, addresses, Turns::new()).await
    }

    async fn assemble(
        config: Config,
        builders: Vec<SandboxBuilder>,
        listen: Vec<SocketAddr>,
        addresses: Vec<SocketAddr>,
        turns: Arc<Turns>,
    ) -> Result<Self, Error> {
        let names: Vec<_> = config.agents.iter().map(|(name, _)| name.clone()).collect();
        let worlds = std::iter::once((REFEREE.to_owned(), config.referee)).chain(config.agents);
        let addresses = std::iter::once(REFEREE)
            .chain(names.iter().map(String::as_str))
            .map(str::to_owned)
            .zip(addresses)
            .collect();
        let seats = worlds
            .zip(builders)
            .map(|((name, world), builder)| Seat::new(name, world, builder));
        Ok(Self {
            seats: try_join_all(seats).await?,
            names,
            addresses,
            listen,
            turns,
            step_timeout: config.step_timeout,
            start_timeout: config.start_timeout,
            episode: None,
        })
    }

    /// Every agent, in the order of the configuration.
    #[must_use]
    pub fn possible_agents(&self) -> &[String] {
        &self.names
    }

    /// The agents that can still act, in the same order.
    #[must_use]
    pub fn agents(&self) -> Vec<&str> {
        let live = self.episode.as_ref().map(|e| &e.live);
        let is_live = |n: &&String| live.is_some_and(|l| l.contains(*n));
        self.names
            .iter()
            .filter(is_live)
            .map(String::as_str)
            .collect()
    }

    /// Starts an episode and returns each agent's first observation. Worlds that died are
    /// started again. With a seed, message order and every world's own seed follow from it.
    pub async fn reset(&mut self, seed: Option<u64>) -> Result<BTreeMap<String, Value>, Error> {
        self.episode = None;
        self.turns.close();
        let deadline = Instant::now() + self.start_timeout;
        let requests: Vec<_> = self
            .seats
            .iter()
            .zip(&self.listen)
            .map(|(seat, listen)| {
                let peers: BTreeMap<_, _> = self
                    .addresses
                    .iter()
                    .filter(|(name, _)| **name != seat.name)
                    .map(|(name, a)| (name, (a.ip(), a.port())))
                    .collect();
                json!({
                    "op": "reset",
                    "seed": seed.map(|s| derive(s, 0, &seat.name).0),
                    "listen": (listen.ip(), listen.port()),
                    "peers": peers,
                })
            })
            .collect();
        let (referee, agents) = self.seats.split_at_mut(1);
        let referee = &mut referee[REFEREE_SEAT];
        // The agents first: the referee may talk to them only in later steps.
        let starts = agents
            .iter_mut()
            .zip(&requests[1..])
            .map(|(seat, request)| async {
                seat.start(deadline).await?;
                let agent = seat.name.clone();
                let reply = seat.ask(request, deadline).await;
                reply.map_err(|fault| Error::Start { agent, fault })
            });
        let replies = try_join_all(starts).await?;
        referee.start(deadline).await?;
        let mut request = requests[REFEREE_SEAT].clone();
        request["agents"] = json!(self.names);
        let mut reply = referee
            .ask(&request, deadline)
            .await
            .map_err(Error::Referee)?;
        let observations: BTreeMap<String, Value> =
            serde_json::from_value(reply["observations"].take())
                .map_err(|e| Error::Referee(Fault::Protocol(e.to_string())))?;
        if !observations
            .keys()
            .eq(self.names.iter().collect::<BTreeSet<_>>())
        {
            let fault = Fault::Protocol("reset must return one observation per agent".into());
            return Err(Error::Referee(fault));
        }
        self.turns.take();
        let states: Vec<_> = replies
            .iter()
            .chain([&reply])
            .map(|r| &r["digest"])
            .collect();
        self.episode = Some(Episode {
            seed,
            step: 0,
            live: self.names.iter().cloned().collect(),
            digest: chain([0; 32], &json!([seed, observations, states])),
        });
        Ok(observations)
    }

    /// Runs one step for the agents in `actions`: all of them for simultaneous moves, one of
    /// them for turn-based play.
    ///
    /// They act at once, then send in turn, then the referee decides. An agent whose world
    /// fails is truncated with a fault and the others go on. After an error, or if the
    /// returned future is dropped early, reset before the next step.
    pub async fn step(&mut self, actions: BTreeMap<String, Value>) -> Result<Step, Error> {
        let Some(mut episode) = self.episode.take() else {
            return Err(Error::Step("reset first".into()));
        };
        let unknown = actions.keys().find(|name| !episode.live.contains(*name));
        if actions.is_empty() || unknown.is_some() {
            self.episode = Some(episode);
            return Err(Error::Step(match unknown {
                Some(name) => format!("`{name}` is not a live agent"),
                None => "no agent acts".into(),
            }));
        }
        episode.step += 1;
        let number = episode.step;
        let (referee, agents) = self.seats.split_at_mut(1);
        let referee = &mut referee[REFEREE_SEAT];
        let mut acting: Vec<_> = agents
            .iter_mut()
            .enumerate()
            .filter(|(_, seat)| actions.contains_key(&seat.name))
            .collect();
        if let Some(seed) = episode.seed {
            acting.sort_by_cached_key(|(_, seat)| derive(seed, number, &seat.name));
        } else {
            self.turns.open();
        }
        let order: Vec<_> = acting.iter().map(|(_, seat)| seat.name.clone()).collect();
        let mut faults = BTreeMap::new();
        let mut infos = BTreeMap::new();
        let mut states = Vec::new();

        let deadline = Instant::now() + self.step_timeout;
        let acts = acting.iter_mut().map(|(_, seat)| {
            let request = json!({"op": "act", "step": number, "action": actions[&seat.name]});
            async move { (seat.name.clone(), seat.ask(&request, deadline).await) }
        });
        for (name, reply) in join_all(acts).await {
            match reply {
                Ok(mut reply) => {
                    infos.insert(name, reply["info"].take());
                }
                Err(fault) => {
                    faults.insert(name, fault);
                }
            }
        }

        let send = json!({"op": "send"});
        let sending = acting.into_iter().filter(|(_, seat)| seat.is_live());
        let replies = if episode.seed.is_some() {
            let mut replies = Vec::new();
            for (agent, seat) in sending {
                self.turns.give(agent + 1);
                let deadline = Instant::now() + self.step_timeout;
                replies.push((seat.name.clone(), seat.ask(&send, deadline).await));
            }
            self.turns.give(REFEREE_SEAT);
            replies
        } else {
            let deadline = Instant::now() + self.step_timeout;
            let sends = sending.map(|(_, seat)| {
                let send = &send;
                async move { (seat.name.clone(), seat.ask(send, deadline).await) }
            });
            join_all(sends).await
        };
        for (name, reply) in replies {
            match reply {
                Ok(mut reply) => states.push(reply["digest"].take()),
                Err(fault) => {
                    faults.insert(name, fault);
                }
            }
        }

        let request = json!({
            "op": "resolve",
            "step": number,
            "order": order,
            "lost": faults.keys().collect::<Vec<_>>(),
        });
        let deadline = Instant::now() + self.step_timeout;
        let reply = referee.ask(&request, deadline).await;
        self.turns.close();
        let mut reply = reply.map_err(Error::Referee)?;
        states.push(reply["digest"].take());
        let agents = outcomes(
            reply["results"].take(),
            &episode.live,
            &order,
            infos,
            &faults,
        )
        .map_err(|message| Error::Referee(Fault::Protocol(message)))?;
        episode.live.retain(|name| {
            agents
                .get(name)
                .is_none_or(|a| !(a.terminated || a.truncated))
        });
        let Traffic {
            messages,
            denials,
            dropped,
        } = self.turns.take();
        let summary = json!([number, order, messages, denials, dropped, agents, states]);
        episode.digest = chain(episode.digest, &summary);
        let digest = hex(&episode.digest);
        self.episode = Some(episode);
        Ok(Step {
            number,
            order,
            messages,
            denials,
            dropped,
            agents,
            digest,
        })
    }

    /// Stops every guest and closes the sandboxes.
    pub async fn close(mut self) -> Result<(), Error> {
        try_join_all(self.seats.iter_mut().map(Seat::close)).await?;
        Ok(())
    }
}

/// The referee's verdicts, with failed worlds truncated whatever the referee said.
fn outcomes(
    results: Value,
    live: &BTreeSet<String>,
    order: &[String],
    mut infos: BTreeMap<String, Value>,
    faults: &BTreeMap<String, Fault>,
) -> Result<BTreeMap<String, AgentStep>, String> {
    let mut verdicts: BTreeMap<String, Verdict> =
        serde_json::from_value(results).map_err(|e| e.to_string())?;
    if let Some(name) = verdicts.keys().find(|name| !live.contains(*name)) {
        return Err(format!("a result for `{name}`, which is not a live agent"));
    }
    for name in order {
        if faults.contains_key(name) {
            verdicts.entry(name.clone()).or_default();
        } else if !verdicts.contains_key(name) {
            return Err(format!("no result for `{name}`, which acted"));
        }
    }
    Ok(verdicts
        .into_iter()
        .map(|(name, mut verdict)| {
            if let Some(world) = infos.remove(&name).filter(|info| !info.is_null()) {
                verdict.info.insert("world".into(), world);
            }
            let fault = faults.get(&name);
            if let Some(fault) = fault {
                verdict.info.insert("fault".into(), fault.kind().into());
                verdict
                    .info
                    .insert("message".into(), fault.to_string().into());
            }
            let step = AgentStep {
                observation: verdict.observation,
                reward: if fault.is_some() { 0.0 } else { verdict.reward },
                terminated: verdict.terminated,
                truncated: verdict.truncated || fault.is_some(),
                info: verdict.info,
            };
            (name, step)
        })
        .collect())
}

/// A number that depends only on its inputs: a world's own seed at step 0, its place in the
/// sending order after that. The name settles ties.
fn derive(seed: u64, step: u64, name: &str) -> (u64, String) {
    let mut hash = Sha256::new();
    hash.update(seed.to_le_bytes());
    hash.update(step.to_le_bytes());
    hash.update(name);
    let bytes: [u8; 32] = hash.finalize().into();
    let number = bytes[..8].iter().fold(0, |n, b| n << 8 | u64::from(*b));
    (number, name.to_owned())
}

fn chain(previous: [u8; 32], entry: &Value) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(previous);
    hash.update(entry.to_string());
    hash.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
