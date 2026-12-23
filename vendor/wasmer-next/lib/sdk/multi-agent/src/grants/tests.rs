//! The policy against real sockets on a switch, with options the Python guest cannot set.
use super::*;
use std::{net::Ipv4Addr, time::Duration};
use wlk_abi::{Errno, IpOption, MsgFlags, SocketLevel};
use wlk_vnet::{Control, Domain, Net, Network, SendMsg, Socket, SocketKind};
use wlk_vnet_switch::{Config, Switch};

const PORT: u16 = 7000;

fn ip(host: u8) -> IpAddr {
    Ipv4Addr::new(10, 77, 0, host).into()
}

/// World 0 may reach world 1 with `transport`; worlds 1 and 2 may reach nothing.
fn worlds(transport: Transport) -> (Arc<Turns>, Vec<Arc<Net>>) {
    let switch = Switch::new(Config::default()).unwrap();
    let turns = Turns::new();
    let nets = (0..3u8).map(|index| {
        let link = Link {
            index: index.into(),
            name: index.to_string(),
            address: ip(index + 1),
            reaches: (index == 0)
                .then(|| Peer {
                    name: "1".into(),
                    address: ip(2),
                    port: PORT,
                    transport,
                })
                .into_iter()
                .collect(),
            accepts: (index == 1 && transport == Transport::Tcp)
                .then(|| ip(1))
                .into_iter()
                .collect(),
            turns: turns.clone(),
        };
        let policy: Arc<dyn NetworkPolicy> = Arc::new(link);
        switch
            .network_with_policy(ip(index + 1), 24, Some(policy))
            .unwrap()
    });
    let nets = nets.collect();
    (turns, nets)
}

fn socket(net: &Net, kind: SocketKind) -> Arc<dyn Socket> {
    net.socket(Domain::Inet, kind, 0, 1).unwrap()
}

fn send(socket: &dyn Socket, to: Option<SocketAddr>, control: &[Control]) -> Result<usize, Errno> {
    socket.send(SendMsg {
        data: b"x",
        to,
        flags: MsgFlags(0),
        control,
        net_raw: false,
        now: Duration::ZERO,
    })
}

#[test]
fn only_the_holder_of_the_turn_may_send() {
    let (turns, nets) = worlds(Transport::Udp);
    let to = SocketAddr::new(ip(2), PORT);
    let receiver = socket(&nets[1], SocketKind::Datagram);
    receiver.bind(to, false).unwrap();
    let sender = socket(&nets[0], SocketKind::Datagram);
    // A connected socket is asked again for every datagram, so it is no way around a turn.
    turns.give(0);
    sender.connect(to).unwrap();
    assert_eq!(send(&*sender, None, &[]), Ok(1));
    turns.give(1);
    assert_eq!(send(&*sender, None, &[]), Err(Errno::EPERM));
    turns.close();
    assert_eq!(send(&*sender, Some(to), &[]), Err(Errno::EPERM));
    turns.open();
    assert_eq!(send(&*sender, Some(to), &[]), Ok(1));
    let traffic = turns.take();
    assert!(
        traffic
            .denials
            .iter()
            .all(|d| d.reason == DenialReason::OutOfTurn)
    );
    assert_eq!(traffic.denials.len(), 2);
    // Delivery is complete when a send returns.
    let mut buffer = [0; 8];
    assert_eq!(
        receiver
            .recv(&mut buffer, MsgFlags(0))
            .unwrap()
            .from
            .unwrap()
            .ip(),
        ip(1)
    );
    assert!(receiver.recv(&mut buffer, MsgFlags(0)).is_ok());
    assert_eq!(
        receiver.recv(&mut buffer, MsgFlags(0)).err(),
        Some(Errno::EAGAIN)
    );
}

#[test]
fn a_world_cannot_take_another_address() {
    let (turns, nets) = worlds(Transport::Udp);
    turns.open();
    let poser = socket(&nets[0], SocketKind::Datagram);
    poser
        .set_option(
            SocketLevel::SOL_IP.0,
            IpOption::IP_FREEBIND.0,
            &1i32.to_le_bytes(),
        )
        .unwrap();
    assert_eq!(
        poser.bind(SocketAddr::new(ip(3), PORT), false),
        Err(Errno::EPERM)
    );
    let mut info = [0; 12];
    info[4..8].copy_from_slice(&[10, 77, 0, 3]);
    let info = Control {
        level: SocketLevel::SOL_IP.0,
        kind: IpOption::IP_PKTINFO.0,
        data: info.to_vec(),
    };
    let to = SocketAddr::new(ip(2), PORT);
    assert_eq!(send(&*poser, Some(to), &[info]), Err(Errno::EINVAL));
}

#[test]
fn a_mapped_address_is_the_same_peer() {
    let (turns, nets) = worlds(Transport::Udp);
    turns.open();
    let sender = nets[0]
        .socket(Domain::Inet6, SocketKind::Datagram, 0, 1)
        .unwrap();
    let to = |host| format!("[::ffff:10.77.0.{host}]:{PORT}").parse().unwrap();
    assert_eq!(send(&*sender, Some(to(2)), &[]), Ok(1));
    assert_eq!(send(&*sender, Some(to(3)), &[]), Err(Errno::EPERM));
}

#[test]
fn a_tcp_grant_admits_the_client_and_not_the_reverse() {
    let (turns, nets) = worlds(Transport::Tcp);
    turns.open();
    let listeners: Vec<_> = nets
        .iter()
        .map(|net| {
            let listener = socket(net, SocketKind::Stream);
            listener
                .bind(SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), PORT), false)
                .unwrap();
            listener.listen(4).unwrap();
            listener
        })
        .collect();
    let connect = |from: usize, to: u8| {
        socket(&nets[from], SocketKind::Stream).connect(SocketAddr::new(ip(to), PORT))
    };
    let client = socket(&nets[0], SocketKind::Stream);
    let connected = client.connect(SocketAddr::new(ip(2), PORT));
    assert!(
        matches!(connected, Ok(()) | Err(Errno::EINPROGRESS)),
        "{connected:?}"
    );
    assert_eq!(listeners[1].accept().unwrap().peer.ip(), ip(1));
    for (from, to) in [(0, 3), (1, 1), (1, 3), (2, 1), (2, 2)] {
        assert_eq!(connect(from, to), Err(Errno::EPERM), "{from} to {to}");
    }
}

#[test]
fn a_flood_does_not_grow_the_log_without_end() {
    let (turns, nets) = worlds(Transport::Udp);
    turns.open();
    let sender = socket(&nets[0], SocketKind::Datagram);
    let ungranted = SocketAddr::new(ip(3), PORT);
    for _ in 0..MAX_ENTRIES + 10 {
        assert_eq!(send(&*sender, Some(ungranted), &[]), Err(Errno::EPERM));
    }
    let traffic = turns.take();
    assert_eq!((traffic.denials.len(), traffic.dropped), (MAX_ENTRIES, 10));
    assert_eq!(turns.take().dropped, 0);
}
