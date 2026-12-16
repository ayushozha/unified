//! The mutable guest bytes travel with the network. Kernel handles stay put.
use super::*;
use wlk_checkpoint::{Environment, Error, Fleet};

const MARKER: u32 = 0x900;
const MACHINES: usize = 8;

impl Environment for Machine {
    type State = FlatMemory;
    type Error = std::collections::TryReserveError;

    fn state(&mut self) -> &mut Self::State {
        &mut self.memory
    }
    fn fork(state: &Self::State) -> Result<Self::State, Self::Error> {
        let bytes = state.0.borrow();
        let mut owned = Vec::new();
        owned.try_reserve_exact(bytes.len())?;
        owned.extend_from_slice(&bytes);
        Ok(FlatMemory(owned.into()))
    }
}

struct System {
    group: Fleet<Machine>,
    links: Vec<(Fd, Fd)>,
}

impl System {
    fn new() -> Self {
        let switch = Switch::new(Default::default()).unwrap();
        let (nodes, links) = ring(&switch, MACHINES);
        let group = Fleet::new(switch, nodes).unwrap();
        Self { group, links }
    }
    fn send(&self) {
        for (i, &(client, _)) in self.links.iter().enumerate() {
            self.group
                .with(i, |m| {
                    let tag = (i as u64).to_le_bytes();
                    put(&m.memory, MARKER, &tag);
                    m.send(client, request(i).as_bytes(), &tag);
                })
                .unwrap();
        }
    }
    fn drain(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (i, &(_, server)) in self.links.iter().enumerate() {
            let dst = (i + 1) % MACHINES;
            self.group
                .with(dst, |m| {
                    let tag = (i as u64).to_le_bytes();
                    let (tcp, udp) =
                        m.receive(server, machine_addr(i), request(i).as_bytes(), &tag);
                    let marker = get(&m.memory, MARKER, 8);
                    assert_eq!(marker, (dst as u64).to_le_bytes());
                    bytes.extend(tcp);
                    bytes.extend(udp);
                    bytes.extend(marker);
                    put(&m.memory, MARKER, &[0xff; 8]);
                    assert_eq!(errno(m.datagram(1, MsgFlags(0))), Errno::EAGAIN);
                })
                .unwrap();
        }
        bytes
    }
}

#[test]
fn barrier_rewinds_eight_memories_and_pending_circular_traffic_together() {
    let system = System::new();
    system.send();
    assert!(matches!(
        system.group.checkpoint(1),
        Err(Error::Network(Errno::ENOBUFS))
    ));
    let image = system.group.checkpoint(MACHINES * 1024).unwrap();
    let reference = system.drain();
    for _ in 0..8 {
        system.group.restore(&image).unwrap();
        assert_eq!(system.drain(), reference);
    }
    system
        .group
        .with(0, |_| {
            assert!(matches!(system.group.restore(&image), Err(Error::Busy)));
            assert!(matches!(system.group.checkpoint(0), Err(Error::Busy)));
        })
        .unwrap();
    system.group.restore(&image).unwrap();
    assert_eq!(system.drain(), reference);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run with benchmarks/wlk/fleet.py on an idle Mac"]
fn measure_fleet() {
    use sha2::{Digest, Sha256};
    use std::time::Instant;
    let rewind = std::env::var_os("WLK_REWIND").is_some();
    let start = process_memory();
    let setup = Instant::now();
    let system = System::new();
    let setup_ns = setup.elapsed().as_nanos();
    if rewind {
        system.send();
    }
    let clock = Instant::now();
    let image = system.group.checkpoint(MACHINES * 1024).unwrap();
    let capture_ns = clock.elapsed().as_nanos();
    let charge = image.queued_bytes();
    let mut sha = Sha256::new();
    let mut step = || {
        let clock = Instant::now();
        system.group.restore(&image).unwrap();
        if !rewind {
            system.send();
        }
        let bytes = system.drain();
        let ns = clock.elapsed().as_nanos();
        sha.update(bytes);
        ns
    };
    let cold = step();
    let clock = Instant::now();
    let warm: Vec<_> = (0..2048).map(|_| step()).collect();
    let elapsed_ns = clock.elapsed().as_nanos();
    let live = process_memory();
    let hash: [u8; 32] = sha.finalize().into();
    println!(
        r#"WLK_RESULT {{"rewind":{rewind},"capture_ns":{capture_ns},"charge":{charge},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{hash:?}}}"#
    );
}
