//! Reproducible comparisons for the public SDK. No engine internals.
#![cfg(target_os = "macos")]

use sha2::{Digest, Sha256};
use std::time::Instant;
use wasmer_world::{Error, Limits, Program, Value};

fn memory() -> [u64; 2] {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: Darwin writes into our aligned, exclusive v2 struct. Read only on success.
    let data = unsafe {
        let rc = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast(),
        );
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        usage.assume_init()
    };
    [data.ri_phys_footprint, data.ri_resident_size]
}

const SOURCE: &[u8] = include_bytes!("fixtures/counter.wat");

#[test]
#[ignore = "run with benchmarks/wlk/world.py"]
fn measure_create() -> Result<(), Error> {
    let reuse = std::env::var_os("WORLD_REUSE").is_some();
    let mut times = Vec::with_capacity(257);
    let mut digest = Sha256::new();
    let start = memory();
    let compile = || Program::compile(SOURCE, Limits::default());
    let setup = Instant::now();
    let program = reuse.then(compile).transpose()?;
    let setup_ns = setup.elapsed().as_nanos();
    let timer = Instant::now();
    for n in 0..257 {
        let op = Instant::now();
        let mut w = match &program {
            Some(p) => p.create(),
            None => compile()?.create(),
        };
        let result = w.call("step", &[Value::I32(n)])?;
        times.push(op.elapsed().as_nanos());
        let [Value::I32(value)] = &*result else {
            return Err(Error::Signature);
        };
        assert_eq!(*value, n + 1);
        digest.update(value.to_le_bytes());
    }
    let elapsed_ns = timer.elapsed().as_nanos();
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    let cold = times[0];
    let warm = &times[1..];
    println!(
        r#"WLK_RESULT {{"reuse":{reuse},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
    );
    Ok(())
}
