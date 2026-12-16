//! Engine-free function authority borrowed by one import invocation.
use crate::{Caller, Errno, LocalFuture, SysResult, UserSlice, UserSliceMut};
use wlk_abi::{CallDynamicFlags, ReflectionResultPtr, U32Ptr, U64Ptr, Uptr, WasmValueType};

/// A function's wasm type, in `wasm-value-type`s.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionSignature {
    pub params: Vec<WasmValueType>,
    pub results: Vec<WasmValueType>,
}

#[allow(unused_variables)]
pub trait FunctionOperations {
    /// The type of the function at index `function` of the guest's function table: `EINVAL`
    /// for an empty slot, one out of bounds, or a type no `wasm-value-type` describes.
    fn function_signature<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        function: u32,
    ) -> LocalFuture<'a, SysResult<FunctionSignature>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn context_create<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        entry: u32,
        id: U64Ptr,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn context_switch<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        id: u64,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn context_destroy<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        id: u64,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn call_dynamic<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        function: u32,
        values: UserSlice,
        results: UserSliceMut,
        flags: CallDynamicFlags,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn reflect_signature<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        function: u32,
        argument_types: UserSliceMut,
        result_types: UserSliceMut,
        result: ReflectionResultPtr,
        result_size: u32,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn closure_allocate<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        closure: U32Ptr,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn closure_prepare<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        backing: u32,
        closure: u32,
        argument_types: UserSlice,
        result_types: UserSlice,
        env_: Uptr,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }

    fn closure_free<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        closure: u32,
    ) -> LocalFuture<'a, SysResult<i32>> {
        Box::pin(async { Err(Errno::ENOSYS.into()) })
    }
}
