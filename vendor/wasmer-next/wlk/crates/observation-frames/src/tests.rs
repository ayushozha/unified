use super::*;

const RGB: Content = Content::Image {
    layout: ImageLayout::Hwc,
    colour: Colour::Rgb,
};
const PAYLOAD_AT: usize = 256;

fn memory(header: &Header) -> Vec<u8> {
    let mut memory: Vec<u8> = (0..4096).map(|i| i as u8).collect();
    memory[..HEADER_BYTES].copy_from_slice(&header.encode());
    memory
}

fn rgb() -> Header {
    Header::new(RGB, DType::U8, &[4, 5, 3], PAYLOAD_AT as u64).unwrap()
}

/// Overwrite one field of a valid header and read it back.
fn patched(at: usize, bytes: &[u8]) -> FrameError {
    let mut memory = memory(&rgb());
    memory[at..at + bytes.len()].copy_from_slice(bytes);
    Frame::read(&memory, 0).unwrap_err()
}

#[test]
fn every_content_survives_a_round_trip() {
    let audio = |layout| Content::Audio {
        layout,
        sample_rate: 48_000,
    };
    let chw = Content::Image {
        layout: ImageLayout::Chw,
        colour: Colour::Unspecified,
    };
    for (content, dtype, shape) in [
        (RGB, DType::U8, &[4, 5, 3][..]),
        (chw, DType::F16, &[7, 4, 5]),
        (audio(AudioLayout::Interleaved), DType::I16, &[100, 2]),
        (audio(AudioLayout::Planar), DType::F32, &[2, 100]),
        (Content::Tensor, DType::F64, &[3]),
        (Content::Tensor, DType::BOOL, &[1, 2, 3, 1, 2, 3]),
    ] {
        let mut header = Header::new(content, dtype, shape, PAYLOAD_AT as u64).unwrap();
        header.sequence = u64::MAX;
        header.timestamp_ns = 1 << 40;
        let mut memory = memory(&header);
        let end = PAYLOAD_AT + header.payload_len() as usize;
        header.checksum = Some(crc32fast::hash(&memory[PAYLOAD_AT..end]));
        memory[..HEADER_BYTES].copy_from_slice(&header.encode());
        let frame = Frame::read(&memory, 0).unwrap();
        assert_eq!(*frame.header(), header);
        assert_eq!(frame.payload(), &memory[PAYLOAD_AT..end]);
        frame.verify().unwrap();
        memory[end - 1] ^= 1;
        let frame = Frame::read(&memory, 0).unwrap();
        assert_eq!(frame.verify(), Err(FrameError::ChecksumMismatch));
    }
}

#[test]
fn png_is_an_opaque_byte_array_with_a_signature() {
    let header = Header::new(Content::Png, DType::U8, &[20], PAYLOAD_AT as u64).unwrap();
    let mut memory = memory(&header);
    assert_eq!(Frame::read(&memory, 0).unwrap_err(), FrameError::NotPng);
    memory[PAYLOAD_AT..][..8].copy_from_slice(&PNG_SIGNATURE);
    let frame = Frame::read(&memory, 0).unwrap();
    assert_eq!(frame.verify(), Err(FrameError::NoChecksum));
    assert_eq!(batch_len(&[frame]), Err(FrameError::BatchMismatch(0)));
}

#[test]
fn hostile_headers_are_refused() {
    let huge = u64::MAX.to_le_bytes();
    assert_eq!(patched(0, b"NOPE"), FrameError::BadMagic);
    assert!(matches!(
        patched(4, &[2]),
        FrameError::UnsupportedVersion { version: 2, .. }
    ));
    assert!(matches!(
        patched(6, &[0, 0]),
        FrameError::UnsupportedVersion { header_len: 0, .. }
    ));
    for (at, value) in [
        (8, 9),
        (9, 1),
        (10, 3),
        (11, 5),
        (20, 2),
        (24, 1),
        (88, 1),
        (136, 1),
    ] {
        assert!(
            matches!(patched(at, &[value]), FrameError::InvalidField(_)),
            "field at {at}"
        );
    }
    // RGB with BGRA's label, but still three channels.
    assert!(matches!(patched(11, &[4]), FrameError::InvalidField(_)));
    for bad in [[3, 64, 1], [2, 8, 1], [1, 0, 1], [1, 8, 4]] {
        assert!(matches!(
            patched(12, &bad),
            FrameError::UnsupportedType { .. }
        ));
    }
    assert_eq!(patched(16, &[0]), FrameError::Dimensions(0));
    assert_eq!(patched(16, &[7]), FrameError::Dimensions(7));
    assert_eq!(
        patched(16, &[255; 4]),
        FrameError::Dimensions(u32::MAX.into())
    );
    // Offset plus length wraps, then an offset just past the end.
    assert!(matches!(
        patched(48, &huge),
        FrameError::PayloadOutOfBounds {
            offset: u64::MAX,
            ..
        }
    ));
    assert!(matches!(
        patched(48, &4037_u64.to_le_bytes()),
        FrameError::PayloadOutOfBounds { len: 60, .. }
    ));
    for len in [0, 59, 61, u64::MAX] {
        assert_eq!(
            patched(56, &len.to_le_bytes()),
            FrameError::LengthMismatch {
                payload_len: len,
                min: 60,
                max: 60
            }
        );
    }
    assert_eq!(patched(64, &huge), FrameError::SizeOverflow);
    assert_eq!(patched(72, &huge), FrameError::SizeOverflow);
    assert_eq!(patched(72, &[0]), FrameError::EmptyDimension(1));
    assert_eq!(patched(112, &huge), FrameError::SizeOverflow);
}

#[test]
fn overlapping_strides_cannot_inflate_a_packed_copy() {
    // One million by one million elements that all share two megabytes.
    let n = 1_000_000;
    assert_eq!(
        Header::with_strides(Content::Tensor, DType::U8, &[n, n], &[1, 1], 0),
        Err(FrameError::OverlappingStride(0))
    );
    assert_eq!(
        Header::with_strides(Content::Tensor, DType::U8, &[4], &[0], 0),
        Err(FrameError::OverlappingStride(0))
    );
}

#[test]
fn header_and_payload_bounds_are_exact() {
    let mut memory = memory(&rgb());
    memory.truncate(PAYLOAD_AT + 60);
    Frame::read(&memory, 0).unwrap();
    memory.pop();
    assert!(matches!(
        Frame::read(&memory, 0),
        Err(FrameError::PayloadOutOfBounds { .. })
    ));
    for address in [memory.len() as u32 - HEADER_BYTES as u32 + 1, u32::MAX] {
        assert!(matches!(
            Frame::read(&memory, address),
            Err(FrameError::HeaderOutOfBounds { .. })
        ));
    }
    assert!(matches!(
        Frame::read(&[], 0),
        Err(FrameError::HeaderOutOfBounds { .. })
    ));
    assert_eq!(
        Header::new(Content::Tensor, DType::F32, &[2], 258),
        Err(FrameError::Misaligned {
            offset: 258,
            size: 4
        })
    );
}

#[test]
fn padded_rows_are_packed_on_copy_and_in_batches() {
    // Two rows of two RGB pixels, with rows eight bytes apart.
    let padded = Header::with_strides(RGB, DType::U8, &[2, 2, 3], &[8, 3, 1], 256).unwrap();
    assert_eq!(padded.payload_len(), 16);
    let padded = memory(&padded);
    let packed = memory(&Header::new(RGB, DType::U8, &[2, 2, 3], 256).unwrap());
    let frames = [
        Frame::read(&padded, 0).unwrap(),
        Frame::read(&packed, 0).unwrap(),
    ];
    let mut out = vec![0xff; batch_len(&frames).unwrap()];
    copy_batch(&frames, &mut out).unwrap();
    assert_eq!(out[..12], [0, 1, 2, 3, 4, 5, 8, 9, 10, 11, 12, 13]);
    assert_eq!(out[12..], (0..12).collect::<Vec<u8>>());
    assert_eq!(
        copy_batch(&frames, &mut out[1..]),
        Err(FrameError::OutputLength {
            expected: 24,
            actual: 23
        })
    );
    // A payload may stop at the last element instead of the last row's padding.
    let mut short = padded.clone();
    short[56] = 14;
    assert_eq!(Frame::read(&short, 0).unwrap().payload().len(), 14);
    short[56] = 13;
    assert!(Frame::read(&short, 0).is_err());
}

#[test]
fn batches_refuse_mixed_frames() {
    let a = memory(&rgb());
    let b = memory(&Header::new(RGB, DType::U8, &[5, 4, 3], 256).unwrap());
    let c = memory(&Header::new(Content::Tensor, DType::U8, &[4, 5, 3], 256).unwrap());
    let read = |m| Frame::read(m, 0).unwrap();
    for other in [&b, &c] {
        assert_eq!(
            batch_len(&[read(&a), read(&a), read(other)]),
            Err(FrameError::BatchMismatch(2))
        );
    }
    assert_eq!(batch_len(&[]), Ok(0));
    copy_batch(&[], &mut []).unwrap();
}

/// Mutate a valid header many ways. Reading must never panic, and any frame it
/// accepts must be safe to copy and no larger than its payload.
#[test]
fn random_headers_never_panic() {
    let base = memory(&rgb());
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut accepted = 0;
    for _ in 0..200_000 {
        let mut memory = base.clone();
        for _ in 0..1 + next() % 3 {
            let at = (next() % 20 * 8) as usize;
            let value = match next() % 4 {
                0 => next(),
                1 => next() % 256,
                2 => next() % 8192,
                _ => {
                    u64::from_le_bytes(memory[at..at + 8].try_into().unwrap()) ^ 1 << (next() % 64)
                }
            };
            memory[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        if let Ok(frame) = Frame::read(&memory, 0) {
            accepted += 1;
            assert!(frame.packed_len() <= frame.payload().len());
            let mut out = vec![0; frame.packed_len()];
            frame.copy_to(&mut out).unwrap();
        }
    }
    assert!(accepted > 1000, "only {accepted} frames reached the copy");
}
