//! A nonblocking host stream and the two functions its guest can use.
use crate::{Error, Message, RingPort, SharedRing};
use std::io::{self, ErrorKind, Read, Write};
use wasmer::{Imports, Store, imports};

const WORD: usize = size_of::<u64>();

/// Two independent directions over fixed shared rings. Each operation
/// transfers at most eight bytes. Save partial progress when retrying.
pub struct DuplexStream {
    store: Store,
    tx: RingPort,
    rx: RingPort,
    pending: [u8; WORD],
    used: usize,
    sent_end: bool,
    received_end: bool,
    failed: bool,
}

impl DuplexStream {
    /// Return the host stream and guest imports in the unified_stream namespace.
    /// The guest owns its Store and can execute on a separate thread.
    /// Capacity is in messages per direction. No guest memory is exposed.
    pub fn pair(guest: &mut Store, capacity: usize) -> Result<(Self, Imports), Error> {
        let mut store = Store::new(guest.engine().clone());
        let outbound = SharedRing::new(&mut store, capacity)?;
        let inbound = SharedRing::new(&mut store, capacity)?;
        let tx = outbound.attach(&mut store)?;
        let rx = inbound.attach(&mut store)?;
        let send = inbound.attach(guest)?;
        let receive = outbound.attach(guest)?;
        let imports = imports! {
            "unified_stream" => {
                "send" => send.sender().clone(),
                "receive" => receive.receiver().clone(),
            }
        };
        Ok((
            Self {
                store,
                tx,
                rx,
                pending: [0; WORD],
                used: 0,
                sent_end: false,
                received_end: false,
                failed: false,
            },
            imports,
        ))
    }

    fn check(&self) -> io::Result<()> {
        if self.failed {
            return Err(ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }

    fn fault(&mut self, error: Error) -> io::Error {
        self.failed = true;
        io::Error::other(error.to_string())
    }

    fn send(&mut self, msg: Message) -> io::Result<()> {
        if !self
            .tx
            .try_push(&mut self.store, msg)
            .map_err(|err| self.fault(err))?
        {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok(())
    }

    /// Enqueue a single end marker. A full queue needs a later retry.
    /// Closing one direction does not invalidate the other.
    pub fn close_write(&mut self) -> io::Result<()> {
        self.check()?;
        if !self.sent_end {
            self.send(Message { id: 0, data: 0 })?;
            self.sent_end = true;
        }
        Ok(())
    }
}

impl Write for DuplexStream {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.is_empty() {
            return Ok(0);
        }
        self.check()?;
        if self.sent_end {
            return Err(ErrorKind::BrokenPipe.into());
        }
        let n = input.len().min(WORD);
        let mut payload = [0; WORD];
        payload[..n].copy_from_slice(&input[..n]);
        self.send(Message {
            id: n as u64,
            data: u64::from_le_bytes(payload),
        })?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        // Each successful write has already published a complete word.
        self.check()
    }
}

impl Read for DuplexStream {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() || self.received_end {
            return Ok(0);
        }
        self.check()?;
        if self.used == 0 {
            let message = self
                .rx
                .try_pop(&mut self.store)
                .map_err(|err| self.fault(err))?
                .ok_or(ErrorKind::WouldBlock)?;
            self.pending = message.data.to_le_bytes();
            if message.id > WORD as u64
                || self.pending[message.id as usize..].iter().any(|&b| b != 0)
            {
                self.failed = true;
                return Err(ErrorKind::InvalidData.into());
            }
            self.used = message.id as usize;
            if self.used == 0 {
                self.received_end = true;
                return Ok(0);
            }
        }
        let n = self.used.min(output.len());
        output[..n].copy_from_slice(&self.pending[..n]);
        self.pending.copy_within(n..self.used, 0);
        self.used -= n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests;
