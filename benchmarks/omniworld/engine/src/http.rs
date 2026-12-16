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
