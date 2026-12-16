//! Explicit data-plane recording for connected TCP streams and UDP sockets.
//! Assign each endpoint a stable ID for the life of the tape. Never recycle
//! an ID when a descriptor is reused. All payloads are stored in plaintext.
use super::{Divergence, Error, Event, Limits, Recorder, decode};
use bincode::{BorrowDecode, Decode, Encode};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use wlk_abi::{Errno, IpProtocol, MsgFlags};
use wlk_vnet::{NetResult, RecvMsg, SendMsg, Shutdown, Socket};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Channel {
    Tcp(u64),
    Udp(u64),
}

impl Channel {
    fn new(id: u64, socket: &dyn Socket) -> Result<Self, Error> {
        match IpProtocol(socket.protocol()) {
            IpProtocol::IPPROTO_TCP => Ok(Self::Tcp(id)),
            IpProtocol::IPPROTO_UDP => Ok(Self::Udp(id)),
            _ => Err(Error::Unsupported),
        }
    }
}

mod codec;
use codec::{Address, decode_control, encode_control};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, BorrowDecode)]
struct Received<'a> {
    data: &'a [u8],
    full_len: usize,
    from: Option<Address>,
    flags: u32,
    control: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, BorrowDecode)]
enum Action<'a> {
    Send {
        data: &'a [u8],
        to: Option<Address>,
        flags: u32,
        net_raw: bool,
        now: Duration,
        control: &'a [u8],
        result: Result<usize, i32>,
    },
    Recv {
        capacity: usize,
        flags: u32,
        result: Result<Received<'a>, i32>,
    },
    Shutdown {
        mode: u8,
        result: Result<(), i32>,
    },
}

fn mode(how: Shutdown) -> u8 {
    match how {
        Shutdown::Read => 0,
        Shutdown::Write => 1,
        Shutdown::Both => 2,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, BorrowDecode)]
pub struct Frame<'a> {
    channel: Channel,
    action: Action<'a>,
}

impl Frame<'_> {
    pub(super) fn validate(&self) -> Result<(), Error> {
        match self.action {
            Action::Send {
                result: Err(code), ..
            }
            | Action::Recv {
                result: Err(code), ..
            }
            | Action::Shutdown {
                result: Err(code), ..
            } if Errno::from_ret(Errno(code).to_ret()).is_none() => {
                return Err(Error::Corrupt);
            }
            Action::Send {
                data,
                control,
                result,
                ..
            } => {
                if result.is_ok_and(|n| {
                    n > data.len() || matches!(self.channel, Channel::Udp(_)) && n != data.len()
                }) {
                    return Err(Error::Corrupt);
                }
                decode_control(control)?;
            }
            Action::Recv {
                capacity,
                result: Ok(r),
                flags,
            } => {
                if r.data.len() > capacity || r.full_len < r.data.len() {
                    return Err(Error::Corrupt);
                }
                if matches!(self.channel, Channel::Tcp(_)) {
                    let copied = if MsgFlags(flags).contains(MsgFlags::MSG_TRUNC) {
                        0
                    } else {
                        r.full_len
                    };
                    if r.full_len > capacity || copied != r.data.len() {
                        return Err(Error::Corrupt);
                    }
                }
                if matches!(self.channel, Channel::Udp(_))
                    && (r.data.len() != capacity.min(r.full_len)
                        || (r.full_len > r.data.len()
                            && !MsgFlags(r.flags).contains(MsgFlags::MSG_TRUNC)))
                {
                    return Err(Error::Corrupt);
                }
                decode_control(r.control)?;
            }
            Action::Shutdown { mode, .. } if mode > 2 => return Err(Error::Corrupt),
            _ => {}
        }
        Ok(())
    }
}

impl Recorder {
    // Keep the original network result even on recorder failure. As with
    // syscalls, export fails permanently if an operation cannot be captured.
    fn frame(&mut self, id: u64, socket: &dyn Socket, action: Result<Action<'_>, Error>) {
        let _ = self.append(action.and_then(|action| {
            let frame = Frame {
                channel: Channel::new(id, socket)?,
                action,
            };
            frame.validate()?;
            Ok(Event::Socket(frame))
        }));
    }

    pub fn send(&mut self, id: u64, socket: &dyn Socket, msg: SendMsg<'_>) -> NetResult<usize> {
        let result = socket.send(msg);
        let control = encode_control(msg.control);
        self.frame(
            id,
            socket,
            control
                .as_deref()
                .map_err(|e| *e)
                .map(|control| Action::Send {
                    data: msg.data,
                    to: msg.to.map(Address::from),
                    flags: msg.flags.0,
                    net_raw: msg.net_raw,
                    now: msg.now,
                    control,
                    result: result.map_err(|e| e.0),
                }),
        );
        result
    }

    pub fn recv(
        &mut self,
        id: u64,
        socket: &dyn Socket,
        buf: &mut [u8],
        flags: MsgFlags,
    ) -> NetResult<RecvMsg> {
        let result = socket.recv(buf, flags);
        // TCP MSG_TRUNC counts discarded bytes without copying them. Never
        // record old caller memory as though it had come from the socket.
        let discard =
            socket.protocol() == IpProtocol::IPPROTO_TCP.0 && flags.contains(MsgFlags::MSG_TRUNC);
        let control = result
            .as_ref()
            .map_or_else(|_| Ok(Vec::new()), |r| encode_control(&r.control));
        let captured = control.as_deref().map_err(|e| *e).and_then(|control| {
            let value = match &result {
                Err(e) => Err(e.0),
                Ok(r) => Ok(Received {
                    data: if discard {
                        &[]
                    } else {
                        buf.get(..r.len).ok_or(Error::Corrupt)?
                    },
                    full_len: r.full_len,
                    from: r.from.map(Address::from),
                    flags: r.flags.0,
                    control,
                }),
            };
            Ok(Action::Recv {
                capacity: buf.len(),
                flags: flags.0,
                result: value,
            })
        });
        self.frame(id, socket, captured);
        result
    }

    pub fn shutdown(&mut self, id: u64, socket: &dyn Socket, how: Shutdown) -> NetResult<()> {
        let result = socket.shutdown(how);
        self.frame(
            id,
            socket,
            Ok(Action::Shutdown {
                mode: mode(how),
                result: result.map_err(|e| e.0),
            }),
        );
        result
    }
}

/// Socket-only cursor. The outer result reports divergence and the inner
/// result carries the original socket return, including errors such as EAGAIN.
#[derive(Clone)]
pub struct SocketReplay<'a> {
    frames: Arc<[Frame<'a>]>,
    cursor: usize,
}

impl<'a> SocketReplay<'a> {
    pub fn new(tape: &'a [u8], limits: Limits) -> Result<Self, Error> {
        let frames = decode(tape, limits)?
            .into_iter()
            .filter_map(|event| match event {
                Event::Socket(frame) => Some(frame),
                _ => None,
            })
            .collect();
        Ok(Self { frames, cursor: 0 })
    }

    fn peek(&self, id: Channel) -> Result<Action<'a>, Divergence> {
        let frame = self.frames.get(self.cursor).ok_or(Divergence::Exhausted)?;
        if frame.channel != id {
            return Err(Divergence::WrongRequest);
        }
        Ok(frame.action)
    }

    pub fn send(&mut self, id: Channel, msg: SendMsg<'_>) -> Result<NetResult<usize>, Divergence> {
        let Action::Send {
            data,
            to,
            flags,
            net_raw,
            now,
            control,
            result,
        } = self.peek(id)?
        else {
            return Err(Divergence::OutOfOrder);
        };
        if (data, to, flags, net_raw, now)
            != (
                msg.data,
                msg.to.map(Address::from),
                msg.flags.0,
                msg.net_raw,
                msg.now,
            )
            || encode_control(msg.control).as_deref() != Ok(control)
        {
            return Err(Divergence::WrongRequest);
        }
        self.cursor += 1;
        Ok(result.map_err(Errno))
    }

    pub fn recv(
        &mut self,
        id: Channel,
        buf: &mut [u8],
        request: MsgFlags,
    ) -> Result<NetResult<RecvMsg>, Divergence> {
        let Action::Recv {
            capacity,
            flags,
            result,
        } = self.peek(id)?
        else {
            return Err(Divergence::OutOfOrder);
        };
        if capacity != buf.len() || flags != request.0 {
            return Err(Divergence::WrongRequest);
        }
        let reply = match result {
            Err(errno) => Err(Errno(errno)),
            Ok(r) => {
                let control = decode_control(r.control).map_err(|_| Divergence::WrongCompletion)?;
                // The full tape was validated, and the exact capacity matched above.
                buf[..r.data.len()].copy_from_slice(r.data);
                Ok(RecvMsg {
                    len: if matches!(id, Channel::Tcp(_)) {
                        r.full_len
                    } else {
                        r.data.len()
                    },
                    full_len: r.full_len,
                    from: r.from.map(SocketAddr::from),
                    flags: MsgFlags(r.flags),
                    control,
                })
            }
        };
        self.cursor += 1;
        Ok(reply)
    }

    pub fn shutdown(&mut self, id: Channel, how: Shutdown) -> Result<NetResult<()>, Divergence> {
        let Action::Shutdown {
            mode: expected,
            result,
        } = self.peek(id)?
        else {
            return Err(Divergence::OutOfOrder);
        };
        if expected != mode(how) {
            return Err(Divergence::WrongRequest);
        }
        self.cursor += 1;
        Ok(result.map_err(Errno))
    }

    pub fn is_finished(&self) -> bool {
        self.cursor == self.frames.len()
    }
}

#[cfg(test)]
mod tests;
