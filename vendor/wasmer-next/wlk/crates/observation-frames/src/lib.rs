#![doc = include_str!("../README.md")]
//!
//! A view cannot outlive the memory it was read from, or watch that memory change:
//!
//! ```compile_fail,E0505
//! # use wlk_observation_frames::Frame;
//! # let memory = vec![0_u8; 4096];
//! let frame = Frame::read(&memory, 0).unwrap();
//! drop(memory);
//! frame.payload();
//! ```
//!
//! ```compile_fail,E0502
//! # use wlk_observation_frames::Frame;
//! # let mut memory = vec![0_u8; 4096];
//! let frame = Frame::read(&memory, 0).unwrap();
//! memory.fill(1);
//! frame.payload();
//! ```
#![forbid(unsafe_code)]

mod header;
pub use header::{
    AudioLayout, Colour, Content, DType, HEADER_BYTES, Header, ImageLayout, MAGIC, MAX_DIMS,
    VERSION,
};

const PNG_SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

/// Why a frame was refused. Every field of a header is guest controlled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("frame header at {address} does not fit in {memory_len} bytes of memory")]
    HeaderOutOfBounds { address: u32, memory_len: usize },
    #[error("no frame header at this address")]
    BadMagic,
    #[error("unsupported frame version {version} with a {header_len}-byte header")]
    UnsupportedVersion { version: u16, header_len: u16 },
    #[error("invalid frame field: {0}")]
    InvalidField(&'static str),
    #[error("unsupported element type: code {code}, {bits} bits, {lanes} lanes")]
    UnsupportedType { code: u8, bits: u8, lanes: u16 },
    #[error("frame needs 1 to {MAX_DIMS} dimensions, not {0}")]
    Dimensions(u64),
    #[error("dimension {0} is zero")]
    EmptyDimension(usize),
    #[error("stride {0} overlaps the dimension inside it")]
    OverlappingStride(usize),
    #[error("shape and strides overflow")]
    SizeOverflow,
    #[error("payload of {payload_len} bytes does not match a shape spanning {min} to {max} bytes")]
    LengthMismatch {
        payload_len: u64,
        min: u64,
        max: u64,
    },
    #[error("payload {offset}+{len} does not fit in {memory_len} bytes of memory")]
    PayloadOutOfBounds {
        offset: u64,
        len: u64,
        memory_len: usize,
    },
    #[error("payload offset {offset} is not a multiple of the {size}-byte element")]
    Misaligned { offset: u64, size: u64 },
    #[error("payload is not a PNG file")]
    NotPng,
    #[error("frame has no checksum")]
    NoChecksum,
    #[error("payload checksum mismatch")]
    ChecksumMismatch,
    #[error("frame {0} differs from the first in content, type or shape, or is a PNG")]
    BatchMismatch(usize),
    #[error("output holds {actual} bytes, expected {expected}")]
    OutputLength { expected: usize, actual: usize },
}

/// A checked view of one frame. It borrows the guest memory it was read from.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    header: Header,
    payload: &'a [u8],
}

impl<'a> Frame<'a> {
    /// Validate the header at `address` and borrow its payload without copying it.
    ///
    /// Pass an `i32` observation as `observation as u32`. Guest addresses above
    /// 2 GiB arrive as negative numbers.
    pub fn read(memory: &'a [u8], address: u32) -> Result<Self, FrameError> {
        let bytes = usize::try_from(address)
            .ok()
            .and_then(|start| memory.get(start..)?.first_chunk())
            .ok_or(FrameError::HeaderOutOfBounds {
                address,
                memory_len: memory.len(),
            })?;
        let header = Header::decode(bytes)?;
        let (offset, len) = (header.payload_offset(), header.payload_len());
        let payload = offset
            .checked_add(len)
            .and_then(|end| memory.get(usize::try_from(offset).ok()?..usize::try_from(end).ok()?))
            .ok_or(FrameError::PayloadOutOfBounds {
                offset,
                len,
                memory_len: memory.len(),
            })?;
        if header.content == Content::Png && !payload.starts_with(&PNG_SIGNATURE) {
            return Err(FrameError::NotPng);
        }
        Ok(Self { header, payload })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The payload in guest memory, including any row padding.
    pub fn payload(&self) -> &'a [u8] {
        self.payload
    }

    /// Hash the payload and compare it with the guest's CRC-32.
    pub fn verify(&self) -> Result<(), FrameError> {
        match self.header.checksum {
            None => Err(FrameError::NoChecksum),
            Some(sum) if sum == crc32fast::hash(self.payload) => Ok(()),
            Some(_) => Err(FrameError::ChecksumMismatch),
        }
    }

    /// Bytes in the frame without padding. Never more than the payload.
    pub fn packed_len(&self) -> usize {
        let elements: u64 = self.header.shape().iter().product();
        (elements * self.header.dtype.size()) as usize
    }

    /// Copy the frame without padding into `out`, which must hold exactly
    /// [`Frame::packed_len`] bytes.
    pub fn copy_to(&self, out: &mut [u8]) -> Result<(), FrameError> {
        check_output(self.packed_len(), out)?;
        copy_packed(
            self.payload,
            out,
            self.header.shape(),
            self.header.strides(),
            self.header.dtype.size() as usize,
        );
        Ok(())
    }
}

fn check_output(expected: usize, out: &[u8]) -> Result<(), FrameError> {
    if out.len() == expected {
        Ok(())
    } else {
        Err(FrameError::OutputLength {
            expected,
            actual: out.len(),
        })
    }
}

/// Header validation bounds every index: the payload covers the last element.
fn copy_packed(payload: &[u8], out: &mut [u8], shape: &[u64], strides: &[u64], size: usize) {
    if header::is_packed(shape, strides) {
        out.copy_from_slice(&payload[..out.len()]);
        return;
    }
    let row = out.len() / shape[0] as usize;
    let step = strides[0] as usize * size;
    for (i, out) in out.chunks_exact_mut(row).enumerate() {
        copy_packed(&payload[i * step..], out, &shape[1..], &strides[1..], size);
    }
}

/// Bytes [`copy_batch`] writes. Refuses PNG files and frames that differ in
/// content, element type or shape. Padding may differ.
pub fn batch_len(frames: &[Frame<'_>]) -> Result<usize, FrameError> {
    let Some(first) = frames.first() else {
        return Ok(0);
    };
    let key = |f: &Frame<'_>| (f.header.content, f.header.dtype);
    if let Some(i) = frames.iter().position(|f| {
        f.header.content == Content::Png
            || key(f) != key(first)
            || f.header.shape() != first.header.shape()
    }) {
        return Err(FrameError::BatchMismatch(i));
    }
    first
        .packed_len()
        .checked_mul(frames.len())
        .ok_or(FrameError::SizeOverflow)
}

/// Pack frames from many worlds into one contiguous `[frames, ...shape]` buffer.
/// Each payload is copied once. Nothing is written if a frame is refused.
pub fn copy_batch(frames: &[Frame<'_>], out: &mut [u8]) -> Result<(), FrameError> {
    let total = batch_len(frames)?;
    check_output(total, out)?;
    if total > 0 {
        for (frame, out) in frames
            .iter()
            .zip(out.chunks_exact_mut(total / frames.len()))
        {
            frame.copy_to(out)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
