//! Measures the bridge and two plain clients against the stand-in server.
//! `benchmarks/wlk/inference_bridge.py` runs it and collects the results.
//!
//! `serve SLOTS LATENCY_US WINDOW_US` prints the base URL and runs until killed.
//! `CLIENT PHASE COUNT URL` prints one JSON object. Clients: `bridge`, `naive`
//! (one task, one HTTP call, no limit) and `bounded` (the same behind a
//! semaphore). Phases: `burst`, `single` and `memory` (needs a server with no slots).

#[path = "../tests/support/mod.rs"]
mod support;

use futures::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use support::{Server, Settings, expected};
use tokio::{sync::Semaphore, time::Instant};
use wasmer_inference_bridge::{Bridge, Config, Params, Request};

const IN_FLIGHT: usize = 256;
const PROMPT_BYTES: usize = 1024;

#[derive(Clone)]
enum Client {
    Bridge(Arc<Bridge>, Params),
    Direct(reqwest::Client, String, Option<Arc<Semaphore>>),
}

impl Client {
    fn new(name: &str, url: &str) -> Self {
        let http = || reqwest::Client::builder().build().unwrap();
        let url = url.to_owned();
        let limit = Arc::new(Semaphore::new(IN_FLIGHT));
        match name {
            "bridge" => {
                let config = Config {
                    max_in_flight: IN_FLIGHT,
                    ..Config::new(url)
                };
                let params = Params::new(json!({"model": "stand-in"})).unwrap();
                Self::Bridge(Arc::new(Bridge::new(config).unwrap()), params)
            }
            "naive" => Self::Direct(http(), url, None),
            "bounded" => Self::Direct(http(), url, Some(limit)),
            other => panic!("unknown client {other}"),
        }
    }

    async fn ask(&self, prompt: &str) -> Result<String, String> {
        match self {
            Self::Bridge(bridge, params) => {
                let request = Request::text(params, prompt);
                let ticket = bridge.submit(request).await.map_err(|e| e.to_string())?;
                let answer = ticket.wait().await.map_err(|e| e.to_string())?;
                Ok(answer.text)
            }
            Self::Direct(http, url, limit) => {
                let _permit = match limit {
                    Some(limit) => Some(limit.acquire().await.unwrap()),
                    None => None,
                };
                let body = json!({"model": "stand-in", "prompt": prompt, "stream": false});
                let sent = http
                    .post(format!("{url}/completions"))
                    .body(body.to_string());
                let response = sent.send().await.map_err(root_cause)?;
                let bytes = response.bytes().await.map_err(root_cause)?;
                let answer: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
                Ok(answer["choices"][0]["text"].as_str().unwrap().to_owned())
            }
        }
    }
}

fn root_cause(error: reqwest::Error) -> String {
    let mut cause: &dyn std::error::Error = &error;
    while let Some(next) = cause.source() {
        cause = next;
    }
    cause.to_string()
}

fn prompt(world: usize) -> String {
    format!("{world:0PROMPT_BYTES$}")
}

fn percentiles(mut samples: Vec<Duration>) -> Value {
    samples.sort_unstable();
    let at = |p: usize| match samples.len() {
        0 => Value::Null,
        n => json!(samples[(n * p).div_ceil(100).max(1) - 1].as_secs_f64() * 1e6),
    };
    json!({"n": samples.len(), "p50_us": at(50), "p95_us": at(95), "p99_us": at(99)})
}

/// All worlds ask at once. Latency runs from the common start to each answer.
async fn burst(client: Client, worlds: usize, url: &str) -> Value {
    let started = Instant::now();
    let mut tasks = FuturesUnordered::new();
    for world in 0..worlds {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            let prompt = prompt(world);
            let answer = client.ask(&prompt).await;
            let took = started.elapsed();
            answer.map(|text| (took, text == expected(&prompt)))
        }));
    }
    let (mut times, mut wrong) = (Vec::new(), 0);
    let mut errors = BTreeMap::<String, usize>::new();
    while let Some(result) = tasks.next().await {
        match result.unwrap() {
            Ok((took, right)) => {
                times.push(took);
                wrong += usize::from(!right);
            }
            Err(error) => *errors.entry(error).or_default() += 1,
        }
    }
    let seconds = started.elapsed().as_secs_f64();
    let cpu_seconds = cpu_seconds();
    let calls = reqwest::get(url.replace("/v1", "/calls")).await.unwrap();
    let calls: usize = calls.text().await.unwrap().parse().unwrap();
    json!({
        "http_calls": calls,
        "seconds": seconds,
        "answers_per_second": times.len() as f64 / seconds,
        "latency": percentiles(times),
        "wrong_answers": wrong,
        "errors": errors,
        "cpu_seconds": cpu_seconds,
    })
}

/// One world, one request at a time.
async fn single(client: Client, count: usize) -> Value {
    let mut times = Vec::new();
    for turn in 0..count {
        let prompt = prompt(turn);
        let started = Instant::now();
        let answer = client.ask(&prompt).await.unwrap();
        times.push(started.elapsed());
        assert_eq!(answer, expected(&prompt));
    }
    // The first calls open connections and warm caches.
    json!({"latency": percentiles(times.split_off(count / 10))})
}

/// Parks all worlds on a server that never answers, then reads this process's memory.
async fn memory(client: Client, worlds: usize) -> Value {
    let ask = |world| {
        let client = client.clone();
        tokio::spawn(async move { client.ask(&prompt(world)).await })
    };
    let settle = || tokio::time::sleep(Duration::from_secs(5));
    let before = usage();
    let tasks: Vec<_> = (0..worlds).map(ask).collect();
    settle().await;
    let after = usage();
    let failed = tasks.iter().filter(|task| task.is_finished()).count();
    json!({
        "failed": failed,
        "before": before, "after": after,
        "sockets": std::fs::read_dir("/dev/fd").map(Iterator::count).unwrap_or_default(),
    })
}

fn cpu_seconds() -> f64 {
    // SAFETY: getrusage fills a zeroed struct of its own type.
    let usage = unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    seconds(usage.ru_utime) + seconds(usage.ru_stime)
}

#[cfg(target_os = "macos")]
fn usage() -> Value {
    // SAFETY: the buffer has the type that the V2 flavor fills, for this process.
    let info = unsafe {
        let mut info: libc::rusage_info_v2 = std::mem::zeroed();
        let buffer = (&raw mut info).cast();
        let status = libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, buffer);
        assert_eq!(status, 0);
        info
    };
    json!({"ri_phys_footprint": info.ri_phys_footprint, "rss": info.ri_resident_size})
}

#[cfg(not(target_os = "macos"))]
fn usage() -> Value {
    Value::Null
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["serve", slots, latency, window] => {
            let micros = |text: &str| Duration::from_micros(text.parse().unwrap());
            let (_server, url) = Server::start(Settings {
                slots: slots.parse().unwrap(),
                latency: micros(latency),
                window: micros(window),
                ..Settings::default()
            })
            .await;
            println!("{url}");
            std::future::pending::<()>().await;
        }
        [client, phase, count, url] => {
            let (client, count) = (Client::new(client, url), count.parse().unwrap());
            let result = match phase {
                "burst" => burst(client, count, url).await,
                "single" => single(client, count).await,
                "memory" => memory(client, count).await,
                other => panic!("unknown phase {other}"),
            };
            println!("{result}");
        }
        _ => panic!("see the comment at the top of this file"),
    }
}
