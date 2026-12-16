//! Connect independent Wasmer worlds through a virtual ring. No host networking.
use std::{net::SocketAddr, sync::Arc, time::Duration};
use wasmer_engine::{
    Engine, Instance, MemoryStyle, Module, Pages, Store, WorldExecutor, WorldSlot, imports,
    sys::{BaseTunables, NativeEngineExt},
};
use wlk_abi::{Errno, MsgFlags};
use wlk_checkpoint::{Environment, Fleet};
use wlk_vnet::{Domain, Network, SendMsg, Socket, SocketKind};
use wlk_vnet_switch::Switch;

const COUNT: usize = 4;
const MODULE: &str = r#"(module
  (memory (export "memory") 1 4)
  (global $counter (mut i32) (i32.const 0))
  (func (export "step") (param $input i32) (result i32)
    (global.set $counter (i32.add (global.get $counter) (i32.const 1)))
    (i32.store (i32.const 0)
      (i32.add (i32.mul (i32.load (i32.const 0)) (i32.const 3)) (local.get $input)))
    (i32.add (i32.load (i32.const 0)) (global.get $counter))))"#;

struct Guest {
    slot: WorldSlot<u64>,
    socket: Arc<dyn Socket>,
}
impl Environment for Guest {
    type State = WorldSlot<u64>;
    type Error = String;
    fn state(&mut self) -> &mut Self::State {
        &mut self.slot
    }
    fn fork(state: &Self::State) -> Result<Self::State, String> {
        state.fork_cow().map_err(|e| e.to_string())
    }
}
fn address(i: usize) -> SocketAddr {
    SocketAddr::new([192, 0, 2, 1 + (i % COUNT) as u8].into(), 8080)
}

fn send(g: &Fleet<Guest>, base: i32) {
    for i in 0..COUNT {
        g.with(i, |m| {
            assert_eq!(
                m.socket.send(SendMsg {
                    data: &(base + i as i32).to_le_bytes(),
                    to: Some(address(i + 1)),
                    flags: MsgFlags(0),
                    control: &[],
                    net_raw: false,
                    now: Duration::ZERO,
                }),
                Ok(4)
            );
        })
        .unwrap();
    }
}

fn step(g: &Fleet<Guest>, exec: &mut WorldExecutor) -> Vec<(i32, u64)> {
    (0..COUNT)
        .map(|i| {
            g.with(i, |m| {
                let mut buf = [0; 4];
                let r = m.socket.recv(&mut buf, MsgFlags(0)).unwrap();
                assert_eq!((r.from, r.len), (Some(address(i + COUNT - 1)), 4));
                assert_eq!(m.socket.recv(&mut [], MsgFlags(0)), Err(Errno::EAGAIN));
                exec.mount_slot(&m.slot).unwrap();
                let (store, inst, _, _, _) = exec.parts_mut();
                let call = inst
                    .exports
                    .get_typed_function::<i32, i32>(&*store, "step")
                    .unwrap();
                let output = call.call(store, i32::from_le_bytes(buf)).unwrap();
                m.slot = exec.checkpoint_slot(m.slot.context() + 1).unwrap();
                (output, *m.slot.context())
            })
            .unwrap()
        })
        .collect()
}

#[test]
fn restore_world_memory_hidden_globals_context_and_pending_udp_together() {
    let mut engine = Engine::default();
    engine.set_tunables(
        BaseTunables::new()
            .with_memory_style(MemoryStyle::Dynamic {
                offset_guard_size: 0,
            })
            .with_cow_memory(Pages::try_from_pages(4).unwrap()),
    );
    let mut store = Store::new(engine);
    let module = Module::new(&store, MODULE).unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let mut exec = WorldExecutor::from_single_instance(store, instance).unwrap();
    let sw = Switch::new(Default::default()).unwrap();
    let members = (0..COUNT)
        .map(|i| {
            let net = sw.network(address(i).ip(), 24).unwrap();
            let socket = net
                .socket(Domain::Inet, SocketKind::Datagram, 0, 1)
                .unwrap();
            socket.bind(address(i), false).unwrap();
            Guest {
                slot: exec.checkpoint_slot(0u64).unwrap(),
                socket,
            }
        })
        .collect();
    let group = Fleet::new(sw, members).unwrap();
    send(&group, 1);
    let before = group.checkpoint(4096).unwrap();
    let first = step(&group, &mut exec);
    assert_eq!(first, [(5, 1), (2, 1), (3, 1), (4, 1)]);
    send(&group, 10);
    let second = group.checkpoint(4096).unwrap();
    let expected = step(&group, &mut exec);
    assert_eq!(expected, [(27, 2), (15, 2), (19, 2), (23, 2)]);
    for _ in 0..16 {
        group.restore(&before).unwrap();
        assert_eq!(step(&group, &mut exec), first);
        send(&group, 100);
        assert_ne!(step(&group, &mut exec), expected);
        group.restore(&second).unwrap();
        assert_eq!(step(&group, &mut exec), expected);
    }
}
