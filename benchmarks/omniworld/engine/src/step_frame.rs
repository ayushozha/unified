//! Synchronous OmniWorld step records. The guest owns the ring and snapshots it with the world.
use crate::{PooledPythonWorld, StepOut, ThreadWorldPool};
use std::ffi::CStr;
use wasmer_engine::RuntimeError;

const FRAME_LEN: usize = 1 + 18 * size_of::<f64>();

pub(super) fn request(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    operation: &CStr,
    value: u8,
) -> Result<StepOut, RuntimeError> {
    let mut frame = [0; FRAME_LEN];
    let len = pool.call_bytes(world, operation, &[value], &mut frame)?;
    decode(&frame[..len])
}

fn decode(frame: &[u8]) -> Result<StepOut, RuntimeError> {
    if frame.len() != FRAME_LEN || frame[0] & !7 != 0 {
        return Err(RuntimeError::new("invalid step record"));
    }
    let (fields, _) = frame[1..].as_chunks::<8>();
    let mut numbers = [0.0; 18];
    for (out, raw) in numbers.iter_mut().zip(fields) {
        *out = f64::from_le_bytes(*raw);
        if !out.is_finite() {
            return Err(RuntimeError::new("non-finite step result"));
        }
    }
    let [reward, equity, obs @ ..] = numbers;
    Ok(StepOut {
        reward,
        equity,
        obs,
        done: frame[0] & 1 != 0,
        bankrupt: frame[0] & 2 != 0,
        crisis: frame[0] & 4 != 0,
    })
}
