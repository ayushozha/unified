use super::*;
use sha2::Digest as _;
const LIMITS: Limits = Limits {
    bytes: 4096,
    events: 100,
};
use wlk_abi::IpOption;
use wlk_vnet::{Control, Domain, Network, SocketKind};
use wlk_vnet_switch::Switch;

const CLIENT: u64 = 4;
const SERVER: u64 = 7;

fn endpoints(kind: SocketKind) -> (Arc<dyn Socket>, Arc<dyn Socket>, SocketAddr) {
    let switch = Switch::new(Default::default()).unwrap();
    let server = SocketAddr::new([192, 0, 2, 11].into(), 9000);
    let a = switch.network([192, 0, 2, 10].into(), 24).unwrap();
    let b = switch.network(server.ip(), 24).unwrap();
    let left = a.socket(Domain::Inet, kind, 0, 1).unwrap();
    let right = b.socket(Domain::Inet, kind, 0, 1).unwrap();
    right.bind(server, false).unwrap();
    if kind == SocketKind::Datagram {
        left.bind(SocketAddr::new([192, 0, 2, 10].into(), 9000), false)
            .unwrap();
        (left, right, server)
    } else {
        right.listen(1).unwrap();
        let result = left.connect(server);
        assert!(result.is_ok() || result == Err(Errno::EINPROGRESS));
        (left, right.accept().unwrap().socket, server)
    }
}

fn message(data: &[u8], to: Option<SocketAddr>) -> SendMsg<'_> {
    SendMsg {
        data,
        to,
        flags: MsgFlags(0),
        control: &[],
        net_raw: false,
        now: Duration::from_millis(100),
    }
}

#[test]
fn tcp_discard_does_not_capture_or_overwrite_stale_memory() {
    let (client, server, _) = endpoints(SocketKind::Stream);
    let mut log = Recorder::new(LIMITS).unwrap();
    // This send is deliberately outside capture. Neither the discarded
    // bytes nor stale destination memory should appear in the recording.
    client.send(message(b"secret", None)).unwrap();
    let mut old = *b"oldbuf";
    let r = log
        .recv(SERVER, &*server, &mut old, MsgFlags::MSG_TRUNC)
        .unwrap();
    assert_eq!(r.len, 6);
    assert_eq!(&old, b"oldbuf");
    let tape = log.export().unwrap();
    assert!(!tape.windows(6).any(|w| w == b"oldbuf" || w == b"secret"));
    let mut cursor = SocketReplay::new(&tape, LIMITS).unwrap();
    let mut new = *b"newbuf";
    assert_eq!(
        cursor.recv(Channel::Tcp(SERVER), &mut new, MsgFlags::MSG_TRUNC),
        Ok(Ok(r))
    );
    assert_eq!(&new, b"newbuf");
}

#[test]
fn tcp_partial_read_peek_would_block_eof_and_order_replay_without_sockets() {
    let (client, server, _) = endpoints(SocketKind::Stream);
    let mut log = Recorder::new(LIMITS).unwrap();
    let empty = MsgFlags(0);
    let mut buf = [0; 4];
    assert_eq!(
        log.recv(SERVER, &*server, &mut buf, empty),
        Err(Errno::EAGAIN)
    );
    let request = message(b"abcdef", None);
    assert_eq!(log.send(CLIENT, &*client, request), Ok(6));
    let peek = log
        .recv(SERVER, &*server, &mut buf, MsgFlags::MSG_PEEK)
        .unwrap();
    let first = log.recv(SERVER, &*server, &mut buf, empty).unwrap();
    assert_eq!(&buf, b"abcd");
    assert_eq!(log.shutdown(CLIENT, &*client, Shutdown::Write), Ok(()));
    let last = log.recv(SERVER, &*server, &mut buf, empty).unwrap();
    assert_eq!(&buf[..last.len], b"ef");
    let eof = log.recv(SERVER, &*server, &mut buf, empty).unwrap();
    assert_eq!(eof.len, 0);
    drop((client, server));

    let tape = log.export().unwrap();
    let mut cursor = SocketReplay::new(&tape, LIMITS).unwrap();
    let (a, b) = (Channel::Tcp(CLIENT), Channel::Tcp(SERVER));
    assert_eq!(cursor.send(b, request), Err(Divergence::OutOfOrder));
    buf.fill(0xff);
    assert_eq!(cursor.recv(b, &mut buf, empty), Ok(Err(Errno::EAGAIN)));
    assert_eq!(buf, [0xff; 4]);
    assert_eq!(
        cursor.send(a, message(b"abcdeg", None)),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(
        cursor.send(
            a,
            SendMsg {
                now: Duration::ZERO,
                ..request
            }
        ),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(cursor.send(a, request), Ok(Ok(6)));
    assert_eq!(
        cursor.recv(b, &mut buf, empty),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(
        cursor.recv(b, &mut buf[..2], MsgFlags::MSG_PEEK),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(buf, [0xff; 4]);
    let mut branch = cursor.clone();
    for c in [&mut cursor, &mut branch] {
        assert_eq!(
            c.recv(b, &mut buf, MsgFlags::MSG_PEEK),
            Ok(Ok(peek.clone()))
        );
        assert_eq!(&buf, b"abcd");
        assert_eq!(c.recv(b, &mut buf, empty), Ok(Ok(first.clone())));
        assert_eq!(c.shutdown(a, Shutdown::Both), Err(Divergence::WrongRequest));
        assert_eq!(c.shutdown(a, Shutdown::Write), Ok(Ok(())));
        buf.fill(0xff);
        assert_eq!(c.recv(b, &mut buf, empty), Ok(Ok(last.clone())));
        assert_eq!(buf, [b'e', b'f', 0xff, 0xff]);
        assert_eq!(c.recv(b, &mut buf, empty), Ok(Ok(eof.clone())));
        assert!(c.is_finished());
        assert_eq!(c.recv(b, &mut buf, empty), Err(Divergence::Exhausted));
    }
}

#[test]
fn udp_empty_datagram_source_and_full_length_survive_replay() {
    let (a, b, addr) = endpoints(SocketKind::Datagram);
    let mut log = Recorder::new(LIMITS).unwrap();
    let mut buf = [0; 3];
    let blank = message(b"", Some(addr));
    let payload = message(b"abcdef", Some(addr));
    assert_eq!(log.send(CLIENT, &*a, blank), Ok(0));
    assert_eq!(log.send(CLIENT, &*a, payload), Ok(6));
    let empty = log.recv(SERVER, &*b, &mut buf, MsgFlags(0)).unwrap();
    assert_eq!(empty.len, 0);
    let r = log
        .recv(SERVER, &*b, &mut buf, MsgFlags::MSG_TRUNC)
        .unwrap();
    assert_eq!(r.from, Some(a.local_addr().unwrap()));
    assert!(r.flags.contains(MsgFlags::MSG_TRUNC));
    // This backend only produces packet information for IPv6.
    assert!(r.control.is_empty());
    assert_eq!((r.len, r.full_len), (3, 6));
    drop((a, b));
    let tape = log.export().unwrap();
    let mut cursor = SocketReplay::new(&tape, LIMITS).unwrap();
    let (a, b) = (Channel::Udp(CLIENT), Channel::Udp(SERVER));
    assert_eq!(
        cursor.send(Channel::Tcp(CLIENT), blank),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(
        cursor.send(a, message(b"", None)),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(cursor.send(a, blank), Ok(Ok(0)));
    let control = [Control {
        level: 0,
        kind: IpOption::IP_TTL.0,
        data: vec![7],
    }];
    assert_eq!(
        cursor.send(
            a,
            SendMsg {
                control: &control,
                ..payload
            }
        ),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(cursor.send(a, payload), Ok(Ok(6)));
    buf.fill(0x55);
    assert_eq!(cursor.recv(b, &mut buf, MsgFlags(0)), Ok(Ok(empty)));
    assert_eq!(buf, [0x55; 3]);
    assert_eq!(cursor.recv(b, &mut buf, MsgFlags::MSG_TRUNC), Ok(Ok(r)));
    assert_eq!(&buf, b"abc");
    assert!(cursor.is_finished());
}

#[test]
fn ipv6_flow_and_scope_survive_encoding() {
    let addr = SocketAddr::V6(std::net::SocketAddrV6::new(
        "fe80::1".parse().unwrap(),
        9,
        41,
        7,
    ));
    let bytes = bincode::encode_to_vec(Address::from(addr), bincode::config::standard()).unwrap();
    let (decoded, n) =
        bincode::decode_from_slice::<Address, _>(&bytes, bincode::config::standard()).unwrap();
    assert_eq!(n, bytes.len());
    assert_eq!(SocketAddr::from(decoded), addr);
}

#[test]
fn refuses_inconsistent_lengths_and_malformed_control_before_playback() {
    let r = Received {
        data: b"four",
        full_len: 4,
        from: None,
        flags: 0,
        control: &[],
    };
    for received in [
        r,
        Received { full_len: 2, ..r },
        Received { full_len: 8, ..r },
        Received {
            data: b"ab",
            flags: MsgFlags::MSG_TRUNC.0,
            ..r
        },
        Received {
            control: &[255],
            ..r
        },
    ] {
        let capacity = if received == r { 3 } else { 4 };
        let event = Event::Socket(Frame {
            channel: Channel::Udp(3),
            action: Action::Recv {
                capacity,
                flags: 0,
                result: Ok(received),
            },
        });
        let mut bytes = crate::MAGIC.to_vec();
        bytes.extend(bincode::encode_to_vec(event, bincode::config::standard()).unwrap());
        bytes.extend_from_slice(&sha2::Sha256::digest(&bytes));
        assert!(matches!(
            SocketReplay::new(&bytes, LIMITS),
            Err(Error::Corrupt)
        ));
    }
}

#[test]
fn ipv6_receive_replays_real_control_bytes_in_order() {
    use wlk_abi::{Ipv6Option, SocketLevel};
    let switch = Switch::new(Default::default()).unwrap();
    let addr: SocketAddr = "[2001:db8::2]:9001".parse().unwrap();
    let a = switch.network("2001:db8::1".parse().unwrap(), 64).unwrap();
    let b = switch.network(addr.ip(), 64).unwrap();
    let left = a.socket(Domain::Inet6, SocketKind::Datagram, 0, 1).unwrap();
    let right = b.socket(Domain::Inet6, SocketKind::Datagram, 0, 1).unwrap();
    right.bind(addr, false).unwrap();
    for name in [Ipv6Option::IPV6_RECVPKTINFO, Ipv6Option::IPV6_RECVHOPLIMIT] {
        right
            .set_option(SocketLevel::SOL_IPV6.0, name.0, &1i32.to_le_bytes())
            .unwrap();
    }
    let mut log = Recorder::new(LIMITS).unwrap();
    let msg = message(b"v6", Some(addr));
    assert_eq!(log.send(CLIENT, &*left, msg), Ok(2));
    let mut buf = [0; 4];
    let r = log.recv(SERVER, &*right, &mut buf, MsgFlags(0)).unwrap();
    assert_eq!(r.control.len(), 2);
    assert_eq!(r.control[0].kind, Ipv6Option::IPV6_PKTINFO.0);
    assert_eq!(r.control[1].kind, Ipv6Option::IPV6_HOPLIMIT.0);
    let tape = log.export().unwrap();
    let mut cursor = SocketReplay::new(&tape, LIMITS).unwrap();
    assert_eq!(cursor.send(Channel::Udp(CLIENT), msg), Ok(Ok(2)));
    let mut out = [0; 4];
    assert_eq!(
        cursor.recv(Channel::Udp(SERVER), &mut out, MsgFlags(0)),
        Ok(Ok(r))
    );
    assert_eq!(out, buf);
    assert!(cursor.is_finished());
}

#[test]
fn rejects_out_of_range_socket_errors_even_on_a_rehashed_tape() {
    for code in [i32::MIN, -1, 0, 4096, i32::MAX] {
        let event = Event::Socket(Frame {
            channel: Channel::Tcp(2),
            action: Action::Shutdown {
                mode: 1,
                result: Err(code),
            },
        });
        let mut bytes = crate::MAGIC.to_vec();
        bytes.extend(bincode::encode_to_vec(event, bincode::config::standard()).unwrap());
        bytes.extend_from_slice(&sha2::Sha256::digest(&bytes));
        assert_eq!(decode(&bytes, LIMITS), Err(Error::Corrupt));
    }
}
