use benchmark_latency::{Unit::*, nanoseconds};

#[test]
fn duration_units_match_raw_ns() {
    let reference = nanoseconds(&[0, 2, 250_000]).expect("reference");
    for (unit, samples) in [
        (Nanoseconds, [0.0, 1.6, 250_000.0]),
        (Microseconds, [0.0, 0.0016, 250.0]),
        (Milliseconds, [0.0, 0.0000016, 0.25]),
        (Seconds, [0.0, 0.0000000016, 0.00025]),
    ] {
        assert_eq!(unit.summarize(&samples).expect("valid times"), reference);
    }
}

#[test]
fn invalid_numbers_cannot_become_zero_or_saturate() {
    assert!(Seconds.summarize(&[]).is_err());
    for sample in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        -f64::EPSILON,
        u64::MAX as f64,
        f64::MAX,
    ] {
        assert!(Nanoseconds.summarize(&[1.0, sample]).is_err());
    }
    assert!(Milliseconds.summarize(&[u64::MAX as f64 / 1e6]).is_err());
}
