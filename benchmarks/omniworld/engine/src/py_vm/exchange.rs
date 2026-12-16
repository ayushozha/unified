//! Bounded Python calls without compiling source or interpreting stdout.
use super::{ActiveCtxGuard, CMD_BUF_CAP, PooledPythonWorld, RuntimeError, ThreadWorldPool};
use std::ffi::CStr;

impl ThreadWorldPool {
    /// Call a named function in the current Python world. No guest object or memory
    /// view is cached across calls. A Wasm trap requires discarding the world.
    pub fn call_bytes(
        &mut self,
        world: &mut PooledPythonWorld,
        name: &CStr,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<usize, RuntimeError> {
        let result = self.exchange(world, name, input, output);
        // A handler can import extensions or log to either stream, including
        // on error. Keep snapshots complete and discard any incidental text.
        let handles = world
            .ctx_data
            .dylink_handles
            .lock()
            .map_err(|_| RuntimeError::new("Python module state unavailable"))?;
        if let Some(loaded) = handles.as_ref()
            && loaded.side_instances.len() != world.side_instances.len()
        {
            world.side_instances.clone_from(&loaded.side_instances);
        }
        drop(handles);
        let mut kernel = world
            .ctx_data
            .kernel
            .lock()
            .map_err(|_| RuntimeError::new("Python I/O state unavailable"))?;
        kernel.vfs.stdout_buf.clear();
        kernel.vfs.stderr_buf.clear();
        result
    }

    fn exchange(
        &mut self,
        world: &mut PooledPythonWorld,
        name: &CStr,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<usize, RuntimeError> {
        let address = world.cmd_buf_ptr as u32;
        if address == 0
            || address.checked_add(CMD_BUF_CAP as u32).is_none()
            || input.len() > CMD_BUF_CAP
            || name.to_bytes_with_nul().len() > CMD_BUF_CAP
        {
            return Err(RuntimeError::new("invalid command buffer or input length"));
        }
        let exports = &world.instance.exports;
        let store = &mut self.store;
        let export_error = |e: wasmer_engine::ExportError| RuntimeError::new(e.to_string());
        let module = exports
            .get_typed_function::<i32, i32>(store, "PyImport_AddModule")
            .map_err(export_error)?;
        let get = exports
            .get_typed_function::<(i32, i32), i32>(store, "PyObject_GetAttrString")
            .map_err(export_error)?;
        let bytes = exports
            .get_typed_function::<(i32, i32), i32>(store, "PyBytes_FromStringAndSize")
            .map_err(export_error)?;
        let call = exports
            .get_typed_function::<(i32, i32), i32>(store, "PyObject_CallOneArg")
            .map_err(export_error)?;
        let unpack = exports
            .get_typed_function::<(i32, i32, i32), i32>(store, "PyBytes_AsStringAndSize")
            .map_err(export_error)?;
        let release = exports
            .get_typed_function::<i32, ()>(store, "Py_DecRef")
            .map_err(export_error)?;
        let clear = exports
            .get_typed_function::<(), ()>(store, "PyErr_Clear")
            .map_err(export_error)?;

        let _guard = ActiveCtxGuard::set(world.ctx_data.clone());
        let base = u64::from(address);
        let ptr = address as i32;
        let access = |_| RuntimeError::new("Python frame outside guest memory");
        // Check the entire region before acquiring any owned references. Memory
        // can grow during calls, so reacquire its view after each transition.
        world
            .wasm_mem
            .view(&*store)
            .read_u8(base + CMD_BUF_CAP as u64 - 1)
            .map_err(access)?;
        world
            .wasm_mem
            .view(&*store)
            .write(base, c"__main__".to_bytes_with_nul())
            .map_err(access)?;
        let main = module.call(store, ptr)?; // Borrowed.
        if main == 0 {
            clear.call(store)?;
            return Err(RuntimeError::new("missing Python main module"));
        }
        world
            .wasm_mem
            .view(&*store)
            .write(base, name.to_bytes_with_nul())
            .map_err(access)?;
        let function = get.call(store, main, ptr)?;
        if function == 0 {
            clear.call(store)?;
            return Err(RuntimeError::new("missing Python handler"));
        }
        if let Err(error) = world.wasm_mem.view(&*store).write(base, input) {
            release.call(store, function)?;
            return Err(access(error));
        }
        let arg = bytes.call(store, ptr, input.len() as i32)?;
        if arg == 0 {
            release.call(store, function)?;
            clear.call(store)?;
            return Err(RuntimeError::new("cannot allocate Python argument"));
        }
        let reply = call.call(store, function, arg)?;
        release.call(store, arg)?;
        release.call(store, function)?;
        if reply == 0 {
            clear.call(store)?;
            return Err(RuntimeError::new("Python handler failed"));
        }

        // CPython writes two wasm32 fields to the scratch area. The bytes
        // remain owned by the reply until the checked read has finished.
        let result = if unpack.call(store, reply, ptr, (address + 4) as i32)? != 0 {
            clear.call(store)?;
            Err(RuntimeError::new("Python handler must return bytes"))
        } else {
            let memory = world.wasm_mem.view(&*store);
            let mut offset = [0; 4];
            let mut size = [0; 4];
            memory
                .read(base, &mut offset)
                .and_then(|()| memory.read(base + 4, &mut size))
                .map_err(access)
                .and_then(|()| {
                    let len = u32::from_le_bytes(size) as usize;
                    let dest = output.get_mut(..len).ok_or_else(|| {
                        RuntimeError::new("Python result exceeds output capacity")
                    })?;
                    memory
                        .read(u64::from(u32::from_le_bytes(offset)), dest)
                        .map_err(access)?;
                    Ok(len)
                })
        };
        release.call(store, reply)?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_world::python_world;

    #[test]
    #[ignore = "requires the pinned OmniWorld CPython image"]
    fn binary_round_trip() {
        let (mut pool, mut world) = python_world();
        let source = r#"
def echo(value):
    return value
def wrong(value):
    return "text"
def fail(value):
    print("noise",flush=True)
    raise ValueError("test failure")
count = 0
def next_value(value):
    global count
    count += 1
    return bytes([count]) + value
"#;
        assert_eq!(pool.exec_python(&mut world, source).0, 0);
        let mut buf = [0; CMD_BUF_CAP];
        for input in [&b""[..], &b"\0a\xff\x00"[..], &[0xab; CMD_BUF_CAP][..]] {
            let n = pool
                .call_bytes(&mut world, c"echo", input, &mut buf)
                .unwrap();
            assert_eq!(&buf[..n], input);
        }
        assert!(
            pool.call_bytes(&mut world, c"echo", &[1; CMD_BUF_CAP + 1], &mut buf)
                .is_err()
        );
        for name in [c"missing", c"wrong", c"fail", c"count"] {
            assert!(pool.call_bytes(&mut world, name, b"", &mut buf).is_err());
        }
        let mut small = [99; 1];
        assert!(
            pool.call_bytes(&mut world, c"echo", b"ab", &mut small)
                .is_err()
        );
        assert_eq!(small, [99]);
        assert!(
            world
                .ctx_data
                .kernel
                .lock()
                .unwrap()
                .vfs
                .stdout_buf
                .is_empty()
        );

        let snap = pool.snapshot(&world);
        let mut fork = pool.try_fork_world(&snap, 0).unwrap();
        let mut invoke = |pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, n| {
            assert_eq!(
                pool.call_bytes(world, c"next_value", b"x", &mut buf)
                    .unwrap(),
                2
            );
            assert_eq!(&buf[..2], &[n, b'x']);
        };
        invoke(&mut pool, &mut world, 1);
        invoke(&mut pool, &mut world, 2);
        invoke(&mut pool, &mut fork, 1);
        pool.rewind(&mut world, &snap);
        invoke(&mut pool, &mut world, 1);
    }
}
