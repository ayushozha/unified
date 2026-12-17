use crate::{AgentBudget, Error, World};
use std::fs;
use tempfile::tempdir;

const EPISODE: &str = include_str!("../../../tests/fixtures/episode.wat");

#[test]
fn the_restored_step_drives_the_next_save() -> Result<(), Error> {
    let dir = tempdir()?;
    let path = dir.path().join("episode");
    let mut w = World::create(EPISODE)?;
    w.reset_episode(9)?;
    let mut resumed = w.fork();
    {
        let mut run = w.checkpoint_every(3, &path)?;
        run.step(1)?;
        assert!(!path.exists());
        run.flush()?;
        resumed.restore(&path)?;
        assert_eq!(resumed.episode(), (1, false));
        run.step(1)?;
        run.step(1)?;
    }
    let mut copy = w.fork();
    {
        let mut run = resumed.checkpoint_every(3, &path)?;
        run.step(1)?;
        copy.restore(&path)?;
        assert_eq!(copy.episode(), (3, false));
        assert_eq!(run.step(4)?.observation, 15);
    }
    copy.restore(&path)?;
    assert!(copy.diff(&resumed.snapshot())?.is_identical());
    assert_eq!(w.step(1)?.observation, 13);
    assert_eq!(copy.step(1)?.observation, 16);
    Ok(())
}

#[test]
fn completion_is_saved_between_intervals() -> Result<(), Error> {
    let dir = tempdir()?;
    for action in [2, 3] {
        let mut w = World::create(EPISODE)?;
        let mut copy = w.fork();
        let path = dir.path().join(action.to_string());
        let step = w.checkpoint_every(u64::MAX, &path)?.step(action)?;
        assert!(step.terminated || step.truncated);
        copy.restore(&path)?;
        assert_eq!(copy.episode(), (1, true));
        assert!(matches!(copy.step(1), Err(Error::ResetRequired)));
        assert!(copy.diff(&w.snapshot())?.is_identical());
    }
    Ok(())
}

#[test]
fn missing_directory_charges_work_and_preserves_the_last_commit() -> Result<(), Error> {
    let dir = tempdir()?;
    let target = dir.path().join("active");
    let moved = dir.path().join("renamed");
    fs::create_dir(&target)?;
    let path = target.join("turn");
    let mut w = World::create(EPISODE)?;
    let ledger = AgentBudget::new(1_000_000, 3);
    w.attach_budget(ledger.clone())?;
    let mut disk = w.fork();
    w.checkpoint_every(1, &path)?.step(1)?;
    let before = w.snapshot();
    fs::rename(&target, &moved)?;
    assert!(matches!(
        w.checkpoint_every(1, &path)?.step(4),
        Err(Error::Io(_))
    ));
    assert!(w.diff(&before)?.is_identical());
    assert_eq!(ledger.remaining()?.1, 1);
    fs::rename(moved, target)?;
    disk.restore(&path)?;
    assert!(disk.diff(&before)?.is_identical());
    let retry = w.checkpoint_every(1, &path)?.step(4)?;
    assert_eq!((retry.number, retry.observation), (2, 5));
    assert_eq!(ledger.remaining()?.1, 0);
    assert_eq!(fs::read_dir(path.parent().unwrap())?.count(), 1);
    Ok(())
}

#[test]
fn rejected_actions_cannot_write_or_advance_the_live_state() -> Result<(), Error> {
    let dir = tempdir()?;
    let path = dir.path().join("turn");
    let mut w = World::create(EPISODE)?;
    w.checkpoint_every(1, &path)?.step(1)?;
    let valid = fs::read(&path)?;
    let before = w.snapshot();
    for invalid in [-1, -2, -3] {
        assert!(w.checkpoint_every(1, &path)?.step(invalid).is_err());
        assert_eq!(fs::read(&path)?, valid);
        assert!(w.diff(&before)?.is_identical());
    }
    w.episode.number = u64::MAX;
    assert!(matches!(
        w.checkpoint_every(1, &path)?.step(1),
        Err(Error::Transition(_))
    ));
    assert_eq!(fs::read(&path)?, valid);
    Ok(())
}

#[test]
fn reject_invalid_parameters_and_clean_up_failed_replacement() -> Result<(), Error> {
    let dir = tempdir()?;
    let mut w = World::create(EPISODE)?;
    assert!(matches!(
        w.checkpoint_every(0, dir.path()),
        Err(Error::Config(_))
    ));
    assert!(matches!(w.checkpoint_every(5, ""), Err(Error::Config(_))));
    let child = dir.path().join("directory");
    fs::create_dir(&child)?;
    let before = w.snapshot();
    assert!(matches!(
        w.checkpoint_every(1, &child)?.step(2),
        Err(Error::Io(_))
    ));
    assert!(w.diff(&before)?.is_identical());
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    assert!(child.is_dir());
    Ok(())
}
