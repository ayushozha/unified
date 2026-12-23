# Observation frames

A guest environment writes a 160-byte header and a payload anywhere in its linear memory, then returns the header's address as its observation. The host checks the header and reads the payload in place.

```rust
use wlk_observation_frames::{Colour, Content, DType, Frame, HEADER_BYTES, Header, ImageLayout};

// The guest side. A Rust guest can use the same type; other languages write the table below.
let rgb = Content::Image { layout: ImageLayout::Hwc, colour: Colour::Rgb };
let header = Header::new(rgb, DType::U8, &[2, 2, 3], HEADER_BYTES as u64)?;
let mut memory = vec![7_u8; HEADER_BYTES + 12];
memory[..HEADER_BYTES].copy_from_slice(&header.encode());

// The host side. The view borrows the memory it was read from.
let frame = Frame::read(&memory, 0)?;
assert_eq!(frame.header().shape(), &[2, 2, 3]);
assert_eq!(frame.payload(), &[7; 12]);
# Ok::<(), wlk_observation_frames::FrameError>(())
```

With `wasmer-world`, read from a snapshot: `Frame::read(snapshot.memory(), step.observation as u32)`. A snapshot never changes, so a view stays correct after the world steps or is dropped. The compiler refuses to drop the snapshot while a view of it exists. Each live snapshot holds that world's changed pages, so drop frames you no longer need.

## Header

All fields are little endian. The tensor fields follow `DLTensor` in [DLPack](https://github.com/dmlc/dlpack), with an offset into linear memory in place of the pointer.

| Offset | Type | Field |
| --- | --- | --- |
| 0 | 4 bytes | Magic `WOBF` |
| 4 | `u16` | Version, 1 |
| 6 | `u16` | Header length, 160 |
| 8 | `u8` | Modality: 1 image, 2 audio, 3 tensor (charts, feature maps) |
| 9 | `u8` | Encoding: 0 raw, 1 PNG |
| 10 | `u8` | Layout: 0 none, 1 HWC, 2 CHW, 3 interleaved audio, 4 planar audio |
| 11 | `u8` | Colour: 0 unspecified, 1 grey, 2 RGB, 3 RGBA, 4 BGRA |
| 12 | `u8`, `u8`, `u16` | DLPack type code, bits, lanes (always 1) |
| 16 | `u32` | Number of dimensions, 1 to 6 |
| 20 | `u32` | Flags: bit 0 means the checksum is present |
| 24 | `u32` | Sample rate in Hz, audio only |
| 28 | `u32` | CRC-32 of the payload |
| 32 | `u64` | Sequence number |
| 40 | `u64` | Timestamp in nanoseconds, on the guest's clock |
| 48 | `u64` | Payload offset in linear memory |
| 56 | `u64` | Payload length in bytes |
| 64 | 6 × `u64` | Shape |
| 112 | 6 × `u64` | Strides, in elements |

Unused shape and stride entries are zero. Strides are row-major and may leave padding between rows. A PNG frame is a one-dimensional `u8` array holding the file; the host checks its signature and does not decode it.

`Frame::read` does not hash the payload. Call `Frame::verify` to check the CRC-32. Sequence numbers and timestamps are the guest's claims.

`Frame::copy_to` makes an explicit packed copy. `copy_batch` packs frames with the same content, type and shape into one buffer shaped `[frames, ...]`.
