//! Golden bytes for the classic relay wire format.
//!
//! The frames below were produced by the stock v1 relay's own record types
//! (`virtual-net`'s `MessageRequest`/`MessageResponse` at wasmerio/wasmer
//! `427c4cbfc5b805b109f0fba93ad26573cf6c3774`, bincode legacy encoding) and by the
//! fidelity extension records in RELAY-FIDELITY.md. They are the reference for the
//! protocol that `Classic` speaks; change them only when the protocol changes.
use std::net::SocketAddr;
use wlk_abi::Errno;
use wlk_vnet::{Answer, Lookup, Shutdown};
use wlk_vnet_web::{Command, Event, codec};

fn addr() -> SocketAddr {
    "[2001:db8::1]:1234".parse().unwrap()
}

fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2), "odd hex literal {hex}");
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

#[track_caller]
fn assert_encodes(command: Command, hex: &str) {
    assert_eq!(codec::encode(&command).unwrap(), bytes(hex), "{command:?}");
}

#[test]
fn requests_match_classic_records_including_ipv6_and_shutdown() {
    let peer = addr();
    let cases = [
        // Interface ConnectTcp from [::]:0.
        (
            Command::Connect {
                request: 7,
                socket: 9,
                peer,
            },
            "00000000130000000900000000000000010000000000000000000000000000000000000000000100000020010db8000000000000000000000001d204010700000000000000",
        ),
        // Interface BindUdp without reuse flags.
        (
            Command::Bind {
                request: 7,
                socket: 9,
                addr: peer,
            },
            "000000001100000009000000000000000100000020010db8000000000000000000000001d2040000010700000000000000",
        ),
        // Interface ListenTcp, only_v6 set.
        (
            Command::Listen {
                request: 7,
                socket: 9,
                addr: peer,
            },
            "000000000f00000009000000000000000100000020010db8000000000000000000000001d204010000010700000000000000",
        ),
        // Interface Resolve of the absolute name.
        (
            Command::Lookup {
                request: 7,
                lookup: Lookup::Name("example.test".into()),
            },
            "00000000140000000d000000000000006578616d706c652e746573742e0000010700000000000000",
        ),
        (
            Command::Send {
                request: 7,
                socket: 9,
                data: b"abc".to_vec(),
            },
            "0200000009000000000000000300000000000000616263010700000000000000",
        ),
        // SendTo with the reserved request ID 0.
        (
            Command::SendTo {
                socket: 9,
                data: vec![],
                addr: peer,
            },
            "03000000090000000000000000000000000000000100000020010db8000000000000000000000001d204010000000000000000",
        ),
        // Socket Close, no request ID.
        (
            Command::Close { socket: 9 },
            "0100000009000000000000001500000000",
        ),
        // Socket SetLinger(Some(0)).
        (
            Command::Reset { socket: 9 },
            "0100000009000000000000001e0000000100000000000000000000000000",
        ),
        // Socket BeginAccept(10).
        (
            Command::Accept {
                socket: 9,
                child: 10,
            },
            "010000000900000000000000180000000a0000000000000000",
        ),
    ];
    for (command, hex) in cases {
        assert_encodes(command, hex);
    }
    for (how, hex) in [
        (
            Shutdown::Read,
            "0100000009000000000000002c00000000000000010700000000000000",
        ),
        (
            Shutdown::Write,
            "0100000009000000000000002c00000001000000010700000000000000",
        ),
        (
            Shutdown::Both,
            "0100000009000000000000002c00000002000000010700000000000000",
        ),
    ] {
        assert_encodes(
            Command::Shutdown {
                request: 7,
                socket: 9,
                how,
            },
            hex,
        );
    }
}

#[test]
fn responses_match_classic_records() {
    let responses = [
        // ResponseToRequest None.
        "00000000070000000000000000000000",
        // ResponseToRequest Socket(9).
        "0000000007000000000000000c0000000900000000000000",
        // ResponseToRequest IpAddressList.
        "0000000007000000000000000500000001000000000000000100000020010db8000000000000000000000001",
        // Recv.
        "0100000009000000000000000300000000000000616263",
        // RecvWithAddr, empty datagram.
        "02000000090000000000000000000000000000000100000020010db8000000000000000000000001d204",
        // Sent.
        "03000000090000000000000007000000000000000200000000000000",
        // SendError ConnectionReset.
        "04000000090000000000000007000000000000000a000000",
        // FinishAccept.
        "0500000009000000000000000a000000000000000100000020010db8000000000000000000000001d204",
        // Closed.
        "060000000900000000000000",
    ];
    for (index, hex) in responses.into_iter().enumerate() {
        let event = codec::decode(&bytes(hex)).unwrap();
        match (index, event) {
            (
                0 | 1,
                Event::Complete {
                    request: 7,
                    result: Ok(()),
                },
            ) => {}
            (
                2,
                Event::Lookup {
                    request: 7,
                    result: Ok(found),
                },
            ) => assert!(
                matches!(found.answer, Answer::Addrs { addrs, .. } if addrs == [addr().ip()])
            ),
            (3, Event::Data { socket: 9, data }) => assert_eq!(data, b"abc"),
            (
                4,
                Event::Datagram {
                    socket: 9,
                    data,
                    addr: peer,
                },
            ) => {
                assert!(data.is_empty());
                assert_eq!(peer, addr());
            }
            (
                5,
                Event::Sent {
                    request: 7,
                    socket: 9,
                    amount: 2,
                },
            ) => {}
            (
                6,
                Event::SendError {
                    request: 7,
                    socket: 9,
                    error: Errno::ECONNRESET,
                },
            ) => {}
            (
                7,
                Event::Accepted {
                    socket: 9,
                    child: 10,
                    peer,
                },
            ) => assert_eq!(peer, addr()),
            (8, Event::Eof { socket: 9 }) => {}
            (index, event) => panic!("wrong response {index}: {event:?}"),
        }
    }
}

#[test]
fn errors_are_explicit_and_malformed_frames_are_rejected() {
    // ResponseToRequest Err(..) with the classic NetworkError tags.
    let cases = [
        (
            "0000000007000000000000000100000009000000",
            Errno::ECONNREFUSED,
        ),
        ("0000000007000000000000000100000014000000", Errno::EAGAIN),
        ("000000000700000000000000010000000e000000", Errno::EMSGSIZE),
        (
            "0000000007000000000000000100000019000000",
            Errno::EHOSTUNREACH,
        ),
        ("0000000007000000000000000100000011000000", Errno::EACCES),
    ];
    for (hex, expected) in cases {
        assert!(
            matches!(codec::decode(&bytes(hex)),
            Ok(Event::Complete { request: 7, result: Err(actual) }) if actual == expected),
            "{hex}"
        );
    }
    let valid = bytes("0100000009000000000000000300000000000000010203");
    assert!(matches!(
        codec::decode(&valid),
        Ok(Event::Data { socket: 9, data }) if data == [1, 2, 3]
    ));
    for length in 0..valid.len() {
        assert!(codec::decode(&valid[..length]).is_err());
    }
    let mut trailing = valid;
    trailing.push(0);
    assert!(codec::decode(&trailing).is_err());
    assert!(codec::decode(&[0; codec::MAX_FRAME + 1]).is_err());
    // Recv claiming u64::MAX bytes.
    assert!(codec::decode(&bytes("010000000900000000000000ffffffffffffffff")).is_err());
    // ResponseToRequest Err with an unknown NetworkError tag.
    assert!(codec::decode(&bytes("0000000007000000000000000100000063000000")).is_err());
    assert!(
        codec::encode(&Command::Lookup {
            request: 1,
            lookup: Lookup::Addr(addr().ip())
        })
        .is_ok()
    );
}

#[test]
fn fidelity_records_distinguish_reset_udp_errors_dns_and_urgent() {
    assert!(matches!(
        codec::decode(&bytes("070000000100000000000000090000000000000068000000")).unwrap(),
        Event::Reset {
            socket: 9,
            error: Errno::ECONNRESET
        }
    ));
    assert!(matches!(
        codec::decode(&bytes("07000000010000000100000009000000000000005a000000")).unwrap(),
        Event::DatagramError {
            socket: 9,
            error: Errno::EMSGSIZE
        }
    ));
    assert!(matches!(
        codec::decode(&bytes(
            "07000000010000000200000007000000000000001e000000000000000a0000000000000072656c61792e74657374"
        ))
        .unwrap(),
        Event::Lookup { request: 7, result: Ok(found) }
            if found.ttl == 30 && found.answer == Answer::Name("relay.test".into())
    ));
    assert!(matches!(
        codec::decode(&bytes(
            "07000000010000000200000007000000000000001e0000000100000002000000000000000102"
        ))
        .unwrap(),
        Event::Lookup { request: 7, result: Ok(found) }
            if found.ttl == 30 && found.answer == Answer::Message(vec![1, 2])
    ));
    assert!(matches!(
        codec::decode(&bytes(
            "0700000001000000030000000900000000000000010000000000000021"
        ))
        .unwrap(),
        Event::Urgent { socket: 9, data } if data == b"!"
    ));
    // Reset records with versions 0 and 2.
    for hex in [
        "070000000000000000000000090000000000000068000000",
        "070000000200000000000000090000000000000068000000",
    ] {
        assert!(codec::decode(&bytes(hex)).is_err());
    }
    // Reset records with errnos 0, -1 and 4096.
    for hex in [
        "070000000100000000000000090000000000000000000000",
        "0700000001000000000000000900000000000000ffffffff",
        "070000000100000000000000090000000000000000100000",
    ] {
        assert!(codec::decode(&bytes(hex)).is_err());
    }
    assert_encodes(
        Command::Lookup {
            request: 7,
            lookup: Lookup::Addr(addr().ip()),
        },
        "04000000010000000100000007000000000000000100000020010db8000000000000000000000001",
    );
    assert_encodes(
        Command::Lookup {
            request: 7,
            lookup: Lookup::Forward(vec![1, 2]),
        },
        "040000000100000002000000070000000000000002000000000000000102",
    );
    assert_encodes(
        Command::SendUrgent {
            request: 7,
            socket: 9,
            data: vec![b'!'],
        },
        "04000000010000000000000007000000000000000900000000000000010000000000000021",
    );
}

#[test]
fn local_address_query_uses_existing_classic_records() {
    // Socket GetAddrLocal with a request ID.
    assert_encodes(
        Command::LocalAddr {
            request: 7,
            socket: 9,
        },
        "01000000090000000000000019000000010700000000000000",
    );
    // ResponseToRequest SocketAddr.
    assert!(matches!(
        codec::decode(&bytes(
            "000000000700000000000000080000000100000020010db8000000000000000000000001d204"
        ))
        .unwrap(),
        Event::LocalAddr { request: 7, addr: a } if a == addr()
    ));
}

#[test]
fn port_unreachable_record_preserves_destination_offender_and_quote() {
    let frame = bytes(
        "07000000010000000400000009000000000000000100000020010db8000000000000000000000001d204010100000020010db8000000000000000000000001d204050000000000000071756f7465",
    );
    assert!(matches!(
        codec::decode(&frame).unwrap(),
        Event::DatagramRefused { socket: 9, destination, offender: Some(from), payload }
            if destination == addr() && from == addr() && payload == b"quote"
    ));
    for length in 0..frame.len() {
        assert!(codec::decode(&frame[..length]).is_err());
    }
    let mut trailing = frame;
    trailing.push(0);
    assert!(codec::decode(&trailing).is_err());
}

#[test]
fn provider_controls_match_classic_records_and_exact_deadlines() {
    use wlk_vnet::provider::{Cidr, Reply as ControlReply, Request as Control, Route, Security};
    let ip = "2001:db8::4".parse().unwrap();
    let via = "2001:db8::1".parse().unwrap();
    let cidr = Cidr { ip, prefix: 64 };
    let route = Route {
        cidr: cidr.clone(),
        via_router: via,
        preferred_until: Some(0),
        expires_at: Some(u64::MAX),
    };
    // Interface records with Some(37); route deadlines are classic `Duration`s.
    let cases = [
        (
            Control::Bridge {
                network: "tenant/example".into(),
                token: "opaque token".into(),
                security: Security::DoubleEncryption,
            },
            "00000000000000000e0000000000000074656e616e742f6578616d706c650c000000000000006f706171756520746f6b656e03000000012500000000000000",
        ),
        (Control::Unbridge, "0000000002000000012500000000000000"),
        (Control::Dhcp, "0000000003000000012500000000000000"),
        (
            Control::AddAddress(cidr),
            "00000000040000000100000020010db800000000000000000000000440012500000000000000",
        ),
        (
            Control::RemoveAddress(ip),
            "00000000050000000100000020010db8000000000000000000000004012500000000000000",
        ),
        (
            Control::ClearAddresses,
            "0000000006000000012500000000000000",
        ),
        (Control::Addresses, "0000000007000000012500000000000000"),
        (Control::Mac, "0000000008000000012500000000000000"),
        (
            Control::Gateway(via),
            "00000000090000000100000020010db8000000000000000000000001012500000000000000",
        ),
        (
            Control::AddRoute(route.clone()),
            "000000000a0000000100000020010db8000000000000000000000004400100000020010db8000000000000000000000001010000000000000000000000000109fa824b04000000ffe54a2a012500000000000000",
        ),
        (
            Control::RemoveRoute(ip),
            "000000000b0000000100000020010db8000000000000000000000004012500000000000000",
        ),
        (Control::ClearRoutes, "000000000c000000012500000000000000"),
        (Control::Routes, "000000000d000000012500000000000000"),
    ];
    for (operation, hex) in cases {
        assert_encodes(
            Command::Provider {
                request: 37,
                operation,
            },
            hex,
        );
    }
    for (hex, expected) in [
        (
            "00000000250000000000000009000000020304050607",
            ControlReply::Mac([2, 3, 4, 5, 6, 7]),
        ),
        (
            "0000000025000000000000000a00000001000000000000000100000020010db800000000000000000000000440",
            ControlReply::Addresses(vec![Cidr { ip, prefix: 64 }]),
        ),
        (
            "0000000025000000000000000b00000001000000000000000100000020010db8000000000000000000000004400100000020010db8000000000000000000000001010000000000000000000000000109fa824b04000000ffe54a2a",
            ControlReply::Routes(vec![route]),
        ),
    ] {
        match codec::decode(&bytes(hex)).unwrap() {
            Event::Provider { request, reply } => {
                assert_eq!(request, 37);
                assert_eq!(reply, expected);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
