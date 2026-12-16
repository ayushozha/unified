//! Verification for the same byte handlers used by the SDK's offline bridge image.
use crate::{PooledPythonWorld, ThreadWorldPool};
use std::ffi::CStr;
use wasmer_engine::RuntimeError;

const BRIDGE: &str =
    include_str!("../../../../vendor/wasmer-next/lib/sdk/rl-python/images/guest_bridge.py");
const APPS: &str =
    include_str!("../../../../vendor/wasmer-next/lib/sdk/rl-python/images/bridge_apps.py");
const BIND: &str = r#"
call_fast = asgi_post(fast, "/echo")
call_flask = wsgi_post(flask, "/echo")
absent = wsgi_post(flask, "/not-found")
"#;

fn prepare() -> (ThreadWorldPool, PooledPythonWorld) {
    let (mut pool, mut world) = crate::test_world::with_wheels(Some("bridge-wheels"));
    for code in [BRIDGE, APPS, BIND] {
        let (rc, log) = pool.exec_python(&mut world, code);
        assert_eq!(rc, 0, "{log}");
    }
    (pool, world)
}

fn post<'a>(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    name: &CStr,
    input: &[u8],
    output: &'a mut [u8],
) -> Result<(u16, &'a [u8]), RuntimeError> {
    let n = pool.call_bytes(world, name, input, output)?;
    let Some((status, body)) = output[..n].split_first_chunk::<2>() else {
        return Err(RuntimeError::new("missing HTTP status"));
    };
    let status = u16::from_be_bytes(*status);
    if !(100..=599).contains(&status) {
        return Err(RuntimeError::new("invalid HTTP status"));
    }
    Ok((status, body))
}

#[test]
#[ignore = "requires the checked bridge wheel directory and CPython image"]
fn round_trip() {
    let (mut pool, mut world) = prepare();
    let mut output = [0; crate::py_vm::CMD_BUF_CAP];
    let input = [255; crate::py_vm::CMD_BUF_CAP - 2];
    for endpoint in [c"call_fast", c"call_flask"] {
        for data in [&b""[..], b"\0\xff\0", input.as_slice()] {
            assert_eq!(
                post(&mut pool, &mut world, endpoint, data, &mut output).unwrap(),
                (201, data)
            );
        }
        assert!(post(&mut pool, &mut world, endpoint, b"abc", &mut output[..4]).is_err());
        assert_eq!(
            post(&mut pool, &mut world, endpoint, b"ok", &mut output).unwrap(),
            (201, b"ok".as_slice())
        );
    }
    assert_eq!(
        post(&mut pool, &mut world, c"absent", b"", &mut output)
            .unwrap()
            .0,
        404
    );
    for value in ["b''", "b'x'", "b'\\0\\0'", "b'\\x02\\x58'"] {
        let (rc, _) = pool.exec_python(&mut world, &format!("bad = lambda _: {value}"));
        assert_eq!(rc, 0);
        assert!(post(&mut pool, &mut world, c"bad", b"", &mut output).is_err());
    }
}

#[test]
#[ignore = "run via benchmarks/wlk/omni_http.py"]
fn measure_http() {
    use crate::query_process_memory_bytes as memory;
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    let mode = std::env::var("UNIFIED_MODE").unwrap();
    let (transport, app) = mode.split_once('-').unwrap();
    let name = match app {
        "fastapi" => c"call_fast",
        "flask" => c"call_flask",
        _ => panic!("unknown application"),
    };
    let (start_phys, start_rss) = memory();
    let begin = Instant::now();
    let (mut pool, mut world) = prepare();
    let mut times = Vec::new();
    let mut digest = Sha256::new();
    let mut output = [0; 26];
    let setup = begin.elapsed().as_nanos();
    for i in 0..257 {
        let body = std::array::from_fn::<_, 24, _>(|j| (i + 17 * j) as u8);
        let begin = Instant::now();
        let (status, data) = match transport {
            "memory" => post(&mut pool, &mut world, name, &body, &mut output).unwrap(),
            "text" => {
                use std::fmt::Write;
                let mut cmd = format!("print({}(bytes.fromhex('", name.to_str().unwrap());
                for b in body {
                    write!(cmd, "{b:02x}").unwrap();
                }
                cmd.push_str("')).hex(), flush=True)");
                let (rc, reply) = pool.exec_python(&mut world, &cmd);
                assert_eq!(rc, 0, "{reply}");
                let raw = reply.trim();
                assert_eq!(raw.len(), output.len() * 2);
                for (item, pair) in output.iter_mut().zip(raw.as_bytes().as_chunks::<2>().0) {
                    *item = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
                }
                (u16::from_be_bytes([output[0], output[1]]), &output[2..])
            }
            _ => panic!("unknown transport"),
        };
        times.push(begin.elapsed().as_nanos());
        assert_eq!(status, 201);
        assert_eq!(data, body);
        digest.update(status.to_be_bytes());
        digest.update(data);
    }
    let (live_phys, live_rss) = memory();
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT [[{start_phys},{start_rss}],[{live_phys},{live_rss}],{setup},{times:?},\"{sha}\"]"
    );
}

#[test]
#[ignore = "requires the checked bridge wheel directory and CPython image"]
fn restore_http() {
    let (mut pool, mut world) = prepare();
    let snap = pool.snapshot_multi_instance(&world);
    let count = world.side_instances.len();
    assert!(count > 0);
    let mut sibling = pool.fork_multi_instance_world(&snap, 0);
    let (rc, msg) = pool.exec_python(&mut world, "call_fast = None");
    assert_eq!(rc, 0, "{msg}");
    let mut response = [0u8; 32];
    assert!(post(&mut pool, &mut world, c"call_fast", b"", &mut response).is_err());
    assert_eq!(pool.rewind_multi_instance(&mut world, &snap), 0);
    for app in [c"call_fast", c"call_flask"] {
        for current in [&mut world, &mut sibling] {
            assert_eq!(
                post(&mut pool, current, app, b"branch", &mut response).unwrap(),
                (201, b"branch".as_slice())
            );
        }
    }
    let fresh = ThreadWorldPool::new_with_dylink(
        pool.store.engine(),
        &pool.module,
        pool.dylink_cache.clone(),
    );
    let base = snap.kernel_snap.base_fs;
    let source = pool.into_world_executor(world);
    let slot = source.checkpoint_slot();
    let mut dest = fresh.into_blank_world_executor(base);
    assert_eq!(dest.mount_slot(&slot), (0, count));
    let (rc, msg) =
        dest.exec_python("assert call_fast(b'new') == call_flask(b'new') == b'\\x00\\xc9new'");
    assert_eq!(rc, 0, "{msg}");
}
