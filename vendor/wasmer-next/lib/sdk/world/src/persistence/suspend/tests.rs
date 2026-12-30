use super::*;
use crate::Value::I32;
use std::{fs, sync::Arc};
use tempfile::tempdir;

const EPISODE: &str = include_str!("../../../tests/fixtures/episode.wat");

#[test]
fn relinquish_private_image_and_resume_on_another_thread() {
    let dir = tempdir().unwrap();
    let mut world = World::create(EPISODE).unwrap();
    world.reset_episode(5).unwrap();
    world.step(1).unwrap();
    let image = Arc::downgrade(&world.image);
    let paused = world.suspend(dir.path()).unwrap();
    let file = paused.file.to_path_buf();
    assert!(file.is_file() && image.upgrade().is_none());
    let mut active = std::thread::spawn(move || paused.resume().unwrap())
        .join()
        .unwrap();
    assert!(!file.exists());
    assert_eq!(active.episode(), (1, false));
    assert_eq!(active.step(1).unwrap().observation, 7);
}

#[test]
fn a_rejected_write_keeps_the_original_world() {
    let dir = tempdir().unwrap();
    let mut world = World::create(EPISODE).unwrap();
    world.reset_episode(17).unwrap();
    let failure = world
        .suspend(dir.path().join("missing"))
        .err()
        .expect("directory does not exist");
    assert!(matches!(failure.error, Error::Io(_)));
    let mut active = failure.state;
    assert_eq!(active.step(1).unwrap().observation, 18);
    let paused = active.suspend(dir.path()).unwrap();
    drop(paused);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn even_a_valid_sibling_archive_cannot_replace_the_paused_state() {
    let dir = tempdir().unwrap();
    let mut original = World::create(EPISODE).unwrap();
    original.reset_episode(22).unwrap();
    let mut sibling = original.fork();
    let paused = original.suspend(dir.path()).unwrap();
    let other = sibling.step(2).unwrap();
    assert!(other.terminated);
    let saved = fs::read(&paused.file).unwrap();
    sibling.save(&paused.file).unwrap();
    let replaced = paused.resume().err().expect("changed but valid archive");
    assert!(matches!(replaced.error, Error::Checkpoint(_)));
    fs::write(&replaced.state.file, b"WCHK").unwrap();
    let truncated = replaced.state.resume().err().expect("truncated header");
    fs::remove_file(&truncated.state.file).unwrap();
    let missing = truncated.state.resume().err().expect("missing file");
    assert!(matches!(missing.error, Error::Io(_)));
    fs::write(&missing.state.file, saved).unwrap();
    assert_eq!(
        missing.state.resume().unwrap().step(1).unwrap().observation,
        23
    );
    assert_eq!(sibling.episode(), (1, true));
}

#[test]
fn spending_continues_while_a_branch_is_paused() {
    let dir = tempdir().unwrap();
    let ledger = AgentBudget::new(1_000_000, 2);
    let mut active = World::create(EPISODE).unwrap();
    active.attach_budget(ledger.clone()).unwrap();
    active.reset_episode(41).unwrap();
    let mut sibling = active.fork();
    let paused = active.suspend(dir.path()).unwrap();
    sibling.step(1).unwrap();
    let spent = ledger.remaining().unwrap();
    assert_eq!(spent.1, 0);
    let mut active = paused.resume().unwrap();
    assert!(
        active
            .attach_budget(AgentBudget::new(1_000_000, 2))
            .is_err()
    );
    assert!(matches!(active.step(1), Err(Error::Budget(_))));
    assert_eq!(ledger.remaining().unwrap(), spent);
    assert_eq!(active.episode(), (0, false));
}

#[test]
fn terminal_and_grown_images_survive_repeated_suspension() {
    let dir = tempdir().unwrap();
    let mut terminal = World::create(EPISODE).unwrap();
    terminal.reset_episode(5).unwrap();
    assert!(terminal.step(3).unwrap().truncated);
    let mut resumed = terminal.suspend(dir.path()).unwrap().resume().unwrap();
    assert!(matches!(resumed.step(1), Err(Error::ResetRequired)));

    let mut grown = World::create(include_str!("../../../tests/fixtures/counter.wat")).unwrap();
    grown.call("grow", &[I32(1)]).unwrap();
    grown.call("write", &[I32(65536), I32(27)]).unwrap();
    for i in 1..=3 {
        grown = grown.suspend(dir.path()).unwrap().resume().unwrap();
        assert_eq!(grown.pages(), 2);
        assert_eq!(grown.call("read", &[I32(65536)]).unwrap()[0], I32(27));
        assert_eq!(grown.call("step", &[I32(1)]).unwrap()[0], I32(i * 2));
    }
    assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
}
