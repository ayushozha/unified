use super::*;
use crate::{Cranelift, Engine, EngineBuilder};
use wasmer::{Instance, Module, TypedFunction};

// A guest reads one queued word and toggles the low bit of each
// active byte. It keeps the last word if the recipient has not made room yet.
const CLIENT: &str = r#"(module
    (import "unified_stream" "send" (func $send (param i64 i64) (result i32)))
    (import "unified_stream" "receive" (func $receive (result i32 i64 i64)))
    (export "inject" (func $send))
    (global $held (mut i32) (i32.const 0))
    (global $length (mut i64) (i64.const 0))
    (global $word (mut i64) (i64.const 0))
    (func (export "pump") (result i32)
      (if (i32.eqz (global.get $held)) (then
        call $receive
        global.set $word
        global.set $length
        (if (i32.eqz) (then (return (i32.const 0))))
        (if (i64.ne (global.get $length) (i64.const 0)) (then
          (global.set $word (i64.xor (global.get $word)
              (i64.shr_u (i64.const 0x0101010101010101)
                (i64.mul (i64.sub (i64.const 8) (global.get $length)) (i64.const 8)))))))
        (global.set $held (i32.const 1))))
      (if (i32.eqz (call $send (global.get $length) (global.get $word)))
        (then (return (i32.const -1))))
      (global.set $held (i32.const 0))
      (i32.const 1)))"#;

struct Client {
    store: Store,
    pump: TypedFunction<(), i32>,
    inject: TypedFunction<(i64, i64), i32>,
}

fn state(error: impl std::fmt::Display) -> Error {
    Error::State(error.to_string())
}

impl Client {
    fn new(capacity: usize) -> Result<(Self, DuplexStream), Error> {
        let engine: Engine = EngineBuilder::new(Cranelift::default()).into();
        let mut store = Store::new(engine);
        let (stream, imports) = DuplexStream::pair(&mut store, capacity)?;
        let module = Module::new(&store, CLIENT).map_err(state)?;
        let instance = Instance::new(&mut store, &module, &imports).map_err(state)?;
        let pump = instance
            .exports
            .get_typed_function(&store, "pump")
            .map_err(state)?;
        let inject = instance
            .exports
            .get_typed_function(&store, "inject")
            .map_err(state)?;
        Ok((
            Self {
                store,
                pump,
                inject,
            },
            stream,
        ))
    }

    fn next(&mut self) -> Result<i32, Error> {
        self.pump.call(&mut self.store).map_err(state)
    }

    fn send(&mut self, n: i64, v: i64) -> Result<(), Error> {
        assert_eq!(self.inject.call(&mut self.store, n, v).map_err(state)?, 1);
        Ok(())
    }
}

#[test]
fn split_reads_preserve_partial_words_and_eof() -> Result<(), Error> {
    let (mut guest, mut stream) = Client::new(2)?;
    assert_eq!(stream.read(&mut [])?, 0);
    assert_eq!(stream.write(&[])?, 0);
    assert_eq!(
        stream.read(&mut [0]).expect_err("idle").kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(guest.next()?, 0);
    assert_eq!(stream.write(b"123456789")?, 8);
    stream.write_all(b"9")?;
    assert_eq!(
        stream.close_write().expect_err("full").kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(guest.next()?, 1);
    stream.close_write()?;
    stream.close_write()?;
    assert_eq!(guest.next()?, 1);
    assert_eq!(guest.next()?, -1);
    assert_eq!(
        stream.write(b"!").expect_err("closed").kind(),
        ErrorKind::BrokenPipe
    );
    let mut buf = [0; 9];
    stream.read_exact(&mut buf[..3])?;
    assert_eq!(guest.next()?, 1);
    stream.read_exact(&mut buf[3..])?;
    assert_eq!(&buf, b"032547698");
    assert_eq!(stream.read(&mut [0])?, 0);
    assert_eq!(stream.read(&mut [0])?, 0);
    assert_eq!(guest.next()?, 0);
    Ok(())
}

#[test]
fn guest_can_finish_before_host_and_full_transmit_retries() -> Result<(), Error> {
    let (mut guest, mut stream) = Client::new(2)?;
    guest.send(0, 0)?;
    assert_eq!(stream.read(&mut [1])?, 0);
    stream.write_all(b"a")?;
    stream.write_all(b"b")?;
    assert_eq!(
        stream.write(b"c").expect_err("full").kind(),
        ErrorKind::WouldBlock
    );
    assert_eq!(guest.next()?, 1);
    assert_eq!(stream.write(b"c")?, 1);
    stream.flush()?;
    assert_eq!(stream.read(&mut [1])?, 0);
    Ok(())
}

#[test]
fn reject_noncanonical_guest_words() -> Result<(), Error> {
    for (n, v) in [(0, 1), (9, 0), (-1, 0), (1, 256), (7, -1)] {
        let (mut guest, mut stream) = Client::new(2)?;
        guest.send(n, v)?;
        assert_eq!(
            stream.read(&mut [0; 8]).expect_err("bad word").kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            stream.read(&mut [0; 8]).expect_err("faulted").kind(),
            ErrorKind::BrokenPipe
        );
        assert_eq!(
            stream.write(b"x").expect_err("faulted").kind(),
            ErrorKind::BrokenPipe
        );
    }
    Ok(())
}

#[test]
fn binary_round_trips_at_every_length() -> Result<(), Error> {
    let (mut guest, mut stream) = Client::new(4)?;
    for n in 1..=WORD {
        let mut bytes = [0xff; WORD];
        bytes[0] = 0;
        stream.write_all(&bytes[..n])?;
        assert_eq!(guest.next()?, 1);
        let mut output = [0; WORD];
        for b in &mut output[..n] {
            stream.read_exact(std::slice::from_mut(b))?;
        }
        for byte in &mut bytes[..n] {
            *byte ^= 1;
        }
        assert_eq!(output[..n], bytes[..n]);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod measure;
