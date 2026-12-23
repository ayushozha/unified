//! Observation frames published by a real guest and read from its checkpoints.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};
use wasmer_world::{Error, Pool, Program, Value, World};
use wlk_observation_frames::{
    AudioLayout, Colour, Content, DType, Frame, FrameError, ImageLayout, batch_len, copy_batch,
};

const SOURCE: &[u8] = include_bytes!("fixtures/frames.wat");
const FUEL: u64 = 100_000_000;
const PAYLOAD_AT: usize = 65_536;

thread_local! {
    static ALLOCATED: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: Every request goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.with(|n| n.set(n.get() + layout.size()));
        // SAFETY: Forwarded from the caller.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: Forwarded from the caller.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Bytes this thread requested while running `f`.
fn allocated<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ALLOCATED.get();
    let out = f();
    (out, ALLOCATED.get() - before)
}

fn program() -> Program {
    World::builder(SOURCE).fuel(FUEL).compile().unwrap()
}

fn words(first: u32, bytes: usize) -> Vec<u8> {
    (first..)
        .take(bytes / 4)
        .flat_map(u32::to_le_bytes)
        .collect()
}

#[test]
fn a_guest_publishes_every_content() {
    let program = program();
    let image = |colour| Content::Image {
        layout: ImageLayout::Hwc,
        colour,
    };
    let audio = Content::Audio {
        layout: AudioLayout::Interleaved,
        sample_rate: 48_000,
    };
    for (seed, content, dtype, shape) in [
        (0, image(Colour::Unspecified), DType::U8, &[84, 84, 4][..]),
        (1, image(Colour::Rgb), DType::U8, &[224, 224, 3]),
        (2, image(Colour::Rgb), DType::U8, &[1080, 1920, 3]),
        (3, audio, DType::I16, &[48_000, 2]),
        (4, Content::Tensor, DType::F32, &[4, 256]),
    ] {
        let mut world = program.create();
        world.reset_episode(seed).unwrap();
        let step = world.step(40).unwrap();
        let state = world.snapshot();
        let frame = Frame::read(state.memory(), step.observation as u32).unwrap();
        let header = frame.header();
        assert_eq!((header.content(), header.dtype()), (content, dtype));
        assert_eq!(header.shape(), shape);
        assert_eq!((header.sequence, header.timestamp_ns), (1, 16_666_667));
        assert_eq!(frame.packed_len(), frame.payload().len());
        let expected = if seed == 4 {
            (41..41 + 1024_u16)
                .flat_map(|n| f32::from(n).to_le_bytes())
                .collect()
        } else {
            words(41, frame.payload().len())
        };
        assert!(frame.payload() == expected, "payload of content {seed}");
    }
}

#[test]
fn a_guest_publishes_a_png_file() {
    let mut world = program().create();
    let address = world.reset_episode(5).unwrap() as u32;
    let state = world.snapshot();
    let frame = Frame::read(state.memory(), address).unwrap();
    assert_eq!(frame.header().content(), Content::Png);
    assert!(frame.payload().ends_with(b"IEND\xaeB`\x82"));
}

#[test]
fn reading_a_frame_copies_and_allocates_nothing() {
    let mut world = program().create();
    let address = world.reset_episode(2).unwrap() as u32;
    let state = world.snapshot();
    let (frame, bytes) = allocated(|| Frame::read(state.memory(), address).unwrap());
    assert_eq!(bytes, 0);
    assert_eq!(frame.payload().len(), 6_220_800);
    assert_eq!(
        frame.payload().as_ptr(),
        state.memory()[PAYLOAD_AT..].as_ptr()
    );
    let (_, bytes) = allocated(|| frame.payload().to_vec());
    assert_eq!(bytes, 6_220_800, "the counter sees an explicit copy");
}

#[test]
fn views_keep_their_bytes_after_steps_rewinds_and_drops() {
    let program = program();
    let mut world = program.create();
    let address = world.reset_episode(0).unwrap() as u32;
    let first = world.snapshot();
    let old = Frame::read(first.memory(), address).unwrap();
    for action in 1..=8 {
        world.step(action).unwrap();
    }
    let last = world.snapshot();
    let new = Frame::read(last.memory(), address).unwrap();
    assert_eq!((old.header().sequence, new.header().sequence), (0, 8));
    world.rewind(&first).unwrap();
    world.step(100).unwrap();
    drop((world, program));
    assert!(old.payload() == words(0, 28_224));
    assert!(new.payload() == words(16, 28_224));
}

#[test]
fn a_trapped_step_keeps_the_last_frame() {
    let mut world = program().create();
    let address = world.reset_episode(0).unwrap() as u32;
    world.step(6).unwrap();
    assert!(matches!(world.step(-1), Err(Error::Trap(_))));
    let state = world.snapshot();
    let frame = Frame::read(state.memory(), address).unwrap();
    assert_eq!(frame.header().sequence, 1);
    assert!(frame.payload() == words(7, 28_224));
}

#[test]
fn hostile_guests_get_typed_errors() {
    let mut clean = program().create();
    let address = clean.reset_episode(1).unwrap();
    let attack = |at: i32, value: u64| {
        let mut world = clean.fork();
        world
            .call("poke", &[Value::I32(at), Value::I64(value as i64)])
            .unwrap();
        let state = world.snapshot();
        Frame::read(state.memory(), address as u32).unwrap_err()
    };
    let memory_len = clean.snapshot().memory().len();
    assert_eq!(attack(1024, 0), FrameError::BadMagic);
    // Offset plus length wraps around, and an aligned offset passes the end.
    for offset in [u64::MAX, u64::MAX - 150_527, memory_len as u64 - 8] {
        assert_eq!(
            attack(1072, offset),
            FrameError::PayloadOutOfBounds {
                offset,
                len: 150_528,
                memory_len
            }
        );
    }
    for payload_len in [0, 150_527, 150_529, u64::MAX] {
        assert_eq!(
            attack(1080, payload_len),
            FrameError::LengthMismatch {
                payload_len,
                min: 150_528,
                max: 150_528
            }
        );
    }
    assert!(matches!(
        attack(1088, 225),
        FrameError::LengthMismatch { .. }
    ));
    for at in [1088, 1096, 1136] {
        assert_eq!(attack(at, 1 << 63), FrameError::SizeOverflow);
    }
    assert_eq!(attack(1136, 1), FrameError::OverlappingStride(0));
    // The guest returns an address whose header would run past its memory.
    let step = clean.step(-2).unwrap();
    assert_eq!(step.observation, -160);
    let state = clean.snapshot();
    assert!(matches!(
        Frame::read(state.memory(), step.observation as u32),
        Err(FrameError::HeaderOutOfBounds { .. })
    ));
}

#[test]
fn a_pool_fills_one_contiguous_batch() {
    const LANES: usize = 64;
    let mut pool = Pool::new(&program().create(), LANES, Some(4)).unwrap();
    pool.reset_batch(&[Some(0); LANES]).unwrap();
    let actions: Vec<i32> = (0..LANES as i32).map(|lane| lane * 1000).collect();
    let steps = pool.step_batch(&actions).unwrap();
    let states = pool.snapshots();
    let frames: Vec<_> = states
        .iter()
        .zip(&steps)
        .map(|(state, step)| Frame::read(state.memory(), step.observation as u32).unwrap())
        .collect();
    let mut batch = vec![0; batch_len(&frames).unwrap()];
    assert_eq!(batch.len(), LANES * 84 * 84 * 4);
    let (_, bytes) = allocated(|| copy_batch(&frames, &mut batch).unwrap());
    assert_eq!(bytes, 0);
    for (lane, frame) in batch.as_chunks::<28_224>().0.iter().enumerate() {
        assert!(
            frame[..] == words(lane as u32 * 1000 + 1, 28_224),
            "lane {lane}"
        );
    }
}

#[cfg(target_os = "macos")]
#[path = "observation_frames/measure.rs"]
mod measure;
