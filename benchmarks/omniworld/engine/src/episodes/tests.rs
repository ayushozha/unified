use super::*;
use std::{
    rc::Rc,
    sync::{Barrier, mpsc},
    time::Duration,
};

mod workload;

#[test]
fn finite_queues_are_exact_and_keep_local_state() {
    for count in [0usize, 1, 3, 16, 17, 67, 500, 1027] {
        let width = count.div_ceil(WORKERS);
        let expected: Vec<_> = (0..count).collect();
        for enabled in [false, true] {
            let actual = distribute(
                count,
                width,
                enabled,
                |_| Rc::new(thread::current().id()),
                |owner, index| {
                    assert_eq!(**owner, thread::current().id());
                    index
                },
            );
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn idle_peer_can_take_work_from_a_blocked_owner() {
    // Hold worker zero on its first episode until worker one steals the tail.
    let ready = Barrier::new(2);
    let (tx, rx) = mpsc::channel();
    let rx = std::sync::Mutex::new(rx);
    let jobs = distribute(
        6,
        3,
        true,
        |id| id,
        |id, index| {
            if index == 0 || index == 3 {
                ready.wait();
            }
            if index == 0 {
                rx.lock()
                    .expect("receiver")
                    .recv_timeout(Duration::from_secs(5))
                    .expect("stolen episode");
            } else if index < 3 && *id == 1 {
                let _ = tx.send(());
            }
            (*id, index)
        },
    );
    assert_eq!(jobs[0], (0, 0));
    assert_eq!(jobs[2], (1, 2));
}

#[test]
fn worker_failure_is_not_a_partial_score() {
    let failed = std::panic::catch_unwind(|| {
        distribute(
            31,
            5,
            true,
            |_| (),
            |_, i| assert_ne!(i, 11, "scripted worker failure"),
        )
    });
    assert!(failed.is_err());
}

#[test]
fn preserve_original_grouped_sum() {
    let values = [1e16, 1., -1e16, 2., -1., 3., 1.];
    let rows = values.map(|v| Outcome {
        reward: v,
        equity: -v,
        survived: v > 0.,
    });
    let expected = values
        .chunks(3)
        .map(|chunk| chunk.iter().copied().sum::<f64>())
        .sum::<f64>()
        / 7.;
    let result = reduce(&rows, 3);
    assert_eq!(result.mean_reward.to_bits(), expected.to_bits());
    assert_eq!(result.mean_equity.to_bits(), (-expected).to_bits());
    assert_eq!(result.survival_rate, 5. / 7.);
}
