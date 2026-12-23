//! Steps per second and message latency, on the switch and on the host's loopback.
//! `benchmarks/wlk/multi_agent.py` runs it: `messages <arm> <agents> <mode> <count>`.
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, time::Duration, time::Instant};
use wasmer_multi_agent::{Config, Environment, Grant, SERVICE_PORT, Transport, World};
use wasmer_sdk::{PackageSource, Wasmer, WasmerConfig};

const SOURCE: &str = include_str!("worlds/messages.py");
/// Steps or laps run before the first one that counts.
const WARM_UP: usize = 20;

type Failure = Box<dyn std::error::Error>;

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [arm, agents, mode, count] = args.as_slice() else {
        return Err("expected <switch|loopback> <agents> <seeded|unseeded|ring> <count>".into());
    };
    let (agents, count): (usize, usize) = (agents.parse()?, count.parse()?);
    let var = |name| std::env::var_os(name).map(PathBuf::from).ok_or(name);
    let mut config = WasmerConfig::default();
    config.registry.offline = true;
    config.cache.root = var("MULTI_AGENT_CACHE")?;
    let client = Wasmer::with_config(config)?;
    let python = var("WASMER_TEST_FILES")?.join("examples/python--python@3.13.5.webc");
    let package = client.packages().load(PackageSource::path(python)).await?;

    let ring = mode == "ring";
    let flag = if ring { "False" } else { "True" };
    let role = |role| World::python(package.clone(), format!("{SOURCE}\nmain({role}, {flag})\n"));
    let names: Vec<_> = (0..agents).map(|i| format!("agent_{i}")).collect();
    let next = |i: usize| names[(i + 1) % agents].clone();
    let grant = |from: &str, to: String| Grant {
        from: from.into(),
        to,
        port: SERVICE_PORT,
        transport: Transport::Udp,
    };
    let grants = names
        .iter()
        .enumerate()
        .flat_map(|(i, name)| [grant(name, next(i)), grant(name, "referee".into())]);
    let config = Config {
        referee: role("Referee"),
        agents: names.iter().map(|n| (n.clone(), role("Agent"))).collect(),
        grants: grants.collect(),
        step_timeout: Duration::from_secs(120),
        start_timeout: Duration::from_secs(300),
    };
    let started = Instant::now();
    let mut env = match arm.as_str() {
        "switch" => Environment::new(&client, config).await?,
        "loopback" => Environment::on_host_loopback(&client, config).await?,
        _ => return Err("unknown arm".into()),
    };
    env.reset((mode == "seeded").then_some(1)).await?;
    let setup_ns = nanos(started);

    let mut result = json!({"setup_ns": setup_ns});
    if ring {
        let action = |i| json!({"next": next(i), "laps": WARM_UP + count, "first": i == 0});
        let step = env.step(actions(&names, action)).await?;
        let laps = step.agents["agent_0"].info["world"].as_array();
        let laps = laps.ok_or("the first agent failed")?;
        result["laps_ns"] = laps[WARM_UP..].into();
    } else {
        let mut steps = Vec::new();
        for number in 1..=WARM_UP + count {
            let action = |i| json!({"next": next(i), "heard": number > 1});
            let actions = actions(&names, action);
            let started = Instant::now();
            let step = env.step(actions).await?;
            steps.push(nanos(started));
            // Every message arrived, in this step at the referee and in the next at the peer.
            for (name, agent) in &step.agents {
                let heard = &agent.info.get("world").unwrap_or(&Value::Null);
                let expected = if number > 1 {
                    json!(number - 1)
                } else {
                    Value::Null
                };
                if agent.observation != json!(number * agents) || **heard != expected {
                    return Err(format!("{name} missed a message: {agent:?}").into());
                }
            }
        }
        result["steps_ns"] = steps.split_off(WARM_UP).into();
    }
    println!("{result}");
    // The harness reads this process's memory while every guest is alive.
    std::io::stdin().read_line(&mut String::new())?;
    env.close().await?;
    client.shutdown().await?;
    Ok(())
}

fn nanos(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn actions(names: &[String], action: impl Fn(usize) -> Value) -> BTreeMap<String, Value> {
    let actions = names.iter().enumerate();
    actions.map(|(i, name)| (name.clone(), action(i))).collect()
}
