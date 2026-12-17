use super::BatchPriority::{self, Normal, Urgent};
use crate::{AgentBudget, Error, Pool, PoolAdmission, World};
use std::{
    io::ErrorKind,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const EPISODE: &[u8] = include_bytes!("../../../tests/fixtures/episode.wat");

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

fn wait_for(guard: &PoolAdmission, n: usize) {
    let end = deadline();
    while guard.waiting() != n {
        assert!(
            Instant::now() < end,
            "waiting for {n}, saw {}",
            guard.waiting()
        );
        thread::yield_now();
    }
}

fn io_error<T>(r: Result<T, Error>, kind: ErrorKind) {
    assert!(matches!(r,Err(Error::Io(e)) if e.kind()==kind));
}

#[test]
fn invalid_configuration_and_nonwaiting_callers() -> Result<(), Error> {
    assert!(PoolAdmission::with_priority(1, None, 0, 1).is_err());
    assert!(PoolAdmission::with_priority(1, None, 1, 0).is_err());
    let guard = PoolAdmission::with_priority(2, None, 1, 1)?;
    io_error(
        guard.admit(3, Some((Normal, deadline()))),
        ErrorKind::WouldBlock,
    );
    io_error(
        guard.admit(1, Some((Urgent, Instant::now()))),
        ErrorKind::TimedOut,
    );
    assert_eq!((guard.outstanding(), guard.waiting()), (0, 0));
    let world = World::create(EPISODE)?;
    let mut unguarded = Pool::new(&world, 1, Some(1))?;
    let mut plain = Pool::with_admission(&world, 1, Some(1), PoolAdmission::new(1, None)?)?;
    for pool in [&mut unguarded, &mut plain] {
        assert!(matches!(
            pool.step_batch_queued(&[1], Normal, deadline()),
            Err(Error::Config(_))
        ));
        assert_eq!(pool.step_batch(&[4])?[0].observation, 4);
    }
    Ok(())
}

#[test]
fn fifo_with_bounded_overtaking_and_capacity() -> Result<(), Error> {
    let guard = PoolAdmission::with_priority(1, None, 6, 2)?;
    let held = guard.reserve(1)?;
    let (tx, rx) = mpsc::channel();
    thread::scope(|s| {
        for (id, priority) in [Normal, Normal, Urgent, Urgent, Urgent, Urgent]
            .into_iter()
            .enumerate()
        {
            let peer = guard.clone();
            let tx = tx.clone();
            s.spawn(move || {
                let _lane = peer
                    .admit(1, Some((priority, deadline())))
                    .expect("admitted");
                tx.send(id).expect("order recorded");
            });
            wait_for(&guard, id + 1);
        }
        io_error(
            guard.admit(1, Some((Urgent, deadline()))),
            ErrorKind::WouldBlock,
        );
        assert_eq!(guard.outstanding(), 1);
        drop(held);
    });
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [2, 3, 0, 4, 5, 1]);
    assert_eq!((guard.outstanding(), guard.waiting()), (0, 0));
    Ok(())
}

#[test]
fn head_timeout_wakes_next_even_without_a_release() -> Result<(), Error> {
    let guard = PoolAdmission::with_priority(2, None, 2, 2)?;
    let _held = guard.reserve(1)?;
    thread::scope(|s| {
        s.spawn(|| {
            let end = Instant::now() + Duration::from_secs(1);
            io_error(guard.admit(2, Some((Normal, end))), ErrorKind::TimedOut);
        });
        wait_for(&guard, 1);
        io_error(guard.reserve(1), ErrorKind::WouldBlock);
        let _peer = guard
            .admit(1, Some((Normal, deadline())))
            .expect("remaining lane used");
        assert_eq!(guard.outstanding(), 2);
        assert_eq!(guard.waiting(), 0);
    });
    Ok(())
}

#[test]
fn rejection_does_not_spend_and_traps_release_lanes() -> Result<(), Error> {
    let mut world = World::builder(EPISODE).fuel(1000).create()?;
    let budget = AgentBudget::new(100_000, 8);
    world.attach_budget(budget.clone())?;
    let guard = PoolAdmission::with_priority(2, None, 2, 1)?;
    let mut pool = Pool::with_admission(&world, 2, Some(1), guard.clone())?;
    assert!(matches!(
        pool.step_batch_queued(&[1], Normal, deadline()),
        Err(Error::Config(_))
    ));
    io_error(
        pool.step_batch_queued(&[1, 1], Urgent, Instant::now()),
        ErrorKind::TimedOut,
    );
    assert_eq!(budget.remaining()?, (100_000, 8));
    assert!(matches!(
        pool.step_batch_queued(&[7, -1], Urgent, deadline()),
        Err(Error::Batch { lane: 1, .. })
    ));
    assert_eq!(guard.outstanding(), 0);
    assert_eq!(budget.remaining()?.1, 6);
    let steps = pool.step_batch_queued(&[4, 5], Normal, deadline())?;
    assert_eq!([steps[0].observation, steps[1].observation], [4, 5]);
    Ok(())
}

#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn memory_failure_releases_permit() -> Result<(), Error> {
    let guard = PoolAdmission::with_priority(2, Some(1), 1, 1)?;
    for priority in [BatchPriority::Urgent, Normal] {
        io_error(
            guard.admit(2, Some((priority, deadline()))),
            ErrorKind::WouldBlock,
        );
        assert_eq!((guard.outstanding(), guard.waiting()), (0, 0));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod measure;
