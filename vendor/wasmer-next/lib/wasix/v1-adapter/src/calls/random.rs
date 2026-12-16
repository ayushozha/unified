//! `random_get`: `getrandom` straight into the guest buffer.

use wasmer::RuntimeError;
use wlk_abi::GrndFlags;
use wlk_syscalls::{Control, Syscalls, UserSliceMut};

use crate::shim::{self, Env};

/// Fills the whole buffer: `getrandom` may return less than asked for.
pub(crate) async fn random_get<S: Syscalls + Control + Send + Sync + 'static>(
    env: Env<'_, S>,
    buf: i32,
    len: i32,
) -> Result<i32, RuntimeError> {
    let (buf, len) = (buf as u32, len as u32);
    let mut filled = 0;
    shim::errno(&env, async |frame| {
        while filled < len {
            let rest = UserSliceMut::new(buf.wrapping_add(filled), len - filled);
            filled += frame
                .syscalls
                .getrandom(&frame.caller(), rest, GrndFlags(0))
                .await?;
        }
        Ok(())
    })
    .await
}
