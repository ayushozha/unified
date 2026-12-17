use super::*;
use crate::{AgentBudget, Pool, PoolAdmission, World};

const EPISODE: &[u8] = include_bytes!("../../../tests/fixtures/episode.wat");

fn choices() -> Result<Vec<WorkerPlacement>, Error> {
    let count = std::thread::available_parallelism()?.get().min(2);
    #[cfg(target_os = "linux")]
    let choices = WorkerPlacement::allowed_cpus()?
        .into_iter()
        .take(count)
        .map(WorkerPlacement::Cpu)
        .collect();
    #[cfg(target_os = "macos")]
    let choices = [WorkerPlacement::UserInitiated, WorkerPlacement::Utility][..count].to_vec();
    Ok(choices)
}

#[cfg(target_os = "linux")]
fn current() -> Result<Vec<usize>, Error> {
    WorkerPlacement::allowed_cpus()
}

#[cfg(target_os = "macos")]
fn current() -> Result<(u32, i32), Error> {
    current_qos()
}

fn verify(pool: &Pool, choices: &[WorkerPlacement]) -> Result<(), Error> {
    let seen = pool.workers.broadcast(|ctx| (ctx.index(), current()));
    assert_eq!(seen.len(), choices.len());
    for (i, result) in seen {
        #[cfg(target_os = "linux")]
        {
            let allowed = result?;
            assert_eq!(allowed.len(), 1);
            assert_eq!(choices[i], WorkerPlacement::Cpu(allowed[0]));
        }
        #[cfg(target_os = "macos")]
        {
            let class = match choices[i] {
                WorkerPlacement::UserInitiated => libc::qos_class_t::QOS_CLASS_USER_INITIATED,
                WorkerPlacement::Utility => libc::qos_class_t::QOS_CLASS_UTILITY,
                _ => return Err(Error::Config("unexpected CPU request")),
            };
            assert_eq!(result?, (class as u32, 0));
        }
    }
    Ok(())
}

#[test]
fn persistent_workers_keep_placement_traps_roll_back_and_caller_is_unchanged() -> Result<(), Error>
{
    let world = World::create(EPISODE)?;
    let limit = PoolAdmission::new(3, None)?;
    let old = current()?;
    let selections = choices()?;
    let mut pool = Pool::with_placement(&world, 3, &selections, Some(limit.clone()))?;
    verify(&pool, &selections)?;
    for n in 1..=64 {
        assert_eq!(pool.step_batch(&[1, 4, 6])?[1].observation, n * 4);
        assert!(matches!(
            pool.step_batch(&[5, -1, -1]),
            Err(Error::Batch { lane: 1, .. })
        ));
        assert_eq!(limit.outstanding(), 0);
    }
    verify(&pool, &selections)?;
    drop(pool);
    assert_eq!(current()?, old);
    Ok(())
}

#[test]
fn unsupported_worker_leaves_no_reservation_or_caller_change() -> Result<(), Error> {
    let world = World::create(EPISODE)?;
    let limit = PoolAdmission::new(3, None)?;
    let mut plan = choices()?;
    let old = current()?;
    let last = plan.last_mut().expect("at least one worker");
    #[cfg(target_os = "linux")]
    {
        *last = WorkerPlacement::Utility;
    }
    #[cfg(target_os = "macos")]
    {
        *last = WorkerPlacement::Cpu(0);
    }
    assert!(matches!(
        Pool::with_placement(&world, 3, &plan, Some(limit.clone())),
        Err(Error::Unsupported(_))
    ));
    assert_eq!(limit.outstanding(), 0);
    assert_eq!(current()?, old);
    let mut ordinary = Pool::with_admission(&world, 3, Some(1), limit)?;
    assert_eq!(ordinary.step_batch(&[1, 4, 6])?[2].observation, 6);
    Ok(())
}

#[test]
fn invalid_counts_and_shared_budgets_are_still_checked() -> Result<(), Error> {
    let mut template = World::builder(EPISODE).fuel(1000).create()?;
    let budget = AgentBudget::new(10_000, 8);
    template.attach_budget(budget.clone())?;
    let plan = choices()?;
    for choices in [&[][..], &[plan[0], plan[0]][..]] {
        assert!(matches!(
            Pool::with_placement(&template, 2, choices, None),
            Err(Error::Config(_))
        ));
    }
    assert_eq!(budget.remaining()?, (10_000, 8));
    let mut pool = Pool::with_placement(&template, 2, &plan[..1], None)?;
    pool.step_batch(&[1, 4])?;
    assert_eq!(budget.remaining()?.1, 6);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn refuses_out_of_mask_indices_and_duplicate_cores() -> Result<(), Error> {
    let world = World::create(EPISODE)?;
    let mask = current()?;
    let cpu = WorkerPlacement::Cpu(mask[0]);
    for invalid in [libc::CPU_SETSIZE as usize, usize::MAX] {
        assert!(matches!(
            Pool::with_placement(&world, 1, &[WorkerPlacement::Cpu(invalid)], None),
            Err(Error::Config(_))
        ));
    }
    assert!(matches!(
        Pool::with_placement(&world, 2, &[cpu, cpu], None),
        Err(Error::Config(_))
    ));
    if mask.len() > 1 {
        // A new worker inherits the first pool's restricted mask. It must not
        // expand that mask even if the overall container permits both CPUs.
        let pool = Pool::with_placement(&world, 1, &[cpu], None)?;
        pool.workers.install(|| {
            assert!(matches!(
                Pool::with_placement(&world, 1, &[WorkerPlacement::Cpu(mask[1])], None),
                Err(Error::Config(_))
            ));
        });
    }
    assert_eq!(current()?, mask);
    Ok(())
}
