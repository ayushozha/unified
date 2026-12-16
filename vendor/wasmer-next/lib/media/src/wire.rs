use wasmer::{MemoryView, RuntimeError};

use crate::abi::*;

/// Little-endian Wasm wire encoding. Callers validate the slice length first.
pub(crate) trait Wire: Sized {
    const SIZE: usize;
    fn read(bytes: &[u8]) -> Self;
    fn write(&self, bytes: &mut [u8]);
}

macro_rules! wire_scalar {
    ($($kind:ty),+) => {
        $(
            impl Wire for $kind {
                const SIZE: usize = std::mem::size_of::<Self>();

                fn read(bytes: &[u8]) -> Self {
                    Self::from_le_bytes(bytes[..Self::SIZE].try_into().unwrap())
                }

                fn write(&self, bytes: &mut [u8]) {
                    bytes[..Self::SIZE].copy_from_slice(&self.to_le_bytes());
                }
            }
        )+
    };
}

wire_scalar!(u8, u32, u64, i64);

impl<T: Wire, const LENGTH: usize> Wire for [T; LENGTH] {
    const SIZE: usize = T::SIZE * LENGTH;

    fn read(bytes: &[u8]) -> Self {
        std::array::from_fn(|index| T::read(&bytes[index * T::SIZE..]))
    }

    fn write(&self, bytes: &mut [u8]) {
        for (index, value) in self.iter().enumerate() {
            value.write(&mut bytes[index * T::SIZE..]);
        }
    }
}

include!("wire.gen.rs");

pub(crate) struct Guest<'a>(pub(crate) MemoryView<'a>);

impl Guest<'_> {
    pub(crate) fn check(&self, ptr: u32, len: usize) -> Result<(), RuntimeError> {
        if ptr == 0 || u64::from(ptr).saturating_add(len as u64) > self.0.data_size() {
            return Err(RuntimeError::new("media pointer outside guest memory"));
        }
        Ok(())
    }

    pub(crate) fn get_bytes(&self, ptr: u32, len: usize) -> Result<Vec<u8>, RuntimeError> {
        self.check(ptr, len)?;
        let mut bytes = vec![0; len];
        self.0
            .read(u64::from(ptr), &mut bytes)
            .map_err(|error| RuntimeError::user(Box::new(error)))?;
        Ok(bytes)
    }

    pub(crate) fn get<T: Wire>(&self, ptr: u32) -> Result<T, RuntimeError> {
        Ok(T::read(&self.get_bytes(ptr, T::SIZE)?))
    }

    pub(crate) fn put_bytes(&self, ptr: u32, bytes: &[u8]) -> Result<(), RuntimeError> {
        self.check(ptr, bytes.len())?;
        self.0
            .write(u64::from(ptr), bytes)
            .map_err(|error| RuntimeError::user(Box::new(error)))
    }

    pub(crate) fn put<T: Wire>(&self, ptr: u32, value: T) -> Result<(), RuntimeError> {
        let mut bytes = vec![0; T::SIZE];
        value.write(&mut bytes);
        self.put_bytes(ptr, &bytes)
    }
}
