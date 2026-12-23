//! The wire format. See the crate README for the field table.

use crate::FrameError;

pub const MAGIC: [u8; 4] = *b"WOBF";
pub const VERSION: u16 = 1;
pub const HEADER_BYTES: usize = 160;
pub const MAX_DIMS: usize = 6;

const FLAG_CHECKSUM: u32 = 1;
const SHAPE_AT: usize = 64;
const STRIDES_AT: usize = SHAPE_AT + MAX_DIMS * 8;

/// Axis order of a raw image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ImageLayout {
    Hwc = 1,
    Chw = 2,
}

/// Axis order of audio samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioLayout {
    /// `[samples, channels]`
    Interleaved = 3,
    /// `[channels, samples]`
    Planar = 4,
}

/// Meaning of an image's channels. Frame stacks are `Unspecified`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Colour {
    Unspecified = 0,
    Grey = 1,
    Rgb = 2,
    Rgba = 3,
    Bgra = 4,
}

impl Colour {
    fn channels(self) -> Option<u64> {
        match self {
            Self::Unspecified => None,
            Self::Grey => Some(1),
            Self::Rgb => Some(3),
            Self::Rgba | Self::Bgra => Some(4),
        }
    }
}

/// What the payload is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// Raw pixels with three dimensions.
    Image { layout: ImageLayout, colour: Colour },
    /// The bytes of a PNG file.
    Png,
    /// Samples with two dimensions.
    Audio {
        layout: AudioLayout,
        sample_rate: u32,
    },
    /// Any other array: chart series, feature maps, sensor grids.
    Tensor,
}

/// An element type, with DLPack's type codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DType {
    code: u8,
    bits: u8,
}

impl DType {
    pub const I8: Self = Self::of(0, 8);
    pub const I16: Self = Self::of(0, 16);
    pub const I32: Self = Self::of(0, 32);
    pub const I64: Self = Self::of(0, 64);
    pub const U8: Self = Self::of(1, 8);
    pub const U16: Self = Self::of(1, 16);
    pub const U32: Self = Self::of(1, 32);
    pub const U64: Self = Self::of(1, 64);
    pub const F16: Self = Self::of(2, 16);
    pub const F32: Self = Self::of(2, 32);
    pub const F64: Self = Self::of(2, 64);
    pub const BOOL: Self = Self::of(6, 8);

    const fn of(code: u8, bits: u8) -> Self {
        Self { code, bits }
    }

    fn decode(code: u8, bits: u8, lanes: u16) -> Result<Self, FrameError> {
        match (code, bits, lanes) {
            (0 | 1, 8 | 16 | 32 | 64, 1) | (2, 16 | 32 | 64, 1) | (6, 8, 1) => {
                Ok(Self::of(code, bits))
            }
            _ => Err(FrameError::UnsupportedType { code, bits, lanes }),
        }
    }

    /// Bytes per element.
    pub fn size(self) -> u64 {
        u64::from(self.bits / 8)
    }

    /// The type string of NumPy's array interface, such as `<f4`.
    pub fn numpy(self) -> String {
        let kind = match self.code {
            0 => 'i',
            1 => 'u',
            2 => 'f',
            _ => 'b',
        };
        let order = if self.bits == 8 { '|' } else { '<' };
        format!("{order}{kind}{}", self.size())
    }
}

/// A frame description. Values from [`Header::new`] or a decoded frame are consistent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub(crate) content: Content,
    pub(crate) dtype: DType,
    dims: usize,
    shape: [u64; MAX_DIMS],
    strides: [u64; MAX_DIMS],
    payload_offset: u64,
    payload_len: u64,
    /// Position in the guest's stream. Two equal numbers mean no new frame.
    pub sequence: u64,
    /// Nanoseconds on the guest's clock.
    pub timestamp_ns: u64,
    /// CRC-32 of the payload, if the guest computed one.
    pub checksum: Option<u32>,
}

impl Header {
    /// Describe a packed array at `payload_offset` in guest memory.
    pub fn new(
        content: Content,
        dtype: DType,
        shape: &[u64],
        payload_offset: u64,
    ) -> Result<Self, FrameError> {
        let mut strides = [1_u64; MAX_DIMS];
        if shape.len() > MAX_DIMS {
            return Err(FrameError::Dimensions(shape.len() as u64));
        }
        for i in (1..shape.len()).rev() {
            strides[i - 1] = mul(strides[i], shape[i])?;
        }
        Self::with_strides(
            content,
            dtype,
            shape,
            &strides[..shape.len()],
            payload_offset,
        )
    }

    /// Describe an array with row padding. `strides` counts elements.
    pub fn with_strides(
        content: Content,
        dtype: DType,
        shape: &[u64],
        strides: &[u64],
        payload_offset: u64,
    ) -> Result<Self, FrameError> {
        if shape.len() > MAX_DIMS || shape.len() != strides.len() {
            return Err(FrameError::Dimensions(shape.len() as u64));
        }
        let mut header = Self {
            content,
            dtype,
            dims: shape.len(),
            shape: [0; MAX_DIMS],
            strides: [0; MAX_DIMS],
            payload_offset,
            payload_len: 0,
            sequence: 0,
            timestamp_ns: 0,
            checksum: None,
        };
        header.shape[..shape.len()].copy_from_slice(shape);
        header.strides[..shape.len()].copy_from_slice(strides);
        header.payload_len = header.span()?.1;
        header.check()?;
        Ok(header)
    }

    pub fn content(&self) -> Content {
        self.content
    }

    pub fn dtype(&self) -> DType {
        self.dtype
    }

    pub fn shape(&self) -> &[u64] {
        &self.shape[..self.dims]
    }

    /// Elements, not bytes, between neighbours in each dimension.
    pub fn strides(&self) -> &[u64] {
        &self.strides[..self.dims]
    }

    pub fn payload_offset(&self) -> u64 {
        self.payload_offset
    }

    pub fn payload_len(&self) -> u64 {
        self.payload_len
    }

    /// The bytes a guest writes at the address it returns.
    pub fn encode(&self) -> [u8; HEADER_BYTES] {
        let (modality, encoding, layout, colour, rate) = match self.content {
            Content::Image { layout, colour } => (1, 0, layout as u8, colour as u8, 0),
            Content::Png => (1, 1, 0, 0, 0),
            Content::Audio {
                layout,
                sample_rate,
            } => (2, 0, layout as u8, 0, sample_rate),
            Content::Tensor => (3, 0, 0, 0, 0),
        };
        let mut out = [0; HEADER_BYTES];
        let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(4, &VERSION.to_le_bytes());
        put(6, &(HEADER_BYTES as u16).to_le_bytes());
        put(8, &[modality, encoding, layout, colour]);
        put(12, &[self.dtype.code, self.dtype.bits, 1, 0]);
        put(16, &(self.dims as u32).to_le_bytes());
        put(20, &u32::from(self.checksum.is_some()).to_le_bytes());
        put(24, &rate.to_le_bytes());
        put(28, &self.checksum.unwrap_or(0).to_le_bytes());
        put(32, &self.sequence.to_le_bytes());
        put(40, &self.timestamp_ns.to_le_bytes());
        put(48, &self.payload_offset.to_le_bytes());
        put(56, &self.payload_len.to_le_bytes());
        for i in 0..MAX_DIMS {
            put(SHAPE_AT + i * 8, &self.shape[i].to_le_bytes());
            put(STRIDES_AT + i * 8, &self.strides[i].to_le_bytes());
        }
        out
    }

    pub(crate) fn decode(bytes: &[u8; HEADER_BYTES]) -> Result<Self, FrameError> {
        let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let u32_at = |at: usize| u32::from(u16_at(at)) | u32::from(u16_at(at + 2)) << 16;
        let u64_at = |at: usize| u64::from(u32_at(at)) | u64::from(u32_at(at + 4)) << 32;
        if bytes[..4] != MAGIC {
            return Err(FrameError::BadMagic);
        }
        let (version, header_len) = (u16_at(4), u16_at(6));
        if version != VERSION || usize::from(header_len) != HEADER_BYTES {
            return Err(FrameError::UnsupportedVersion {
                version,
                header_len,
            });
        }
        let rate = u32_at(24);
        let content = match (bytes[8], bytes[9], bytes[10], bytes[11], rate) {
            (1, 0, layout @ (1 | 2), colour @ 0..=4, 0) => Content::Image {
                layout: match layout {
                    1 => ImageLayout::Hwc,
                    _ => ImageLayout::Chw,
                },
                colour: match colour {
                    0 => Colour::Unspecified,
                    1 => Colour::Grey,
                    2 => Colour::Rgb,
                    3 => Colour::Rgba,
                    _ => Colour::Bgra,
                },
            },
            (1, 1, 0, 0, 0) => Content::Png,
            (2, 0, layout @ (3 | 4), 0, sample_rate) => Content::Audio {
                layout: match layout {
                    3 => AudioLayout::Interleaved,
                    _ => AudioLayout::Planar,
                },
                sample_rate,
            },
            (3, 0, 0, 0, 0) => Content::Tensor,
            _ => {
                return Err(FrameError::InvalidField(
                    "modality, encoding, layout, colour and sample rate disagree",
                ));
            }
        };
        let dims = u32_at(16);
        if dims as usize > MAX_DIMS {
            return Err(FrameError::Dimensions(dims.into()));
        }
        let flags = u32_at(20);
        if flags & !FLAG_CHECKSUM != 0 {
            return Err(FrameError::InvalidField("unknown flags"));
        }
        let header = Self {
            content,
            dtype: DType::decode(bytes[12], bytes[13], u16_at(14))?,
            dims: dims as usize,
            shape: std::array::from_fn(|i| u64_at(SHAPE_AT + i * 8)),
            strides: std::array::from_fn(|i| u64_at(STRIDES_AT + i * 8)),
            payload_offset: u64_at(48),
            payload_len: u64_at(56),
            sequence: u64_at(32),
            timestamp_ns: u64_at(40),
            checksum: (flags & FLAG_CHECKSUM != 0).then(|| u32_at(28)),
        };
        header.check()?;
        Ok(header)
    }

    /// Check every relation that does not need the memory size.
    fn check(&self) -> Result<(), FrameError> {
        let (min, max) = self.span()?;
        if !(min..=max).contains(&self.payload_len) {
            return Err(FrameError::LengthMismatch {
                payload_len: self.payload_len,
                min,
                max,
            });
        }
        let size = self.dtype.size();
        if !self.payload_offset.is_multiple_of(size) {
            return Err(FrameError::Misaligned {
                offset: self.payload_offset,
                size,
            });
        }
        if self.shape[self.dims..].iter().any(|&n| n != 0)
            || self.strides[self.dims..].iter().any(|&n| n != 0)
        {
            return Err(FrameError::InvalidField("unused dimensions must be zero"));
        }
        let valid = match self.content {
            Content::Image { layout, colour } => {
                let channel_axis = match layout {
                    ImageLayout::Hwc => 2,
                    ImageLayout::Chw => 0,
                };
                self.dims == 3
                    && colour
                        .channels()
                        .is_none_or(|n| self.shape[channel_axis] == n)
            }
            Content::Png => self.dims == 1 && self.dtype == DType::U8 && min == max,
            Content::Audio { sample_rate, .. } => self.dims == 2 && sample_rate > 0,
            Content::Tensor => true,
        };
        if valid {
            Ok(())
        } else {
            Err(FrameError::InvalidField("shape does not fit the content"))
        }
    }

    /// The payload lengths this shape allows: up to the last element, and up to
    /// the end of the last row's padding. Refuses overlapping elements, so the
    /// packed size never exceeds the payload.
    fn span(&self) -> Result<(u64, u64), FrameError> {
        let (shape, strides) = (self.shape(), self.strides());
        if shape.is_empty() {
            return Err(FrameError::Dimensions(0));
        }
        let (mut last, mut inner) = (0_u64, 1_u64);
        for i in (0..shape.len()).rev() {
            if shape[i] == 0 {
                return Err(FrameError::EmptyDimension(i));
            }
            if strides[i] < inner {
                return Err(FrameError::OverlappingStride(i));
            }
            last = mul(shape[i] - 1, strides[i])?
                .checked_add(last)
                .ok_or(FrameError::SizeOverflow)?;
            inner = mul(shape[i], strides[i])?;
        }
        let size = self.dtype.size();
        let elements = last.checked_add(1).ok_or(FrameError::SizeOverflow)?;
        Ok((mul(elements, size)?, mul(inner, size)?))
    }
}

fn mul(a: u64, b: u64) -> Result<u64, FrameError> {
    a.checked_mul(b).ok_or(FrameError::SizeOverflow)
}

/// Whether elements are contiguous in row-major order.
pub(crate) fn is_packed(shape: &[u64], strides: &[u64]) -> bool {
    let mut expected = 1;
    shape.iter().zip(strides).rev().all(|(&n, &stride)| {
        let packed = n == 1 || stride == expected;
        expected *= n;
        packed
    })
}
