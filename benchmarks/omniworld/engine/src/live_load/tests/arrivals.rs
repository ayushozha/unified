//! A fixed round-robin schedule. Slow turns do not postpone later arrivals.
use serde_json::{Value, json};
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

pub(super) fn rate() -> Option<NonZeroU32> {
    std::env::var_os("UNIFIED_ARRIVALS_PER_SECOND").map(|s| {
        s.to_str()
            .expect("arrival rate")
            .parse()
            .expect("positive integer arrival rate")
    })
}

pub(super) fn schedule(
    rate: NonZeroU32,
    worker: usize,
    workers: usize,
    requests: usize,
) -> Vec<Duration> {
    assert!(worker < workers && requests.is_multiple_of(workers));
    (worker..requests)
        .step_by(workers)
        .map(|i| {
            let ns =
                u128::try_from(i).expect("request number") * 1_000_000_000 / u128::from(rate.get());
            Duration::from_nanos(ns.try_into().expect("arrival time fits in nanoseconds"))
        })
        .collect()
}

pub(super) fn wait_until(due: Instant) -> Instant {
    loop {
        let now = Instant::now();
        if now >= due {
            return now;
        }
        std::thread::sleep(due - now);
    }
}

pub(super) fn report(rate: NonZeroU32, waits: &[u64], service: &[[u64; 4]]) -> Value {
    assert_eq!(waits.len(), service.len());
    let totals: Vec<_> = waits
        .iter()
        .zip(service)
        .map(|(delay, s)| delay.checked_add(s[3]).expect("request latency"))
        .collect();
    let misses = [2u64, 5, 10, 20, 100].map(|ms| {
        let late = totals.iter().filter(|&&t| t > ms * 1_000_000).count();
        json!({"limit_ms":ms,"over":late})
    });
    let sum_ns = |samples: &[u64]| samples.iter().sum::<u64>();
    json!({
        "wait_ns":sum_ns(waits),
        "service_ns":service.iter().map(|t|t[3]).sum::<u64>(),
        "response_ns":sum_ns(&totals),
        "per_second":rate.get(),
        "wait":benchmark_latency::nanoseconds(waits).expect("arrival delays"),
        "response":benchmark_latency::nanoseconds(&totals).expect("complete requests"),
        "misses":misses
    })
}
