//! Shared latency summaries. Construct these only after timed work finishes.

mod c_api;

use hdrhistogram::Histogram;
use serde_json::{Value, json};

const PRECISION: u8 = 3;

/// Report nanoseconds. A quantile is unavailable when its tail has fewer than one sample.
pub fn nanoseconds(samples: &[u64]) -> Result<Value, &'static str> {
    let max = *samples.iter().max().ok_or("empty latency sample")?;
    let mut histogram = Histogram::<u64>::new_with_bounds(1, max.max(2), PRECISION)
        .map_err(|_| "invalid histogram range")?;
    for &value in samples {
        histogram
            .record(value)
            .map_err(|_| "unrecordable latency")?;
    }
    let n = histogram.len();
    // Integer denominators avoid a floating point threshold at exactly 1,000 or 10,000.
    let quantile = |denominator| {
        (n >= denominator).then(|| {
            histogram
                .value_at_quantile(1.0 - 1.0 / denominator as f64)
                .min(max)
        })
    };
    Ok(json!({
        "unit": "ns",
        "n": n,
        "significant_digits": PRECISION,
        "p50": quantile(2),
        "p95": quantile(20),
        "p99": quantile(100),
        "p99.9": quantile(1_000),
        "p99.99": quantile(10_000),
        "max": max
    }))
}

/// Source unit of an elapsed time measured by a runner.
#[derive(Clone, Copy)]
pub enum Unit {
    Nanoseconds,
    Microseconds,
    Milliseconds,
    Seconds,
}

impl Unit {
    /// Convert once at the end of the trial, before constructing the histogram.
    pub fn summarize(self, samples: &[f64]) -> Result<Value, &'static str> {
        let scale = match self {
            Self::Nanoseconds => 1.0,
            Self::Microseconds => 1e3,
            Self::Milliseconds => 1e6,
            Self::Seconds => 1e9,
        };
        let mut times = Vec::with_capacity(samples.len());
        for &sample in samples {
            let ns = (sample * scale).round();
            // The cast of u64::MAX to f64 rounds up to the exclusive upper bound.
            if sample < 0.0 || !(0.0..u64::MAX as f64).contains(&ns) {
                return Err("duration outside nanosecond range");
            }
            times.push(ns as u64);
        }
        nanoseconds(&times)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_zero_and_extreme_inputs() {
        assert!(nanoseconds(&[]).is_err());
        let data = nanoseconds(&[0; 10_000]).expect("valid zero durations");
        assert_eq!(data["p99.99"], 0);
        let mut mixed = vec![0; 9_999];
        mixed.push(u64::MAX);
        let stats = nanoseconds(&mixed).expect("wide range");
        assert_eq!(stats["max"], u64::MAX);
        assert_eq!(stats["p99.99"], 0);
        assert_eq!(stats["n"], 10_000);
    }

    #[test]
    fn tail_rank_thresholds() {
        for (name, count) in [
            ("p50", 2),
            ("p95", 20),
            ("p99", 100),
            ("p99.9", 1_000),
            ("p99.99", 10_000),
        ] {
            let mut values = vec![17; count - 1];
            assert!(nanoseconds(&values).expect("short run")[name].is_null());
            values.push(1_000_000);
            assert_eq!(nanoseconds(&values).expect("full run")[name], 17);
        }
    }

    #[test]
    fn bucket_bound_does_not_exceed_maximum() {
        let summary = nanoseconds(&[4_567_890; 10_000]).expect("constant durations");
        assert_eq!(summary["p99.99"], 4_567_890);
    }
}
