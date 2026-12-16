//! One kernel per machine on the same socket-level switch. No host uplink.
use super::*;
use wlk_vnet_switch::Switch;

const SERVICE: u16 = 8080;
const ADDRESS: u32 = 0x200;
const PEER: u32 = 0x300;
const LEN: u32 = 0x310;
const TX: u32 = 0x400;
const RX: u32 = 0x800;
const NONBLOCK: i32 = SocketFlags::SOCK_NONBLOCK.0 as i32;
const FLEET: usize = 1024;

struct Machine {
    net: Arc<wlk_vnet::Net>,
    kernel: Kernel,
    task: TaskId,
    memory: FlatMemory,
    address: SocketAddr,
    listener: Fd,
    udp: Fd,
}

fn machine_addr(i: usize) -> SocketAddr {
    let ip = [10, 42, (i / 254) as u8, (1 + i % 254) as u8].into();
    SocketAddr::new(ip, SERVICE)
}

impl Machine {
    fn new(switch: &Arc<Switch>, i: usize) -> Self {
        let address = machine_addr(i);
        let ip = address.ip();
        let net = switch.network(ip, 16).expect("unique machine");
        let (kernel, task, memory) =
            super::super::cred::machine_with(|k| k.with_network(net.clone()));
        let caller = Caller::new(task, &memory);
        let listener = socket(&kernel, &caller, STREAM | NONBLOCK);
        let udp = socket(&kernel, &caller, DGRAM | NONBLOCK);
        put(&memory, ADDRESS, &crate::socket::encode(address));
        for fd in [listener, udp] {
            assert_eq!(
                block_on(kernel.bind(&caller, fd, GuestPtr::new(ADDRESS), 16)),
                Ok(0)
            );
        }
        assert_eq!(block_on(kernel.listen(&caller, listener, 1)), Ok(0));
        Self {
            net,
            kernel,
            task,
            memory,
            address,
            listener,
            udp,
        }
    }

    fn caller(&self) -> Caller<'_> {
        Caller::new(self.task, &self.memory)
    }

    /// One outgoing edge per machine. Keep the destination in guest memory for UDP.
    fn connect(&self, next: &Self) -> (Fd, Fd) {
        let caller = self.caller();
        let client = socket(&self.kernel, &caller, STREAM | NONBLOCK);
        put(&self.memory, ADDRESS, &crate::socket::encode(next.address));
        let result = block_on(
            self.kernel
                .connect(&caller, client, GuestPtr::new(ADDRESS), 16),
        );
        assert!(
            matches!(result, Ok(0) | Err(SysErr::Errno(Errno::EINPROGRESS))),
            "{result:?}"
        );
        put(&next.memory, LEN, &16u32.to_le_bytes());
        let server = block_on(next.kernel.accept4(
            &next.caller(),
            next.listener,
            GuestPtrMut::new(PEER),
            GuestPtrMut::new(LEN),
            SocketFlags::SOCK_NONBLOCK,
        ))
        .expect("connection on next machine");
        put(&self.memory, LEN, &16u32.to_le_bytes());
        assert_eq!(
            block_on(self.kernel.getsockname(
                &caller,
                client,
                GuestPtrMut::new(PEER),
                GuestPtrMut::new(LEN)
            )),
            Ok(0)
        );
        let local = read_sockaddr(&self.memory, PEER);
        assert_eq!(local.ip(), self.address.ip());
        assert_eq!(read_sockaddr(&next.memory, PEER), local);
        (client, server)
    }

    fn send(&self, client: Fd, http: &[u8], tag: &[u8]) {
        let caller = self.caller();
        let n = http.len() as u32;
        put(&self.memory, TX, http);
        assert_eq!(
            send_bytes(&self.kernel, &caller, client, TX, n, MsgFlags(0)),
            Ok(n)
        );
        put(&self.memory, TX, tag);
        let n = tag.len() as u32;
        assert_eq!(
            block_on(self.kernel.sendto(
                &caller,
                self.udp,
                UserSlice::new(TX, n),
                MsgFlags(0),
                GuestPtr::new(ADDRESS),
                16
            )),
            Ok(n)
        );
    }

    fn datagram(&self, size: u32, flags: MsgFlags) -> SysResult<u32> {
        put(&self.memory, LEN, &16u32.to_le_bytes());
        block_on(self.kernel.recvfrom(
            &self.caller(),
            self.udp,
            UserSliceMut::new(RX, size),
            flags,
            GuestPtrMut::new(PEER),
            GuestPtrMut::new(LEN),
        ))
    }

    fn receive(&self, server: Fd, src: SocketAddr, http: &[u8], tag: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let n = http.len() as u32;
        assert_eq!(
            block_on(
                self.kernel
                    .read(&self.caller(), server, UserSliceMut::new(RX, n))
            ),
            Ok(n)
        );
        let tcp = get(&self.memory, RX, http.len());
        assert_eq!(tcp, http);
        let n = tag.len() as u32;
        assert_eq!(self.datagram(n, MsgFlags(0)), Ok(n));
        assert_eq!(read_sockaddr(&self.memory, PEER), src);
        let udp = get(&self.memory, RX, tag.len());
        assert_eq!(udp, tag);
        (tcp, udp)
    }
}

fn ring(switch: &Arc<Switch>, size: usize) -> (Vec<Machine>, Vec<(Fd, Fd)>) {
    let nodes: Vec<_> = (0..size).map(|i| Machine::new(switch, i)).collect();
    assert_eq!(switch.listeners().len(), size);
    let links = nodes
        .iter()
        .enumerate()
        .map(|(i, node)| node.connect(&nodes[(i + 1) % size]))
        .collect();
    (nodes, links)
}

fn request(i: usize) -> String {
    format!("GET /{i:08x} HTTP/1.1\r\nHost: service\r\n\r\n")
}

#[test]
fn routes_both_protocols_across_1024_independent_kernels() {
    let switch = Switch::new(Default::default()).expect("switch");
    let (nodes, links) = ring(&switch, FLEET);
    for (i, node) in nodes.iter().enumerate() {
        node.send(links[i].0, request(i).as_bytes(), &i.to_le_bytes());
    }
    // Queue every transfer before reading any of them, in the reverse order.
    for (i, node) in nodes.iter().enumerate().rev() {
        let next = &nodes[(i + 1) % FLEET];
        next.receive(
            links[i].1,
            node.address,
            request(i).as_bytes(),
            &i.to_le_bytes(),
        );
        assert_eq!(errno(next.datagram(1, MsgFlags(0))), Errno::EAGAIN);
    }
    let address = nodes[0].address.ip();
    assert!(switch.network(address, 16).is_err());
    drop(nodes);
    assert!(switch.listeners().is_empty());
    assert!(switch.network(address, 16).is_ok());
}

#[test]
fn duplicate_binds_and_half_closes_preserve_inflight_bytes() {
    let switch = Switch::new(Default::default()).expect("switch");
    let a = Machine::new(&switch, 0);
    let b = Machine::new(&switch, 1);
    for kind in [STREAM, DGRAM] {
        let fd = socket(&a.kernel, &a.caller(), kind);
        let bind = block_on(a.kernel.bind(&a.caller(), fd, GuestPtr::new(ADDRESS), 16));
        assert_eq!(errno(bind), Errno::EADDRINUSE);
    }
    let (client, server) = a.connect(&b);
    a.send(client, b"one", b"");
    a.send(client, b"two", b"last");
    assert_eq!(
        block_on(
            a.kernel
                .shutdown(&a.caller(), client, wlk_abi::ShutdownHow::SHUT_WR)
        ),
        Ok(0)
    );

    // The empty datagram survives a peek and consumes exactly one message.
    assert_eq!(b.datagram(1, MsgFlags::MSG_PEEK), Ok(0));
    assert_eq!(read_sockaddr(&b.memory, PEER), a.address);
    assert_eq!(b.datagram(1, MsgFlags(0)), Ok(0));
    assert_eq!(b.datagram(2, MsgFlags::MSG_TRUNC), Ok(4));
    assert_eq!(get(&b.memory, RX, 2), b"la");
    assert_eq!(errno(b.datagram(1, MsgFlags(0))), Errno::EAGAIN);

    // A failed stream copy must leave both writes available ahead of EOF.
    let read = |at| block_on(b.kernel.read(&b.caller(), server, UserSliceMut::new(at, 6)));
    assert_eq!(errno(read(u32::MAX)), Errno::EFAULT);
    assert_eq!(read(RX), Ok(6));
    assert_eq!(get(&b.memory, RX, 6), b"onetwo");
    assert_eq!(read(RX), Ok(0));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run with benchmarks/wlk/switch.py on an idle Mac"]
fn measure_ring() {
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    let size = if std::env::var_os("WLK_FLEET").is_some() {
        FLEET
    } else {
        2
    };
    let start = process_memory();
    let now = Instant::now();
    let switch = Switch::new(Default::default()).expect("switch");
    let (nodes, links) = ring(&switch, size);
    let setup_ns = now.elapsed().as_nanos();
    let mut sha = Sha256::new();
    let mut transfer = |i: usize, warm: bool| {
        let from = i % size;
        let node = &nodes[from];
        let next = &nodes[(from + 1) % size];
        let (client, server) = links[from];
        let http = request(i);
        let tag = i.to_le_bytes();
        let t = Instant::now();
        node.send(client, http.as_bytes(), &tag);
        let (tcp, udp) = next.receive(server, node.address, http.as_bytes(), &tag);
        let nanos = t.elapsed().as_nanos();
        if warm {
            sha.update(tcp);
            sha.update(udp);
        }
        nanos
    };
    let cold: Vec<_> = (0..size).map(|i| transfer(i, false)).collect();
    let now = Instant::now();
    let warm: Vec<_> = (0..16384).map(|i| transfer(i, true)).collect();
    let elapsed_ns = now.elapsed().as_nanos();
    let live = process_memory();
    let hash: [u8; 32] = sha.finalize().into();
    println!(
        r#"WLK_RESULT {{"machines":{size},"setup_ns":{setup_ns},"cold":{cold:?},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{hash:?}}}"#
    );
    drop(nodes);
    assert!(switch.listeners().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run with benchmarks/wlk/socket_replay.py on an idle Mac"]
fn measure_socket_replay() {
    use sha2::{Digest, Sha256};
    use std::{fs, io::Write, time::Instant};
    use wlk_record::{
        Limits, Recorder,
        network::{Channel, SocketReplay},
    };
    const N: usize = 8192;
    const LIMITS: Limits = Limits {
        bytes: 4 << 20,
        events: 4 * (N as u32 + 1),
    };
    let path = std::env::var_os("WLK_TAPE").expect("temporary tape path");
    let replay = std::env::var_os("WLK_REPLAY").is_some();
    let start = process_memory();
    let begin = Instant::now();
    let mut log = Recorder::new(LIMITS).expect("log");
    let tape = replay.then(|| fs::read(&path).expect("previous recording"));
    let mut cursor = tape
        .as_deref()
        .map(|t| SocketReplay::new(t, LIMITS).expect("valid tape"));
    let machines = (!replay).then(|| ring(&Switch::new(Default::default()).expect("switch"), 2));
    let sockets = machines.as_ref().map(|(nodes, links)| {
        let socket = |machine: &Machine, fd| {
            machine
                .kernel
                .file(machine.task, fd)
                .unwrap()
                .downcast::<crate::socket::SocketFile>()
                .unwrap()
                .socket
                .clone()
        };
        [
            socket(&nodes[0], links[0].0),
            socket(&nodes[1], links[0].1),
            socket(&nodes[0], nodes[0].udp),
            socket(&nodes[1], nodes[1].udp),
        ]
    });
    let setup_ns = begin.elapsed().as_nanos();
    let mut calls = 0;
    let mut sha = Sha256::new();
    let mut step = |i: usize| {
        let http = request(i);
        let tag = (i as u64).to_le_bytes();
        let mut buffers = [[0; 64]; 2];
        let now = Instant::now();
        for (j, data) in [http.as_bytes(), &tag[..]].into_iter().enumerate() {
            let tx = 2 * j;
            let rx = tx + 1;
            let msg = SendMsg {
                data,
                to: (j == 1).then(|| machine_addr(1)),
                flags: MsgFlags(0),
                net_raw: false,
                control: &[],
                now: Duration::from_micros(i as u64),
            };
            let buf = &mut buffers[j];
            let received = if let Some(s) = sockets.as_ref() {
                assert_eq!(log.send(tx as u64, &*s[tx], msg), Ok(data.len()));
                calls += 2;
                log.recv(rx as u64, &*s[rx], buf, MsgFlags(0))
                    .expect("received")
            } else {
                let channel = |id: usize| {
                    if j == 0 {
                        Channel::Tcp(id as u64)
                    } else {
                        Channel::Udp(id as u64)
                    }
                };
                let player = cursor.as_mut().expect("playback");
                assert_eq!(player.send(channel(tx), msg), Ok(Ok(data.len())));
                player
                    .recv(channel(rx), buf, MsgFlags(0))
                    .expect("match")
                    .expect("received")
            };
            assert_eq!(received.len, data.len());
            assert_eq!(received.from, (j == 1).then(|| machine_addr(0)));
            assert_eq!(&buf[..received.len], data);
        }
        let ns = now.elapsed().as_nanos();
        sha.update(&buffers[0][..http.len()]);
        sha.update(&buffers[1][..tag.len()]);
        ns
    };
    let cold = step(0);
    let now = Instant::now();
    let warm: Vec<_> = (1..=N).map(&mut step).collect();
    let elapsed_ns = now.elapsed().as_nanos();
    let live = process_memory();
    let hash: [u8; 32] = sha.finalize().into();
    if let Some(cursor) = cursor {
        assert!(cursor.is_finished());
        assert_eq!(calls, 0);
    } else {
        assert_eq!(calls, 4 * (N + 1));
        fs::File::create_new(path)
            .expect("fresh file")
            .write_all(&log.export().expect("complete"))
            .expect("save");
    }
    println!(
        r#"WLK_RESULT {{"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{hash:?},"calls":{calls}}}"#
    );
}

#[test]
fn restores_all_inflight_namespace_queues_before_resuming_the_fleet() {
    let switch = Switch::new(Default::default()).unwrap();
    let (nodes, links) = ring(&switch, FLEET);
    let nets: Vec<_> = nodes.iter().map(|m| m.net.clone()).collect();
    for (i, node) in nodes.iter().enumerate() {
        node.send(links[i].0, request(i).as_bytes(), &i.to_le_bytes());
    }
    let saved = wlk_vnet::NamespaceQueues::capture(&nets, FLEET * 1024).unwrap();
    assert!(saved.charged_bytes() >= FLEET * (request(0).len() + 8));
    for run in 0..3 {
        if run != 0 {
            saved.restore(&nets).unwrap();
        }
        for (i, node) in nodes.iter().enumerate().rev() {
            let next = &nodes[(i + 1) % FLEET];
            next.receive(
                links[i].1,
                node.address,
                request(i).as_bytes(),
                &i.to_le_bytes(),
            );
            assert_eq!(errno(next.datagram(8, MsgFlags(0))), Errno::EAGAIN);
        }
    }
    drop(nodes);
    drop(nets);
    assert!(switch.listeners().is_empty());
    drop(saved);
}

struct Direct {
    tcp: Arc<dyn wlk_vnet::BackendStream>,
    udp: wlk_vnet::PublishedDatagram,
    server: Fd,
}

impl Direct {
    fn connect(switch: &Arc<Switch>, b: &Machine) -> Self {
        use wlk_vnet::Backend;
        let source = machine_addr(2);
        let port = switch.backend(source.ip()).unwrap();
        let tcp = port.connect(b.address, WaitQueue::new()).unwrap();
        put(&b.memory, LEN, &16u32.to_le_bytes());
        let server = block_on(b.kernel.accept4(
            &b.caller(),
            b.listener,
            GuestPtrMut::new(PEER),
            GuestPtrMut::new(LEN),
            SocketFlags::SOCK_NONBLOCK,
        ))
        .unwrap();
        let udp = port.publish_datagram(source).unwrap();
        udp.0.attach(Some(WaitQueue::new())).unwrap();
        Self { tcp, udp, server }
    }

    fn send(&self, b: &Machine, http: &[u8], tag: &[u8]) {
        assert_eq!(self.tcp.write(http), Ok(http.len()));
        assert_eq!(self.udp.0.send_to(tag, b.address), Ok(tag.len()));
    }

    fn receive(&self, b: &Machine, http: &[u8], tag: &[u8]) -> (Vec<u8>, Vec<u8>) {
        b.receive(self.server, self.udp.1.host_addr(), http, tag)
    }
}

#[test]
fn combined_switch_restore_keeps_guest_and_direct_payloads_separate() {
    let switch = Switch::new(Default::default()).unwrap();
    let (nodes, links) = ring(&switch, 2);
    let (a, b) = (&nodes[0], &nodes[1]);
    let peer = Direct::connect(&switch, b);
    a.send(links[0].0, b"guest", b"first");
    peer.send(b, b"backend", b"next");
    let image = switch.checkpoint(2048).unwrap();
    assert_eq!(image.charged_bytes(), 2 * 768 + 5 + 5 + 7 + 4);
    for _ in 0..3 {
        b.receive(links[0].1, a.address, b"guest", b"first");
        peer.receive(b, b"backend", b"next");
        assert_eq!(errno(b.datagram(1, MsgFlags(0))), Errno::EAGAIN);
        switch.restore(&image).unwrap();
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run with benchmarks/wlk/namespace_queues.py on an idle Mac"]
fn measure_namespace_queues() {
    measure_queues(false);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run with benchmarks/wlk/switch_checkpoint.py on an idle Mac"]
fn measure_switch_checkpoint() {
    measure_queues(true);
}

#[cfg(target_os = "macos")]
fn measure_queues(whole: bool) {
    use sha2::{Digest, Sha256};
    use std::time::Instant;
    let rewind = std::env::var_os("WLK_REWIND").is_some();
    let start = process_memory();
    let setup = Instant::now();
    let switch = Switch::new(Default::default()).unwrap();
    let (nodes, links) = ring(&switch, 2);
    let nets: Vec<_> = nodes.iter().map(|m| m.net.clone()).collect();
    let (a, b) = (&nodes[0], &nodes[1]);
    let (client, server) = links[0];
    let http = request(0);
    let tag = 0u64.to_le_bytes();
    let direct = whole.then(|| Direct::connect(&switch, b));
    let send = || {
        a.send(client, http.as_bytes(), &tag);
        if let Some(peer) = &direct {
            peer.send(b, b"backend", b"next");
        }
    };
    let setup_ns = setup.elapsed().as_nanos();
    send();
    let timer = Instant::now();
    let image =
        (rewind && !whole).then(|| wlk_vnet::NamespaceQueues::capture(&nets, 1024).unwrap());
    let combined = (rewind && whole).then(|| switch.checkpoint(2048).unwrap());
    let capture_ns = timer.elapsed().as_nanos();
    b.receive(server, a.address, http.as_bytes(), &tag);
    if let Some(peer) = &direct {
        peer.receive(b, b"backend", b"next");
    }
    let mut sha = Sha256::new();
    let mut step = || {
        let t = Instant::now();
        if let Some(image) = &image {
            image.restore(&nets).unwrap();
        } else if let Some(saved) = &combined {
            switch.restore(saved).unwrap();
        } else {
            send();
        }
        let (tcp, udp) = b.receive(server, a.address, http.as_bytes(), &tag);
        let other = direct
            .as_ref()
            .map(|peer| peer.receive(b, b"backend", b"next"));
        let ns = t.elapsed().as_nanos();
        sha.update(tcp);
        sha.update(udp);
        if let Some((tcp, udp)) = other {
            sha.update(tcp);
            sha.update(udp);
        }
        ns
    };
    let cold = step();
    let now = Instant::now();
    let warm: Vec<_> = (0..8192).map(|_| step()).collect();
    let elapsed_ns = now.elapsed().as_nanos();
    let live = process_memory();
    let hash: [u8; 32] = sha.finalize().into();
    let charge = image.as_ref().map_or(0, |s| s.charged_bytes())
        + combined.as_ref().map_or(0, |s| s.charged_bytes());
    println!(
        r#"WLK_RESULT {{"rewind":{rewind},"capture_ns":{capture_ns},"charge":{charge},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{hash:?}}}"#
    );
}

mod fleet;
