use crate::{AgentBudget, Error, World};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    time::Duration,
};
use tempfile::{TempDir, tempdir};

pub(super) const LIMIT: Duration = Duration::from_secs(60);
const EPISODE: &str = include_str!("../../../tests/fixtures/episode.wat");

pub(super) fn start() -> Result<(TempDir, PathBuf, World), Error> {
    let dir = tempdir()?;
    let path = dir.path().join("episode.wchk");
    let mut world = World::create(EPISODE)?;
    world.reset_episode(9)?;
    world.save_new(&path)?;
    Ok((dir, path, world))
}

pub(super) fn worker(path: &Path, mode: &str) -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.env_clear()
        .env("WORLD_FILE", path)
        .env("WORLD_EXIT", mode)
        .env("RAYON_NUM_THREADS", "1")
        .args([
            "--exact",
            "persistence::recovery::tests::child",
            "--ignored",
            "--test-threads=1",
        ])
        .stdout(Stdio::null());
    cmd
}

#[test]
#[ignore = "subprocess fixture for the recovery supervisor"]
fn child() -> Result<(), Error> {
    let Some(path) = env::var_os("WORLD_FILE") else {
        return Ok(());
    };
    let mode = env::var("WORLD_EXIT").unwrap();
    if mode == "stall" {
        std::thread::sleep(Duration::from_secs(30));
        return Ok(());
    }
    let mut w = World::create(EPISODE)?;
    w.restore(&path)?;
    match mode.as_str() {
        "clean" => return Ok(()),
        "before" => process::exit(75),
        "damage" => fs::write(path, b"partial")?,
        "remove" => fs::remove_file(path)?,
        "rewind" => {
            w.reset_episode(9)?;
            w.save(&path)?;
        }
        "replace" => {
            w.reset_episode(13)?;
            w.step(1)?;
            w.save(&path)?;
        }
        "foreign" => World::create(EPISODE.replace("i32.const 99", "i32.const 88"))?.save(path)?,
        "truncate" => {
            w.checkpoint_every(16, &path)?.step(3)?;
        }
        "fail" | "finish" | "resume" | "after" => {
            let n = w.episode().0 as usize;
            if mode == "resume" {
                assert_eq!(n, 2);
            }
            let mut run = w.checkpoint_every(2, &path)?;
            for (i, action) in [1, 1, 4, 2].into_iter().enumerate().skip(n) {
                let step = run.step(action)?;
                assert_eq!(step.observation, [10, 11, 15, 17][i]);
                if mode == "fail" && i == 2 {
                    // Step two is durable, step three is lost.
                    process::exit(75);
                }
            }
            if mode == "after" {
                process::exit(75);
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

#[test]
fn restart_uses_the_last_save_after_each_crash() -> Result<(), Error> {
    let (_dir, path, mut w) = start()?;
    let mut expected = w.fork();
    for a in [1, 1, 4, 2] {
        expected.step(a)?;
    }
    assert_eq!(
        w.supervise(&path, 2, LIMIT, |p, i| {
            assert_eq!(p, path);
            worker(p, ["before", "fail", "resume"][i as usize])
        })?,
        2
    );
    assert!(w.diff(&expected.snapshot())?.is_identical());
    assert!(matches!(w.step(1), Err(Error::ResetRequired)));
    Ok(())
}

#[test]
fn a_durable_stop_is_never_replayed() -> Result<(), Error> {
    for mode in ["after", "truncate"] {
        let (_dir, path, mut w) = start()?;
        assert_eq!(w.supervise(&path, 0, LIMIT, |p, _| worker(p, mode))?, 0);
        assert_eq!(w.episode(), (if mode == "after" { 4 } else { 1 }, true));
        w.reset();
        assert_eq!(
            w.supervise(&path, u32::MAX, LIMIT, |_, _| panic!("already committed"))?,
            0
        );
        assert!(w.episode().1);
    }
    Ok(())
}

#[test]
fn exhaustion_preserves_progress_and_success_requires_completion() -> Result<(), Error> {
    let (_dir, path, mut w) = start()?;
    let mut launches = Vec::new();
    assert!(matches!(
        w.supervise(&path, 1, LIMIT, |p, i| {
            launches.push(i);
            worker(p, "fail")
        }),
        Err(Error::State(_))
    ));
    assert_eq!(launches, [0, 1]);
    assert_eq!(w.episode(), (2, false));
    let mut calls = 0;
    assert!(matches!(
        w.supervise(&path, 2, LIMIT, |p, _| {
            calls += 1;
            worker(p, "clean")
        }),
        Err(Error::State(_))
    ));
    assert_eq!(calls, 1);
    assert_eq!(w.step(4)?.observation, 15);
    Ok(())
}

#[test]
fn timeout_reaps_before_retry_and_releases_the_lock() -> Result<(), Error> {
    let (_dir, path, mut w) = start()?;
    let mut attempts = Vec::new();
    assert!(matches!(
        w.supervise(&path, 1, Duration::from_millis(50), |p, i| {
            attempts.push(i);
            worker(p, "stall")
        }),
        Err(Error::Timeout)
    ));
    assert_eq!(attempts, [0, 1]);
    assert_eq!(w.episode(), (0, false));
    assert_eq!(w.supervise(&path, 0, LIMIT, |p, _| worker(p, "finish"))?, 0);
    Ok(())
}

#[test]
fn invalid_files_cannot_replace_the_last_known_good_world() -> Result<(), Error> {
    for mode in ["damage", "remove", "foreign", "rewind", "replace"] {
        let (_dir, path, mut w) = start()?;
        w.step(1)?;
        w.save(&path)?;
        let before = w.snapshot();
        let err = w
            .supervise(&path, 2, LIMIT, |p, i| {
                assert_eq!(i, 0);
                worker(p, mode)
            })
            .unwrap_err();
        if mode == "remove" {
            assert!(matches!(err, Error::Io(e) if e.kind()==io::ErrorKind::NotFound));
        } else {
            assert!(matches!(err, Error::Checkpoint(_)), "{mode}: {err}");
        }
        assert!(w.diff(&before)?.is_identical());
    }
    Ok(())
}

#[test]
fn competing_supervisors_cannot_follow_an_atomic_replacement() -> Result<(), Error> {
    let (_dir, path, mut w) = start()?;
    let mut other = w.fork();
    assert_eq!(
        w.supervise(&path, 1, LIMIT, |p, i| {
            if i == 1 {
                let err = other
                    .supervise(p, 0, LIMIT, |_, _| panic!("already supervised"))
                    .unwrap_err();
                assert!(matches!(err, Error::Io(e) if e.kind()==io::ErrorKind::WouldBlock));
            }
            worker(p, if i == 0 { "fail" } else { "resume" })
        })?,
        1
    );
    assert_eq!(other.episode(), (0, false));
    Ok(())
}

#[test]
fn reject_invalid_requests_before_executing_a_worker() -> Result<(), Error> {
    let (_dir, path, mut w) = start()?;
    assert!(matches!(
        w.supervise(&path, 1, Duration::ZERO, |_, _| panic!()),
        Err(Error::Config(_))
    ));
    assert!(matches!(
        w.supervise(&path, 1, LIMIT, |p, _| Command::new(
            p.with_extension("missing")
        )),
        Err(Error::Io(_))
    ));
    let budget = AgentBudget::new(1_000_000, 2);
    w.attach_budget(budget.clone())?;
    assert!(matches!(
        w.supervise(&path, 1, LIMIT, |_, _| panic!()),
        Err(Error::Budget(_))
    ));
    assert_eq!(budget.remaining()?, (1_000_000, 2));
    let mut other = World::create(EPISODE)?;
    fs::remove_file(&path)?;
    assert!(matches!(
        other.supervise(&path, 0, LIMIT, |_, _| panic!()),
        Err(Error::Io(_))
    ));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_descriptor_inherited_by_another_child_does_not_keep_the_lock() -> Result<(), Error> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let (_dir, path, mut w) = start()?;
    let mut inherited = None;
    // Another thread that forks during supervision briefly owns a copy of every
    // descriptor. Hold one here so that the overlap does not depend on timing.
    let first = w.supervise(&path, 0, LIMIT, |p, _| {
        for entry in std::fs::read_dir("/proc/self/fd").unwrap().flatten() {
            let target = std::fs::read_link(entry.path()).unwrap_or_default();
            if target.starts_with(p.parent().unwrap())
                && target.extension() == Some("lock".as_ref())
            {
                let fd = entry.file_name().to_str().unwrap().parse().unwrap();
                // SAFETY: `dup` returns a new descriptor that only this test owns.
                let copy = unsafe { libc::dup(fd) };
                assert!(copy >= 0);
                inherited = Some(unsafe { OwnedFd::from_raw_fd(copy) });
            }
        }
        worker(p, "fail")
    });
    assert!(matches!(first, Err(Error::State(_))));
    assert!(inherited.is_some());
    assert_eq!(w.supervise(&path, 0, LIMIT, |p, _| worker(p, "finish"))?, 0);
    Ok(())
}
