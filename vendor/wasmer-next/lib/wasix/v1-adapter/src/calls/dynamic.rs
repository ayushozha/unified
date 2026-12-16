//! The unchanged v1 libc loader imports and their historical conventions.
use crate::{
    abi::Errno,
    errno::V1Result,
    shim::{self, Env, Frame},
};
use wasix_dylink::GuestThread;
use wasix_exec::GuestDynamicLinker;
use wasmer::{RuntimeError, Value};
use wlk_abi::{DlFlags, DlHandle, GuestPtrMut};
use wlk_syscalls::{Control, LocalFuture, Syscalls, UserSlice, UserSliceMut};

pub(crate) struct Policy;
impl wasix_dylink::LoadPolicy for Policy {
    fn paths(
        &self,
        name: &[u8],
        search: Option<&[u8]>,
        runtime: &[String],
        origin: &[u8],
    ) -> Result<Vec<Vec<u8>>, String> {
        let candidates = if name.contains(&b'/') {
            vec![name.to_vec()]
        } else {
            let directory = origin
                .iter()
                .rposition(|b| *b == b'/')
                .map_or(&b"."[..], |index| {
                    &origin[..if index == 0 { 1 } else { index }]
                });
            let mut candidates = Vec::new();
            // v1 locator: environment, RUNPATH, then its system directories.
            for path in search
                .into_iter()
                .flat_map(|path| path.split(|b| *b == b':'))
            {
                let mut path = path.to_vec();
                if !path.is_empty() && !path.ends_with(b"/") {
                    path.push(b'/');
                }
                path.extend_from_slice(name);
                candidates.push(path);
            }
            for path in runtime
                .iter()
                .flat_map(|path| path.as_bytes().split(|b| *b == b':'))
                .chain(b"/lib:/usr/lib:/usr/local/lib".split(|b| *b == b':'))
            {
                let mut path = if let Some(tail) = path
                    .strip_prefix(b"$ORIGIN")
                    .or_else(|| path.strip_prefix(b"${ORIGIN}"))
                {
                    if origin.is_empty() {
                        return Err("library guest origin is unavailable".into());
                    }
                    // Match the old locator's PathBuf::join, including an
                    // absolute stripped suffix replacing the origin directory.
                    if tail.starts_with(b"/") {
                        tail.to_vec()
                    } else {
                        let mut expanded = directory.to_vec();
                        if !tail.is_empty() {
                            if !expanded.ends_with(b"/") {
                                expanded.push(b'/');
                            }
                            expanded.extend_from_slice(tail);
                        }
                        expanded
                    }
                } else {
                    path.to_vec()
                };
                if !path.is_empty() && !path.ends_with(b"/") {
                    path.push(b'/');
                }
                path.extend_from_slice(name);
                candidates.push(path);
            }
            candidates
        };
        let mut paths = Vec::new();
        for path in candidates {
            paths.push(path.clone());
            if let Some(stem) = path.strip_suffix(b".so") {
                paths.push([stem, b".wasm"].concat());
            }
        }
        Ok(paths)
    }
    fn scope(&self, handle: u32, count: usize, _: Vec<usize>) -> Option<Vec<usize>> {
        if handle == 0 {
            return Some((0..count).collect());
        }
        let index = handle.checked_sub(1)? as usize;
        (index < count).then_some(vec![index])
    }
    fn honor_export_visibility(&self) -> bool {
        false
    }
    fn startup_search(&self, environment: Option<&[u8]>) -> Option<Vec<u8>> {
        environment.map(<[u8]>::to_vec)
    }
    fn open_runtime<'a>(&self, _: &'a [String]) -> &'a [String] {
        &[]
    }
    fn reuse_by_name(&self) -> bool {
        true
    }
    fn dependency_first_handles(&self) -> bool {
        true
    }
    fn main_tag(&self, module: &str, name: &str) -> Option<&'static [wasmer::Type]> {
        (module == "env" && matches!(name, "__c_longjmp" | "__cpp_exception"))
            .then_some(&[wasmer::Type::I32])
    }
    fn preloads(&self) -> bool {
        false
    }
    fn host_constructors(&self) -> bool {
        true
    }
    fn resident_handles(&self) -> bool {
        true
    }
    fn cache_library_signatures(&self) -> bool {
        true
    }
    fn mapped_memory(&self) -> bool {
        false
    }
    // `wasi_thread_start(tid, start)` reads the thread's stack from `start[0]` and passes
    // `start[1]`, the `tls_base` of `__wasi_thread_start_t`, to `__wasm_init_tls`.
    fn thread_tls_base(
        &self,
        start: &wlk_syscalls::ThreadStart,
        read: &dyn Fn(u32) -> Option<u32>,
    ) -> Option<u32> {
        read(start.arg.checked_add(4)?)
    }
    fn thread_tls(&self) -> Option<&dyn wasix_dylink::ThreadTls> {
        Some(self)
    }
    fn memory_limit(&self) -> u64 {
        u64::from(crate::memory::SCRATCH_BASE)
    }
    fn main_global(&self, name: &str, stack: u32, end: u32) -> Option<u32> {
        match name {
            "__stack_high" => Some(stack),
            // The common loader's main_stack is 0..stack; protection is separate.
            "__stack_low" => Some(0),
            "__heap_base" => end.checked_add(15).map(|end| end & !15),
            _ => None,
        }
    }
}

// A v1 guest's malloc grows its heap with `memory.grow` and breaks if the host grows memory
// meanwhile, so a new thread's side modules take their TLS blocks from it, as in the v1
// linker: each one's `__wasix_init_tls` allocates its block with the main's `aligned_alloc`
// and initializes it. The calls run on the stack and TLS block in the thread's start block,
// which `wasi_thread_start` sets up again right after.
impl wasix_dylink::ThreadTls for Policy {
    fn init<'a>(
        &'a self,
        thread: &'a dyn GuestThread,
        start_arg: u32,
    ) -> LocalFuture<'a, Result<(), RuntimeError>> {
        Box::pin(async move {
            let libraries = thread.pending_tls();
            if libraries.is_empty() {
                return Ok(());
            }
            let mut start = [0; 8];
            thread.read(start_arg, &mut start).await?;
            let [stack, tls_base] =
                [0, 4].map(|at| i32::from_le_bytes(start[at..at + 4].try_into().unwrap()));
            let main = thread.main();
            thread.with_store(&mut |store| {
                for (name, value) in [("__stack_pointer", stack), ("__tls_base", tls_base)] {
                    let global = main.get_global(name);
                    let global = global.map_err(|error| RuntimeError::new(error.to_string()))?;
                    global.set(store, Value::I32(value))?;
                }
                Ok(())
            })?;
            let mut blocks = Vec::with_capacity(libraries.len());
            for (index, library) in libraries {
                let init = library.get_function("__wasix_init_tls");
                let init = init.map_err(|error| RuntimeError::new(error.to_string()))?;
                match thread.call(init).await?.first() {
                    Some(Value::I32(base)) => blocks.push((index, *base as u32)),
                    _ => return Err(RuntimeError::new("__wasix_init_tls returned no TLS base")),
                }
            }
            thread.set_tls(&blocks)
        })
    }
}

async fn string<S: Syscalls + Control + Send + Sync + 'static>(
    frame: &Frame<'_, S>,
    ptr: i32,
    len: i32,
) -> V1Result<wlk_abi::Cstr> {
    if len as u32 >= crate::memory::SCRATCH_SIZE {
        return Err(wlk_syscalls::Errno::ENOMEM.into());
    }
    let bytes = UserSlice::new(ptr as u32, len as u32)
        .copy_in(frame.mem.guest(), crate::memory::SCRATCH_SIZE as usize - 1)
        .await?;
    std::str::from_utf8(&bytes).map_err(|_| crate::errno::Error::V1(Errno::INVAL))?;
    // The native C-string boundary must never resolve a different prefix target.
    if bytes.contains(&0) {
        return shim::fail(Errno::INVAL);
    }
    Ok(frame.mem.alloc_cstr(&bytes)?)
}

async fn error<S: Syscalls + Control + Send + Sync + 'static>(
    frame: &Frame<'_, S>,
    ptr: i32,
    len: i32,
    message: &[u8],
) -> V1Result<()> {
    if len != 0 {
        let mut bytes =
            message[..message.len().min((len as u32).saturating_sub(1) as usize)].to_vec();
        bytes.push(0);
        frame.write_bytes(ptr as u32, &bytes).await?;
    }
    shim::fail(Errno::UNKNOWN)
}

async fn require_loader<S: Syscalls + Control + Send + Sync + 'static>(
    frame: &Frame<'_, S>,
    err: i32,
    len: i32,
) -> V1Result<()> {
    match frame.dynamic_handle_valid(DlHandle(0)).await {
        Ok(_) => Ok(()),
        Err(wlk_syscalls::SysErr::Errno(wlk_syscalls::Errno::EOPNOTSUPP)) => {
            error(
                frame,
                err,
                len,
                b"The current instance is not a dynamically-linked instance",
            )
            .await
        }
        Err(error) => Err(error.into()),
    }
}

/// The v1 errno of a failed native `dl-open`/`dl-sym`, which wrote its message to `err`: a
/// fault on the handle or address output stays `FAULT`, any other failure is `UNKNOWN`.
fn loader_errno(result: i32) -> Errno {
    if result == -wlk_syscalls::Errno::EFAULT.0 {
        Errno::FAULT
    } else {
        Errno::UNKNOWN
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn dlopen<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    path: i32,
    path_len: i32,
    _flags: i32,
    err: i32,
    err_len: i32,
    search: i32,
    search_len: i32,
    handle: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        require_loader(frame, err, err_len).await?;
        let null_path = path == 0;
        let path = if null_path {
            wlk_abi::Cstr::new(0)
        } else {
            string(frame, path, path_len).await?
        };
        let search = if null_path {
            frame.mem.alloc_cstr(b"")?
        } else {
            string(frame, search, search_len).await?
        };
        if !null_path && path_len == 0 {
            return error(frame, err, err_len, b"cannot open an empty library path").await;
        }
        let linker = GuestDynamicLinker::new_with_unwind(frame.env, frame.unwind());
        let caller = frame.caller().with_dynamic_linker(&linker);
        // Old dlopen accepted every flag but did not interpret any of them.
        let result = frame
            .syscalls
            .dl_open(
                &caller,
                path,
                DlFlags::RTLD_LAZY | DlFlags::RTLD_GLOBAL,
                search,
                0,
                GuestPtrMut::new(handle as u32),
                UserSliceMut::new(err as u32, err_len as u32),
            )
            .await?;
        if result < 0 {
            return shim::fail(loader_errno(result));
        }
        Ok(())
    })
    .await
}

pub(crate) async fn dlsym<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    handle: i32,
    name: i32,
    name_len: i32,
    err: i32,
    err_len: i32,
    output: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        let name = string(frame, name, name_len).await?;
        require_loader(frame, err, err_len).await?;
        let linker = GuestDynamicLinker::new(frame.env);
        let caller = frame.caller().with_dynamic_linker(&linker);
        let result = frame
            .syscalls
            .dl_sym(
                &caller,
                DlHandle(handle as u32),
                name,
                0,
                GuestPtrMut::new(output as u32),
                UserSliceMut::new(err as u32, err_len as u32),
            )
            .await?;
        if result < 0 {
            return shim::fail(loader_errno(result));
        }
        Ok(())
    })
    .await
}

pub(crate) async fn dl_invalid_handle<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    handle: i32,
) -> Result<i32, RuntimeError> {
    shim::errno(&env, async |frame| {
        let valid = match frame.dynamic_handle_valid(DlHandle(handle as u32)).await {
            Ok(valid) => valid,
            Err(wlk_syscalls::SysErr::Errno(wlk_syscalls::Errno::EOPNOTSUPP)) => false,
            Err(error) => return Err(error.into()),
        };
        if !valid {
            return shim::fail(Errno::NOEXEC);
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasix_dylink::LoadPolicy;

    #[test]
    fn legacy_paths_keep_environment_literal_and_expand_only_runpath_origin() {
        let runtime = vec!["${ORIGIN}/runtime".into()];
        let paths = Policy
            .paths(
                b"x.so",
                Some(b"$ORIGIN/env:/first"),
                &runtime,
                b"/plugins/source.so",
            )
            .unwrap();
        assert_eq!(
            &paths[..6],
            &[
                b"$ORIGIN/env/x.so".to_vec(),
                b"$ORIGIN/env/x.wasm".to_vec(),
                b"/first/x.so".to_vec(),
                b"/first/x.wasm".to_vec(),
                b"/runtime/x.so".to_vec(),
                b"/runtime/x.wasm".to_vec(),
            ]
        );
        assert!(Policy.paths(b"x.so", None, &runtime, b"").is_err());
        assert_eq!(
            Policy.paths(b"./x.so", None, &[], b"").unwrap(),
            [b"./x.so".to_vec(), b"./x.wasm".to_vec()]
        );
        assert_eq!(
            Policy.paths(b"x.so", Some(b""), &[], b"").unwrap()[0],
            b"x.so"
        );
    }

    #[test]
    fn origin_suffix_uses_the_old_guest_path_join_rules() {
        let paths = Policy
            .paths(
                b"dep.so",
                None,
                &[
                    "$ORIGIN".into(),
                    "${ORIGIN}/runtime".into(),
                    "$ORIGINsuffix".into(),
                ],
                b"/plugins/source.so",
            )
            .unwrap();
        assert_eq!(
            &paths[..6],
            &[
                b"/plugins/dep.so".to_vec(),
                b"/plugins/dep.wasm".to_vec(),
                b"/runtime/dep.so".to_vec(),
                b"/runtime/dep.wasm".to_vec(),
                b"/plugins/suffix/dep.so".to_vec(),
                b"/plugins/suffix/dep.wasm".to_vec(),
            ]
        );
    }

    #[test]
    fn root_origin_stays_absolute_independently_of_later_cwd() {
        let paths = Policy
            .paths(
                b"dep.so",
                None,
                &["$ORIGIN".into(), "${ORIGIN}/plugins".into()],
                b"/side.so",
            )
            .unwrap();
        assert_eq!(
            &paths[..4],
            &[
                b"/dep.so".to_vec(),
                b"/dep.wasm".to_vec(),
                b"/plugins/dep.so".to_vec(),
                b"/plugins/dep.wasm".to_vec()
            ]
        );
    }

    #[test]
    fn old_default_and_explicit_handles_have_distinct_scopes() {
        assert_eq!(Policy.scope(0, 3, vec![0]), Some(vec![0, 1, 2]));
        assert_eq!(Policy.scope(1, 3, vec![0, 1, 2]), Some(vec![0]));
        assert_eq!(Policy.scope(2, 3, vec![1, 2]), Some(vec![1]));
        assert_eq!(Policy.scope(4, 3, vec![0]), None);
    }
}
