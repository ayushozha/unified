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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_workers_share_one_clock_without_rounding_drift() {
        let rate = NonZeroU32::new(3).unwrap();
        let mut all: Vec<_> = (0..4).flat_map(|id| schedule(rate, id, 4, 12)).collect();
        all.sort_unstable();
        let actual: Vec<_> = all.iter().map(Duration::as_nanos).collect();
        assert_eq!(actual.len(), 12);
        for (i, &t) in actual.iter().enumerate() {
            assert_eq!(t, i as u128 * 1_000_000_000 / 3);
        }
        assert_eq!(all[3], Duration::from_secs(1));
        assert_eq!(all[9], Duration::from_secs(3));
    }

    #[test]
    #[should_panic]
    fn an_incomplete_worker_round_is_invalid() {
        let _ = schedule(NonZeroU32::new(10).unwrap(), 1, 3, 8);
    }

    #[test]
    fn an_already_late_turn_keeps_its_original_arrival() {
        let now = Instant::now();
        let earlier = now - Duration::from_millis(1);
        let started = wait_until(earlier);
        assert!(started >= now);
        assert!(started.duration_since(earlier) >= Duration::from_millis(1));
    }

    #[test]
    fn add_each_wait_to_its_own_service_before_taking_quantiles() {
        let mut service = [[0; 4]; 4];
        for (s, ms) in service.iter_mut().zip([1, 5, 1, 2]) {
            s[3] = ms * 1_000_000;
        }
        let delays = [1_000_000, 0, 4_000_001, 100_000_000];
        let r = report(NonZeroU32::new(10).unwrap(), &delays, &service);
        assert_eq!(r["response"]["max"], 102_000_000);
        assert_eq!(r["wait"]["n"], 4);
        assert_eq!(r["response_ns"], 114_000_001);
        assert_eq!(r["service_ns"], 9_000_000);
        assert_eq!(r["wait_ns"], 105_000_001);
        let misses: Vec<_> = r["misses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["over"].as_u64().unwrap())
            .collect();
        assert_eq!(misses, [3, 2, 1, 1, 1]);
    }
}
