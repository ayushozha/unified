use super::*;
use crate::{AgentBudget, Pool, World};
use std::{sync::Barrier, thread};

const EPISODE: &[u8] = include_bytes!("../../tests/fixtures/episode.wat");

fn busy<T>(result: Result<T, Error>) {
    assert!(matches!(result, Err(Error::Io(e)) if e.kind()==io::ErrorKind::WouldBlock));
}

#[test]
fn declines_invalid_limits_and_overflow() -> Result<(), Error> {
    assert!(PoolAdmission::new(0, None).is_err());
    assert!(PoolAdmission::new(1, Some(0)).is_err());
    let guard = PoolAdmission::new(usize::MAX, None)?;
    let full = guard.reserve(usize::MAX)?;
    busy(guard.reserve(1));
    drop(full);
    assert_eq!(guard.outstanding(), 0);
    Ok(())
}

#[test]
fn only_one_winner_for_last_lanes() -> Result<(), Error> {
    let guard = PoolAdmission::new(7, None)?;
    let held = guard.reserve(3)?;
    let release = Barrier::new(9);
    let winners = thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..8 {
            handles.push(scope.spawn(|| {
                let request = guard.reserve(4);
                release.wait();
                request.is_ok()
            }));
        }
        release.wait();
        handles
            .into_iter()
            .map(|h| h.join().expect("reservation thread completed"))
            .filter(|ok| *ok)
            .count()
    });
    assert_eq!(winners, 1);
    assert_eq!(guard.outstanding(), 3);
    drop(held);
    assert_eq!(guard.outstanding(), 0);
    Ok(())
}

#[test]
fn refuses_before_reset_or_charge_then_recovers() -> Result<(), Error> {
    const PER_CALL: u64 = 1_000;
    let mut world = World::builder(EPISODE).fuel(PER_CALL).create()?;
    let budget = AgentBudget::new(100_000, 8);
    world.attach_budget(budget.clone())?;
    let guard = PoolAdmission::new(2, None)?;
    busy(Pool::with_admission(&world, 3, None, guard.clone()));
    let mut pool = Pool::with_admission(&world, 2, None, guard.clone())?;
    let peer = guard.clone();
    let held = peer.reserve(1)?;
    busy(Pool::with_admission(&world, 2, None, peer.clone()));
    busy(pool.reset_batch(&[Some(33), Some(44)]));
    busy(pool.step_batch(&[1, 1]));
    assert!(matches!(pool.step_batch(&[]), Err(Error::Config(_))));
    assert_eq!(budget.remaining()?, (100_000, 8));
    drop(held);
    assert_eq!(
        pool.step_batch(&[1, 4])?
            .iter()
            .map(|s| s.observation)
            .collect::<Vec<_>>(),
        [1, 4]
    );
    let (before_trap, calls) = budget.remaining()?;
    assert_eq!(calls, 6);
    assert!(matches!(
        pool.step_batch(&[5, -1]),
        Err(Error::Batch { lane: 1, .. })
    ));
    let (after_trap, calls) = budget.remaining()?;
    assert_eq!(calls, 4);
    assert!(before_trap - after_trap >= PER_CALL);
    assert_eq!(guard.outstanding(), 0);
    assert_eq!(pool.step_batch(&[1, 1])?[0].observation, 2);
    assert_eq!(pool.reset_batch(&[None, Some(11)])?, [None, Some(11)]);
    assert_eq!(guard.outstanding(), 0);
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn memory_pressure_does_not_hold_a_slot() -> Result<(), Error> {
    assert!(memory_bytes()? > 0);
    let guard = PoolAdmission::new(2, Some(1))?;
    let world = World::create(EPISODE)?;
    for _ in 0..2 {
        busy(Pool::with_admission(&world, 2, None, guard.clone()));
        assert_eq!(guard.outstanding(), 0);
    }
    let open = PoolAdmission::new(2, Some(u64::MAX))?;
    let mut pool = Pool::with_admission(&world, 2, None, open.clone())?;
    assert_eq!(pool.step_batch(&[1, 4])?[1].observation, 4);
    assert_eq!(open.outstanding(), 0);
    Ok(())
}

#[test]
fn only_valid_kibibytes_count() -> io::Result<()> {
    assert_eq!(
        resident_bytes(b"Name:\t\xff\nVmRSS:  121 kB\nRssFile: 8 kB\n")?,
        121 * 1024
    );
    for raw in [
        "",
        "VmRSS: 0 kB",
        "VmRSS: 12 B",
        "VmRSS: 18446744073709551615 kB",
        "VmRSS: -1 kB",
        "MaxVmRSS: 123 kB",
    ] {
        assert!(resident_bytes(raw.as_bytes()).is_err());
    }
    Ok(())
}
