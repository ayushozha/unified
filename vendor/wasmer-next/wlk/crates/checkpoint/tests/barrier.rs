use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, mpsc},
    thread,
};
use wlk_abi::Errno;
use wlk_checkpoint::{Environment, Error, Fleet};
use wlk_vnet_switch::Switch;

thread_local! {
    static REFUSE: Cell<Option<u8>> = const { Cell::new(None) };
}

struct World(Vec<u8>);

impl Environment for World {
    type State = Vec<u8>;
    type Error = u8;
    fn state(&mut self) -> &mut Self::State {
        &mut self.0
    }
    fn fork(state: &Self::State) -> Result<Self::State, u8> {
        let id = state[0];
        if REFUSE.get() == Some(id) {
            return Err(id);
        }
        Ok(state.clone())
    }
}

fn group(sw: &Arc<Switch>) -> Fleet<World> {
    Fleet::new(sw.clone(), (0..3).map(|i| World(vec![i, 0])).collect()).unwrap()
}

fn read(g: &Fleet<World>) -> [u8; 3] {
    [0, 1, 2].map(|i| g.with(i, |w| w.0[1]).unwrap())
}

fn update(g: &Fleet<World>, n: u8) {
    for i in 0..3 {
        g.with(i, |w| w.0[1] = n).unwrap();
    }
}

#[test]
fn empty_membership_invalid_index_and_another_group_fail_closed() {
    let sw = Switch::new(Default::default()).unwrap();
    assert!(matches!(
        Fleet::<World>::new(sw.clone(), vec![]),
        Err(Error::Empty)
    ));
    let a = group(&sw);
    let b = group(&sw);
    assert_eq!(a.with(3, |_| ()), Err(Error::UnknownMember(3)));
    let saved = a.checkpoint(0).unwrap();
    update(&b, 7);
    assert_eq!(b.restore(&saved), Err(Error::Foreign));
    assert_eq!(read(&b), [7; 3]);
    drop(a);
    assert_eq!(group(&sw).restore(&saved), Err(Error::Foreign));
}

#[test]
fn rejection_during_capture_or_staging_keeps_every_member_and_image_intact() {
    let g = group(&Switch::new(Default::default()).unwrap());
    let start = g.checkpoint(0).unwrap();
    update(&g, 1);
    let second = g.checkpoint(0).unwrap();
    update(&g, 2);
    for index in 0..3 {
        REFUSE.set(Some(index));
        let expected = Error::Member {
            index: usize::from(index),
            error: index,
        };
        assert_eq!(g.checkpoint(0).err(), Some(expected));
        assert_eq!(
            g.restore(&start),
            Err(Error::Member {
                index: usize::from(index),
                error: index
            })
        );
        assert_eq!(read(&g), [2; 3]);
    }
    REFUSE.set(None);
    for _ in 0..1000 {
        g.restore(&second).unwrap();
        assert_eq!(read(&g), [1; 3]);
        g.restore(&start).unwrap();
        assert_eq!(read(&g), [0; 3]);
        update(&g, 9);
    }
}

#[test]
fn switch_preflight_can_still_reject_after_successful_member_staging() {
    let sw = Switch::new(Default::default()).unwrap();
    let g = group(&sw);
    let saved = g.checkpoint(0).unwrap();
    update(&g, 5);
    let extra = sw.backend([192, 0, 2, 10].into()).unwrap();
    assert_eq!(g.restore(&saved), Err(Error::Network(Errno::ESTALE)));
    assert_eq!(read(&g), [5; 3]);
    drop(extra);
    g.restore(&saved).unwrap();
    assert_eq!(read(&g), [0; 3]);
}

#[test]
fn simultaneous_steps_block_capture_and_restore_but_not_other_members() {
    let g = group(&Switch::new(Default::default()).unwrap());
    let before = g.checkpoint(0).unwrap();
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let shared = &g;
    thread::scope(|scope| {
        let t = scope.spawn(move || {
            shared
                .with(0, |m| {
                    m.0[1] = 1;
                    entered.send(()).unwrap();
                    resume.recv().unwrap();
                    m.0[1] = 2;
                })
                .unwrap()
        });
        ready.recv().unwrap();
        assert_eq!(g.with(0, |_| ()), Err(Error::Busy));
        g.with(1, |w| w.0[1] = 3).unwrap();
        assert_eq!(g.checkpoint(0).err(), Some(Error::Busy));
        assert_eq!(g.restore(&before), Err(Error::Busy));
        release.send(()).unwrap();
        t.join().unwrap();
    });
    assert_eq!(read(&g), [2, 3, 0]);
    g.restore(&before).unwrap();
    assert_eq!(read(&g), [0; 3]);
}

#[test]
fn interrupted_step_never_becomes_a_valid_checkpoint() {
    let g = group(&Switch::new(Default::default()).unwrap());
    let before = g.checkpoint(0).unwrap();
    let result = catch_unwind(AssertUnwindSafe(|| {
        g.with(2, |w| {
            w.0[1] = 7;
            panic!("injected host failure")
        })
    }));
    assert!(result.is_err());
    assert_eq!(g.with(2, |_| ()), Err(Error::Poisoned));
    assert_eq!(g.checkpoint(0).err(), Some(Error::Poisoned));
    assert_eq!(g.restore(&before), Err(Error::Poisoned));
}

#[test]
fn writer_closes_admission_for_every_member_until_staging_finishes() {
    use std::sync::Barrier;

    // Pause only the first fork, while the checkpoint writer holds admission.
    struct Slow(Option<Arc<Barrier>>);
    impl Environment for Slow {
        type State = Option<Arc<Barrier>>;
        type Error = ();
        fn state(&mut self) -> &mut Self::State {
            &mut self.0
        }
        fn fork(state: &Self::State) -> Result<Self::State, ()> {
            if let Some(gate) = state {
                gate.wait();
                gate.wait();
            }
            Ok(None)
        }
    }

    let wait = Arc::new(Barrier::new(2));
    let group = Fleet::new(
        Switch::new(Default::default()).unwrap(),
        vec![Slow(Some(wait.clone())), Slow(None)],
    )
    .unwrap();
    thread::scope(|scope| {
        let writer = scope.spawn(|| group.checkpoint(0));
        wait.wait();
        let step = group.with(1, |_| ());
        let capture = group.checkpoint(0);
        wait.wait();
        assert_eq!(step, Err(Error::Busy));
        assert_eq!(capture.err(), Some(Error::Busy));
        writer.join().unwrap().unwrap();
    });
    group.with(1, |_| ()).unwrap();
}
