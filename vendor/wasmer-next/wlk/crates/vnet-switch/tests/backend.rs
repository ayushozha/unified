use std::{net::SocketAddr, sync::Arc, time::Duration};
use wlk_abi::{Errno, IpOption, MsgFlags, SocketLevel, SocketOption};
use wlk_vnet::{
    Backend, Domain, NamespaceQueues, Network, PollMask, SendMsg, Shutdown, Socket, SocketKind,
    WaitQueue,
};
use wlk_vnet_switch::{Config, Switch};

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}
fn switch() -> Arc<Switch> {
    Switch::new(Config::default()).unwrap()
}
fn socket(net: &dyn Network, domain: Domain, kind: SocketKind) -> Arc<dyn Socket> {
    net.socket(domain, kind, 0, 1).unwrap()
}
fn send(s: &dyn Socket, bytes: &[u8], to: Option<SocketAddr>) -> Result<usize, Errno> {
    send_with(s, bytes, to, MsgFlags(0))
}
fn send_with(
    s: &dyn Socket,
    bytes: &[u8],
    to: Option<SocketAddr>,
    flags: MsgFlags,
) -> Result<usize, Errno> {
    s.send(SendMsg {
        data: bytes,
        to,
        flags,
        control: &[],
        net_raw: false,
        now: Duration::ZERO,
    })
}
fn receive(s: &dyn Socket) -> Vec<u8> {
    let mut b = [0; 64];
    let r = s.recv(&mut b, MsgFlags(0)).unwrap();
    b[..r.len].to_vec()
}
#[test]
fn machines_route_tcp_and_discover_only_live_nonloopback_listeners() {
    let sw = switch();
    let a = sw.network("192.0.2.10".parse().unwrap(), 24).unwrap();
    let b = sw.network("192.0.2.11".parse().unwrap(), 24).unwrap();
    let listener = socket(&*b, Domain::Inet, SocketKind::Stream);
    listener.bind(addr("0.0.0.0:9000"), false).unwrap();
    listener.listen(4).unwrap();
    let private = socket(&*b, Domain::Inet, SocketKind::Stream);
    private.bind(addr("127.0.0.1:9001"), false).unwrap();
    private.listen(1).unwrap();
    assert_eq!(
        sw.listeners().iter().map(|l| l.address).collect::<Vec<_>>(),
        [addr("192.0.2.11:9000")]
    );
    let client = socket(&*a, Domain::Inet, SocketKind::Stream);
    let r = client.connect(addr("192.0.2.11:9000"));
    assert!(r.is_ok() || r == Err(Errno::EINPROGRESS));
    let accepted = listener.accept().unwrap();
    assert_eq!(
        accepted.peer,
        client.local_addr().unwrap(),
        "switch routes preserve the guest source port"
    );
    assert_eq!(
        accepted.peer.ip(),
        "192.0.2.10".parse::<std::net::IpAddr>().unwrap()
    );
    assert_eq!(send(&*client, b"hello", None), Ok(5));
    assert_eq!(receive(&*accepted.socket), b"hello");
    accepted.socket.shutdown(Shutdown::Write).unwrap();
    assert!(client.poll(None).contains(PollMask::RDHUP));
    assert_eq!(receive(&*client), b"");
    assert_eq!(send(&*client, b"back", None), Ok(4));
    assert_eq!(receive(&*accepted.socket), b"back");
    drop(listener);
    assert!(sw.listeners().is_empty());
    let refused = socket(&*a, Domain::Inet, SocketKind::Stream);
    assert_eq!(
        refused.connect(addr("192.0.2.11:9001")),
        Err(Errno::ECONNREFUSED)
    );
}
#[test]
fn udp_peers_preserve_bound_source_empty_peek_and_truncation() {
    let sw = switch();
    let a = sw.network("192.0.2.10".parse().unwrap(), 24).unwrap();
    let b = sw.network("192.0.2.11".parse().unwrap(), 24).unwrap();
    let left = socket(&*a, Domain::Inet, SocketKind::Datagram);
    let right = socket(&*b, Domain::Inet, SocketKind::Datagram);
    left.bind(addr("0.0.0.0:8000"), false).unwrap();
    right.bind(addr("0.0.0.0:8000"), false).unwrap();
    assert_eq!(send(&*left, b"", Some(addr("192.0.2.11:8000"))), Ok(0));
    let mut bytes = [0; 2];
    let r = right.recv(&mut bytes, MsgFlags::MSG_PEEK).unwrap();
    assert_eq!(r.full_len, 0);
    assert_eq!(r.from, Some(addr("192.0.2.10:8000")));
    assert_eq!(right.recv(&mut bytes, MsgFlags(0)).unwrap().len, 0);
    send(&*right, b"four", r.from).unwrap();
    let r = left.recv(&mut bytes, MsgFlags::MSG_TRUNC).unwrap();
    assert_eq!(r.full_len, 4);
    assert_eq!(r.len, 2);
    assert_eq!(&bytes, b"fo");
    assert!(r.flags.contains(MsgFlags::MSG_TRUNC));
}
#[test]
fn connected_udp_refusal_is_consumed_once_by_next_send_or_recv() {
    let sw = switch();
    let a = sw.network("192.0.2.10".parse().unwrap(), 24).unwrap();
    let _b = sw.network("192.0.2.11".parse().unwrap(), 24).unwrap();
    let s = socket(&*a, Domain::Inet, SocketKind::Datagram);
    s.connect(addr("192.0.2.11:9000")).unwrap();
    assert_eq!(send(&*s, b"probe", None), Ok(5));
    assert!(s.poll(None).contains(PollMask::ERR));
    assert_eq!(send(&*s, b"probe", None), Err(Errno::ECONNREFUSED));
    assert!(!s.poll(None).contains(PollMask::ERR));
    assert_eq!(send(&*s, b"probe", None), Ok(5));
    assert_eq!(s.recv(&mut [0; 8], MsgFlags(0)), Err(Errno::ECONNREFUSED));
    assert_eq!(s.recv(&mut [0; 8], MsgFlags(0)), Err(Errno::EAGAIN));
    s.disconnect().unwrap();
    assert_eq!(send(&*s, b"probe", Some(addr("192.0.2.11:9000"))), Ok(5));
    assert_eq!(s.take_error(), None);
}
#[test]
fn recverr_quotes_unconnected_refusal_and_dequeue_clears_pollerr() {
    let sw = switch();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let _b = sw.backend("192.0.2.11".parse().unwrap()).unwrap();
    let ep = a.datagram(Domain::Inet, WaitQueue::new()).unwrap();
    ep.set_option(
        SocketLevel::SOL_IP.0,
        IpOption::IP_RECVERR.0,
        &1i32.to_le_bytes(),
    )
    .unwrap();
    ep.send_to(b"quote", addr("192.0.2.11:9000")).unwrap();
    assert!(ep.poll(None).contains(PollMask::ERR));
    let err = ep.take_queued_error().unwrap();
    assert_eq!(err.errno, Errno::ECONNREFUSED);
    assert_eq!((err.type_, err.code), (3, 3));
    assert_eq!(err.dst, Some(addr("192.0.2.11:9000")));
    assert_eq!(err.payload, b"quote");
    assert!(!ep.poll(None).contains(PollMask::ERR));
}
#[test]
fn ipv6_peers_use_the_same_backend_and_independent_ports() {
    let sw = switch();
    let a = sw.network("fd00::10".parse().unwrap(), 64).unwrap();
    let b = sw.network("fd00::11".parse().unwrap(), 64).unwrap();
    let s = socket(&*b, Domain::Inet6, SocketKind::Stream);
    s.bind(addr("[::]:8000"), false).unwrap();
    s.listen(1).unwrap();
    let c = socket(&*a, Domain::Inet6, SocketKind::Stream);
    let _ = c.connect(addr("[fd00::11]:8000"));
    let accepted = s.accept().unwrap().socket;
    send(&*c, b"v6", None).unwrap();
    assert_eq!(receive(&*accepted), b"v6");
    let d = socket(&*a, Domain::Inet6, SocketKind::Datagram);
    d.connect(addr("[fd00::11]:8001")).unwrap();
    send(&*d, b"v6", None).unwrap();
    assert_eq!(d.take_error(), Some(Errno::ECONNREFUSED));
}
#[test]
fn full_accept_queue_wakes_pending_connect_and_close_refuses_it() {
    let sw = switch();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let b = sw.network("192.0.2.11".parse().unwrap(), 24).unwrap();
    let l = socket(&*b, Domain::Inet, SocketKind::Stream);
    l.bind(addr("0.0.0.0:9000"), false).unwrap();
    l.listen(0).unwrap();
    let first = a
        .connect(addr("192.0.2.11:9000"), WaitQueue::new())
        .unwrap();
    let second = a
        .connect(addr("192.0.2.11:9000"), WaitQueue::new())
        .unwrap();
    assert_eq!(second.state(), wlk_vnet::StreamState::Connecting);
    let one = l.accept().unwrap();
    assert!(second.poll(None).contains(PollMask::OUT));
    let two = l.accept().unwrap();
    first.write(b"a").unwrap();
    second.write(b"b").unwrap();
    assert_eq!(receive(&*one.socket), b"a");
    assert_eq!(receive(&*two.socket), b"b");
    let third = a
        .connect(addr("192.0.2.11:9000"), WaitQueue::new())
        .unwrap();
    let fourth = a
        .connect(addr("192.0.2.11:9000"), WaitQueue::new())
        .unwrap();
    assert_eq!(fourth.state(), wlk_vnet::StreamState::Connecting);
    drop(l);
    assert!(fourth.poll(None).contains(PollMask::ERR));
    assert_eq!(fourth.take_error(), Some(Errno::ECONNREFUSED));
    drop(third);
}
#[test]
fn port_lifetime_duplicate_ownership_limits_and_switch_isolation() {
    let sw = Switch::new(Config {
        max_endpoints: 1,
        datagram_bytes: 768,
    })
    .unwrap();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    assert!(sw.backend("192.0.2.10".parse().unwrap()).is_err());
    let ep = a.datagram(Domain::Inet, WaitQueue::new()).unwrap();
    assert!(a.datagram(Domain::Inet, WaitQueue::new()).is_err());
    drop(a);
    assert!(sw.backend("192.0.2.10".parse().unwrap()).is_err());
    drop(ep);
    assert!(sw.backend("192.0.2.10".parse().unwrap()).is_ok());
    assert!(sw.backend("127.0.0.1".parse().unwrap()).is_err());
    let foreign = switch();
    let x = foreign.backend("192.0.2.11".parse().unwrap()).unwrap();
    assert!(matches!(
        x.connect(addr("192.0.2.10:8000"), WaitQueue::new()),
        Err(Errno::EHOSTUNREACH)
    ));
}
#[test]
fn published_datagrams_drop_until_attached_reset_state_and_stay_bound() {
    let sw = switch();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let b = sw.backend("192.0.2.11".parse().unwrap()).unwrap();
    let sender = a.datagram(Domain::Inet, WaitQueue::new()).unwrap();
    let (ep, publication) = b.publish_datagram(addr("192.0.2.11:0")).unwrap();
    let dst = publication.host_addr();
    assert_ne!(dst.port(), 0);
    sender.send_to(b"lost", dst).unwrap();
    assert_eq!(ep.recv_from(&mut [0; 8], false), Err(Errno::EAGAIN));
    ep.attach(Some(WaitQueue::new())).unwrap();
    sender.send_to(b"", dst).unwrap();
    assert_eq!(ep.recv_from(&mut [], false).unwrap().1, 0);
    sender.send_to(b"old", dst).unwrap();
    ep.attach(None).unwrap();
    ep.attach(Some(WaitQueue::new())).unwrap();
    assert_eq!(ep.recv_from(&mut [0; 8], false), Err(Errno::EAGAIN));
    drop(publication);
    assert!(b.publish_datagram(dst).is_err());
    drop(ep);
    assert!(b.publish_datagram(dst).is_ok());
}
#[test]
fn memory_stream_reuses_bounded_buffers_urgent_marks_and_unread_reset() {
    use wlk_vnet::{BackendStream, MemoryStream, Pollable};
    let [a, b] = MemoryStream::pair(
        [addr("192.0.2.10:1234"), addr("192.0.2.11:1234")],
        [WaitQueue::new(), WaitQueue::new()],
    );
    a.write_urgent(b"ab!").unwrap();
    let mut buf = [0; 8];
    assert_eq!(b.read(&mut buf, false), Ok(2));
    assert!(b.at_mark());
    assert!(b.poll(None).contains(PollMask::PRI));
    assert_eq!(b.read_urgent(true), Ok(b'!'));
    assert_eq!(b.read_urgent(false), Ok(b'!'));
    a.set_option(
        SocketLevel::SOL_SOCKET.0,
        SocketOption::SO_SNDBUF.0,
        &1i32.to_le_bytes(),
    )
    .unwrap();
    b.set_option(
        SocketLevel::SOL_SOCKET.0,
        SocketOption::SO_RCVBUF.0,
        &1i32.to_le_bytes(),
    )
    .unwrap();
    let n = a.write(&vec![0; 32768]).unwrap();
    assert!(n < 32768);
    assert_eq!(a.write(b"x"), Err(Errno::EAGAIN));
    drop(b);
    assert_eq!(a.take_error(), Some(Errno::ECONNRESET));
}

#[test]
fn already_resolved_udp_endpoint_attaches_through_net_publication_hook() {
    use wlk_vnet::{Net, NetConfig, Uplink};
    let sw = switch();
    let backend = sw.backend("192.0.2.11".parse().unwrap()).unwrap();
    let net = Net::new(
        NetConfig {
            uplink: Some(Uplink {
                v4: Some(("192.0.2.11".parse().unwrap(), 24, None)),
                ..Uplink::default()
            }),
            ..NetConfig::default()
        },
        Some(backend.clone()),
    );
    let s = socket(&*net, Domain::Inet, SocketKind::Datagram);
    s.bind(addr("0.0.0.0:8080"), false).unwrap();
    let pair = backend.publish_datagram(addr("192.0.2.11:0")).unwrap();
    let host = pair.1.host_addr();
    let publication = net.publish_udp_endpoint(pair, addr("0.0.0.0:8080"));
    assert_eq!(publication.host_addr(), host);
    let source = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let ep = source.datagram(Domain::Inet, WaitQueue::new()).unwrap();
    ep.send_to(b"adopted", host).unwrap();
    assert_eq!(receive(&*s), b"adopted");
}
#[test]
fn switched_established_stream_reads_reset_then_eof() {
    let sw = switch();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let b = sw.network("192.0.2.11".parse().unwrap(), 24).unwrap();
    let listener = socket(&*b, Domain::Inet, SocketKind::Stream);
    listener.bind(addr("0.0.0.0:9000"), false).unwrap();
    listener.listen(1).unwrap();
    let stream = a
        .connect(addr("192.0.2.11:9000"), WaitQueue::new())
        .unwrap();
    let accepted = listener.accept().unwrap().socket;
    stream.write(b"unread").unwrap();
    drop(accepted);
    assert_eq!(stream.read(&mut [0; 8], false), Err(Errno::ECONNRESET));
    assert_eq!(stream.read(&mut [0; 8], false), Ok(0));
}

#[test]
fn unbound_udp_source_port_and_reuseport_listener_survive_peer_routing() {
    let sw = switch();
    let a = sw.network("192.0.2.10".parse().unwrap(), 24).unwrap();
    let b = sw.network("192.0.2.11".parse().unwrap(), 24).unwrap();
    let left = socket(&*a, Domain::Inet, SocketKind::Datagram);
    let right = socket(&*b, Domain::Inet, SocketKind::Datagram);
    right.bind(addr("0.0.0.0:9000"), false).unwrap();
    left.connect(addr("192.0.2.11:9000")).unwrap();
    send(&*left, b"tuple", None).unwrap();
    let mut buf = [0; 8];
    let received = right.recv(&mut buf, MsgFlags(0)).unwrap();
    assert_eq!(received.from, Some(left.local_addr().unwrap()));
    send(&*right, b"reply", received.from).unwrap();
    assert_eq!(receive(&*left), b"reply");
    let make_listener = || {
        let s = socket(&*b, Domain::Inet, SocketKind::Stream);
        s.set_option(
            SocketLevel::SOL_SOCKET.0,
            SocketOption::SO_REUSEPORT.0,
            &1i32.to_le_bytes(),
        )
        .unwrap();
        s.bind(addr("0.0.0.0:8080"), false).unwrap();
        s.listen(1).unwrap();
        s
    };
    let first = make_listener();
    let second = make_listener();
    drop(first);
    assert!(
        sw.listeners()
            .iter()
            .any(|l| l.address == addr("192.0.2.11:8080"))
    );
    let client = socket(&*a, Domain::Inet, SocketKind::Stream);
    let _ = client.connect(addr("192.0.2.11:8080"));
    assert!(second.accept().is_ok());
}

#[test]
fn discovery_excludes_unreachable_freebind_and_wrong_family_listeners() {
    let sw = switch();
    let net = sw.network("192.0.2.10".parse().unwrap(), 24).unwrap();
    let nonlocal = socket(&*net, Domain::Inet, SocketKind::Stream);
    nonlocal
        .set_option(
            SocketLevel::SOL_IP.0,
            IpOption::IP_FREEBIND.0,
            &1i32.to_le_bytes(),
        )
        .unwrap();
    nonlocal.bind(addr("192.0.2.99:8000"), false).unwrap();
    nonlocal.listen(1).unwrap();
    let v6only = socket(&*net, Domain::Inet6, SocketKind::Stream);
    v6only
        .set_option(
            SocketLevel::SOL_IPV6.0,
            wlk_vnet::opts::IPV6_V6ONLY,
            &1i32.to_le_bytes(),
        )
        .unwrap();
    v6only.bind(addr("[::]:8001"), false).unwrap();
    v6only.listen(1).unwrap();
    assert!(sw.listeners().is_empty());
    let local = socket(&*net, Domain::Inet, SocketKind::Stream);
    local.bind(addr("0.0.0.0:8002"), false).unwrap();
    local.listen(1).unwrap();
    assert_eq!(sw.listeners().len(), 1);
    let index = net
        .interfaces()
        .into_iter()
        .find(|i| i.name == "eth0")
        .unwrap()
        .index;
    net.del_address(
        index,
        &wlk_vnet::iface::AddrMatch {
            v6: false,
            local: Some("192.0.2.10".parse().unwrap()),
            address: None,
            prefix_len: 24,
            label: None,
        },
    )
    .unwrap();
    assert!(
        sw.listeners().is_empty(),
        "a removed address is no longer reachable"
    );

    assert!(sw.backend("::ffff:192.0.2.10".parse().unwrap()).is_err());
}

fn namespaces() -> [Arc<wlk_vnet::Net>; 2] {
    let sw = switch();
    ["192.0.2.10", "192.0.2.11"].map(|ip| sw.network(ip.parse().unwrap(), 24).unwrap())
}

#[test]
fn namespace_image_tracks_both_directions_urgent_marks_cork_and_fin() {
    let nets = namespaces();
    let ep = addr("192.0.2.11:8010");
    let listener = socket(&*nets[1], Domain::Inet, SocketKind::Stream);
    listener.bind(ep, false).unwrap();
    listener.listen(1).unwrap();
    let a = socket(&*nets[0], Domain::Inet, SocketKind::Stream);
    assert!(matches!(a.connect(ep), Ok(()) | Err(Errno::EINPROGRESS)));
    assert!(matches!(
        NamespaceQueues::capture(&nets, 64),
        Err(Errno::EBUSY)
    ));
    let b = listener.accept().unwrap().socket;
    assert_eq!(send_with(&*a, b"abc!", None, MsgFlags::MSG_OOB), Ok(4));
    assert_eq!(send_with(&*b, b"more", None, MsgFlags::MSG_MORE), Ok(4));
    assert!(matches!(
        NamespaceQueues::capture(&nets[..1], 64),
        Err(Errno::EXDEV)
    ));
    assert!(matches!(
        NamespaceQueues::capture(&nets, 7),
        Err(Errno::ENOBUFS)
    ));
    let image = NamespaceQueues::capture(&nets, 8).unwrap();
    assert_eq!(image.charged_bytes(), 8);
    for _ in 0..3 {
        assert_eq!(receive(&*b), b"abc");
        assert!(b.at_mark().unwrap());
        let mut urgent = [0];
        assert_eq!(b.recv(&mut urgent, MsgFlags::MSG_OOB).unwrap().len, 1);
        assert_eq!(&urgent, b"!");
        assert_eq!(a.recv(&mut [0; 4], MsgFlags(0)), Err(Errno::EAGAIN));
        assert_eq!(send(&*b, b"!", None), Ok(1));
        assert_eq!(receive(&*a), b"more!");
        a.shutdown(Shutdown::Write).unwrap();
        assert!(receive(&*b).is_empty());
        image.restore(&nets).unwrap();
        assert!(!b.poll(None).contains(PollMask::RDHUP));
    }
    drop(b);
    assert_eq!(image.restore(&nets), Err(Errno::ESTALE));
}

#[test]
fn namespace_datagrams_preserve_peeks_truncation_sender_and_separate_branches() {
    let nets = namespaces();
    let ep = addr("192.0.2.11:8011");
    let a = socket(&*nets[0], Domain::Inet, SocketKind::Datagram);
    let b = socket(&*nets[1], Domain::Inet, SocketKind::Datagram);
    b.bind(ep, false).unwrap();
    assert_eq!(send(&*a, b"", Some(ep)), Ok(0));
    assert_eq!(send(&*a, b"payload", Some(ep)), Ok(7));
    // A wildcard bind retains its port while the route selects the source IP.
    let local = a.local_addr().unwrap();
    assert!(local.ip().is_unspecified());
    let routed = SocketAddr::new([192, 0, 2, 10].into(), local.port());
    assert_eq!(
        b.recv(&mut [], MsgFlags::MSG_PEEK).unwrap().from,
        Some(routed)
    );
    let before = NamespaceQueues::capture(&nets, 2048).unwrap();
    assert_eq!(before.charged_bytes(), 2 * 768 + 7);
    assert!(matches!(
        NamespaceQueues::capture(&nets, before.charged_bytes() - 1),
        Err(Errno::ENOBUFS)
    ));
    assert!(receive(&*b).is_empty());
    let after = NamespaceQueues::capture(&nets, 1024).unwrap();
    for _ in 0..3 {
        before.restore(&nets).unwrap();
        assert_eq!(b.recv(&mut [], MsgFlags::MSG_PEEK).unwrap().len, 0);
        assert_eq!(receive(&*b), b"");
        let mut buf = [0; 3];
        let r = b.recv(&mut buf, MsgFlags(0)).unwrap();
        assert_eq!(&buf, b"pay");
        assert_eq!((r.len, r.full_len), (3, 7));
        assert!(r.flags.contains(MsgFlags::MSG_TRUNC));
        assert_eq!(r.from, Some(routed));
        assert_eq!(b.recv(&mut [], MsgFlags(0)), Err(Errno::EAGAIN));
        after.restore(&nets).unwrap();
        assert_eq!(receive(&*b), b"payload");
    }
}

#[test]
fn namespace_restore_preflights_all_endpoints_including_rebound_ports() {
    let nets = namespaces();
    let [a, b] = nets
        .each_ref()
        .map(|net| socket(&**net, Domain::Inet, SocketKind::Datagram));
    let to = addr("192.0.2.10:8000");
    let from = addr("192.0.2.11:8001");
    a.bind(to, false).unwrap();
    b.bind(from, false).unwrap();
    assert_eq!(send(&*b, b"past", Some(to)), Ok(4));
    let saved = NamespaceQueues::capture(&nets, 1024).unwrap();
    assert_eq!(receive(&*a), b"past");
    assert_eq!(send(&*b, b"current", Some(to)), Ok(7));
    assert_eq!(saved.restore(&namespaces()), Err(Errno::ESTALE));
    assert!(matches!(
        NamespaceQueues::capture(&[nets[0].clone(), nets[0].clone()], 0),
        Err(Errno::EINVAL)
    ));
    drop(b);
    let other = socket(&*nets[1], Domain::Inet, SocketKind::Datagram);
    other.bind(from, false).unwrap();
    assert_eq!(saved.restore(&nets), Err(Errno::ESTALE));
    assert_eq!(receive(&*a), b"current");
}

#[test]
fn namespace_pending_datagram_can_be_flushed_more_than_once_after_rewind() {
    let nets = namespaces();
    let [a, b] = nets
        .each_ref()
        .map(|net| socket(&**net, Domain::Inet, SocketKind::Datagram));
    let to = addr("192.0.2.11:8018");
    b.bind(to, false).unwrap();
    a.bind(addr("192.0.2.10:8018"), false).unwrap();
    assert_eq!(send_with(&*a, b"held", Some(to), MsgFlags::MSG_MORE), Ok(4));
    let image = NamespaceQueues::capture(&nets, 4).unwrap();
    assert_eq!(image.charged_bytes(), 4);
    for end in [b'a', b'b'] {
        image.restore(&nets).unwrap();
        assert_eq!(send(&*a, &[end], None), Ok(1));
        assert_eq!(receive(&*b), [b'h', b'e', b'l', b'd', end]);
    }
}

#[test]
fn namespace_quoted_errors_and_pending_errno_are_reusable() {
    let nets = namespaces();
    let a = socket(&*nets[0], Domain::Inet, SocketKind::Datagram);
    a.set_option(
        SocketLevel::SOL_IP.0,
        IpOption::IP_RECVERR.0,
        &1i32.to_ne_bytes(),
    )
    .unwrap();
    let to = addr("192.0.2.11:8300");
    assert_eq!(send(&*a, b"quote", Some(to)), Ok(5));
    let image = NamespaceQueues::capture(&nets, 1024).unwrap();
    for _ in 0..2 {
        assert_eq!(a.take_error(), Some(Errno::ECONNREFUSED));
        let mut bytes = [0; 5];
        let error = a.recv(&mut bytes, MsgFlags::MSG_ERRQUEUE).unwrap();
        assert_eq!(&bytes, b"quote");
        assert_eq!(error.from, Some(to));
        assert!(!error.control.is_empty());
        assert_eq!(
            a.recv(&mut bytes, MsgFlags::MSG_ERRQUEUE),
            Err(Errno::EAGAIN)
        );
        image.restore(&nets).unwrap();
    }
}

#[test]
fn switch_checkpoint_rewinds_direct_tcp_both_ways_and_never_pins_ports() {
    let sw = switch();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let b = sw.network("192.0.2.11".parse().unwrap(), 24).unwrap();
    let l = socket(&*b, Domain::Inet, SocketKind::Stream);
    let addr = addr("192.0.2.11:9010");
    l.bind(addr, false).unwrap();
    l.listen(1).unwrap();
    let direct = a.connect(addr, WaitQueue::new()).unwrap();
    assert!(matches!(sw.checkpoint(128), Err(Errno::EBUSY)));
    let client = l.accept().unwrap().socket;
    assert!(matches!(
        NamespaceQueues::capture(std::slice::from_ref(&b), 128),
        Err(Errno::EOPNOTSUPP)
    ));
    assert_eq!(direct.write(b"alpha"), Ok(5));
    assert_eq!(send(&*client, b"beta", None), Ok(4));
    assert!(matches!(sw.checkpoint(8), Err(Errno::ENOBUFS)));
    let image = sw.checkpoint(9).unwrap();
    assert_eq!(image.charged_bytes(), 9);
    for _ in 0..3 {
        let mut data = [0; 4];
        assert_eq!(direct.read(&mut data, false), Ok(4));
        assert_eq!(&data, b"beta");
        direct.shutdown(Shutdown::Write).unwrap();
        assert_eq!(receive(&*client), b"alpha");
        assert!(receive(&*client).is_empty());
        sw.restore(&image).unwrap();
        assert!(!client.poll(None).contains(PollMask::RDHUP));
    }
    drop(client);
    assert_eq!(sw.restore(&image), Err(Errno::ESTALE));
    drop(direct);
    drop(a);
    assert!(sw.backend("192.0.2.10".parse().unwrap()).is_ok());
    assert_eq!(switch().restore(&image), Err(Errno::ESTALE));
}

#[test]
fn switch_checkpoint_bounds_backend_datagrams_and_quotes_together() {
    let sw = switch();
    let a = sw.backend("fd00::10".parse().unwrap()).unwrap();
    let b = sw.backend("fd00::11".parse().unwrap()).unwrap();
    let src = a.datagram(Domain::Inet6, WaitQueue::new()).unwrap();
    let (dst, publication) = b.publish_datagram(addr("[fd00::11]:9000")).unwrap();
    dst.attach(Some(WaitQueue::new())).unwrap();
    let target = publication.host_addr();
    src.send_to(&[], target).unwrap();
    src.send_to(b"payload", target).unwrap();
    src.set_option(
        SocketLevel::SOL_IPV6.0,
        wlk_abi::Ipv6Option::IPV6_RECVERR.0,
        &1i32.to_le_bytes(),
    )
    .unwrap();
    src.send_to(b"quote", addr("[fd00::11]:9001")).unwrap();
    let needed = 3 * 768 + 7 + 5;
    assert!(matches!(sw.checkpoint(needed - 1), Err(Errno::ENOBUFS)));
    let image = sw.checkpoint(needed).unwrap();
    assert_eq!(image.charged_bytes(), needed);
    for _ in 0..3 {
        assert_eq!(src.take_error(), Some(Errno::ECONNREFUSED));
        assert_eq!(src.take_queued_error().unwrap().payload, b"quote");
        assert_eq!(src.take_queued_error(), None);
        let (n, full, from) = dst.recv_from(&mut [], true).unwrap();
        assert_eq!((n, full, from.ip()), (0, 0, "fd00::10".parse().unwrap()));
        dst.recv_from(&mut [], false).unwrap();
        let mut buf = [0; 2];
        assert_eq!(dst.recv_from(&mut buf, false), Ok((2, 7, from)));
        assert_eq!(&buf, b"pa");
        assert_eq!(dst.recv_from(&mut buf, false), Err(Errno::EAGAIN));
        sw.restore(&image).unwrap();
    }
}

#[test]
fn switch_checkpoint_invalidated_attachment_cannot_replace_other_queues() {
    let sw = switch();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let b = sw.backend("192.0.2.11".parse().unwrap()).unwrap();
    let (left, pub_left) = a.publish_datagram(addr("192.0.2.10:8051")).unwrap();
    let (right, pub_right) = b.publish_datagram(addr("192.0.2.11:8051")).unwrap();
    left.attach(Some(WaitQueue::new())).unwrap();
    right.attach(Some(WaitQueue::new())).unwrap();
    right.send_to(b"left", pub_left.host_addr()).unwrap();
    left.send_to(b"right", pub_right.host_addr()).unwrap();
    let image = sw.checkpoint(2048).unwrap();
    left.recv_from(&mut [], false).unwrap();
    right.send_to(b"new", pub_left.host_addr()).unwrap();
    right.attach(None).unwrap();
    right.attach(Some(WaitQueue::new())).unwrap();
    assert_eq!(sw.restore(&image), Err(Errno::ESTALE));
    let mut buf = [0; 3];
    assert_eq!(left.recv_from(&mut buf, false).unwrap().1, 3);
    assert_eq!(&buf, b"new");
    assert_eq!(right.recv_from(&mut [], false), Err(Errno::EAGAIN));
}

#[test]
fn switch_checkpoint_wakes_existing_waiters_and_replaces_both_queues() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Observe(AtomicUsize);
    impl wlk_wait::WaitEntry for Observe {
        fn wake(&self, _: PollMask) -> bool {
            // A waiter may only signal here. Read the sockets after wake returns.
            self.0.fetch_add(1, Ordering::Release);
            true
        }
    }
    let sw = switch();
    let a = sw.backend("192.0.2.10".parse().unwrap()).unwrap();
    let b = sw.backend("192.0.2.11".parse().unwrap()).unwrap();
    let (left, pub_left) = a.publish_datagram(addr("192.0.2.10:8053")).unwrap();
    let (right, pub_right) = b.publish_datagram(addr("192.0.2.11:8053")).unwrap();
    let queue = WaitQueue::new();
    left.attach(Some(queue.clone())).unwrap();
    right.attach(Some(WaitQueue::new())).unwrap();
    right.send_to(b"left", pub_left.host_addr()).unwrap();
    left.send_to(b"right", pub_right.host_addr()).unwrap();
    let image = sw.checkpoint(2048).unwrap();
    left.recv_from(&mut [], false).unwrap();
    right.recv_from(&mut [], false).unwrap();
    let obs = Arc::new(Observe(AtomicUsize::new(0)));
    let _registration = queue.add(obs.clone());
    sw.restore(&image).unwrap();
    assert_eq!(obs.0.load(Ordering::Acquire), 1);
    assert_eq!((left.input_len(), right.input_len()), (4, 5));
    right.attach(None).unwrap();
    assert_eq!(sw.restore(&image), Err(Errno::ESTALE));
    assert_eq!(obs.0.load(Ordering::Acquire), 1);
}
