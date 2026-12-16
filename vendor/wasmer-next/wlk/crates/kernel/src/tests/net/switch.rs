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
    kernel: Kernel,
    task: TaskId,
    memory: FlatMemory,
    address: SocketAddr,
    listener: Fd,
    udp: Fd,
}

impl Machine {
    fn new(switch: &Arc<Switch>, i: usize) -> Self {
        let ip = [10, 42, (i / 254) as u8, (1 + i % 254) as u8].into();
        let address = SocketAddr::new(ip, SERVICE);
        let net = switch.network(ip, 16).expect("unique machine");
        let (kernel, task, memory) = super::super::cred::machine_with(|k| k.with_network(net));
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
