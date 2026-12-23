//! One process per content and path. Run with benchmarks/wlk/observation_frames.py.

use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{hint::black_box, time::Instant};

fn memory() -> [u64; 2] {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: Darwin writes into our aligned, exclusive v2 struct. Read only on success.
    let data = unsafe {
        let rc = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast(),
        );
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        usage.assume_init()
    };
    [data.ri_phys_footprint, data.ri_resident_size]
}

/// Read every word, as a trainer would.
fn consume(bytes: &[u8]) -> u64 {
    let (words, _) = bytes.as_chunks::<8>();
    words
        .iter()
        .fold(0, |sum: u64, w| sum.wrapping_add(u64::from_le_bytes(*w)))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Message<'a> {
    #[serde(borrow)]
    observation: std::borrow::Cow<'a, str>,
}

/// What a JSON transport such as OpenEnv needs, without its socket.
/// Returns the pixels and the payload bytes written on the way.
fn through_json(payload: &[u8]) -> (Vec<u8>, usize) {
    let text = STANDARD.encode(payload);
    let encoded = text.len();
    let wire = serde_json::to_string(&Message {
        observation: text.into(),
    })
    .unwrap();
    let message: Message<'_> = serde_json::from_str(&wire).unwrap();
    let out = STANDARD.decode(message.observation.as_bytes()).unwrap();
    let copied = encoded + wire.len() + out.len();
    (out, copied)
}

#[test]
#[ignore = "run with benchmarks/wlk/observation_frames.py"]
fn measure_frames() {
    let path = std::env::var("FRAME_PATH").unwrap();
    let kind: u64 = std::env::var("FRAME_KIND").unwrap().parse().unwrap();
    let count: i32 = std::env::var("FRAME_COUNT").unwrap().parse().unwrap();
    let mut world = program().create();
    world.reset_episode(kind).unwrap();
    let (mut step_ns, mut deliver_ns, mut consume_ns) = (vec![], vec![], vec![]);
    let (mut copied, mut requested) = (0, 0);
    let mut digest = Sha256::new();
    let start = memory();
    for i in 0..=count {
        let timer = Instant::now();
        let step = world.step(i).unwrap();
        step_ns.push(timer.elapsed().as_nanos() as u64);
        let before = ALLOCATED.get();
        let timer = Instant::now();
        let state = world.snapshot();
        let frame = Frame::read(state.memory(), step.observation as u32).unwrap();
        let owned = match path.as_str() {
            "view" => None,
            "copy" => Some((frame.payload().to_vec(), frame.payload().len())),
            "json" => Some(through_json(frame.payload())),
            other => panic!("unknown path {other}"),
        };
        let bytes = owned.as_ref().map_or(frame.payload(), |(bytes, _)| bytes);
        black_box(bytes.as_ptr());
        deliver_ns.push(timer.elapsed().as_nanos() as u64);
        requested = ALLOCATED.get() - before;
        copied = owned.as_ref().map_or(0, |(_, copied)| *copied);
        let timer = Instant::now();
        let sum = black_box(consume(bytes));
        consume_ns.push(timer.elapsed().as_nanos() as u64);
        digest.update(sum.to_le_bytes());
    }
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    println!(
        r#"WLK_RESULT {{"step":{step_ns:?},"deliver":{deliver_ns:?},"consume":{consume_ns:?},"copied":{copied},"allocated":{requested},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
    );
}

/// Gather 64 screens into one training batch.
#[test]
#[ignore = "run with benchmarks/wlk/observation_frames.py"]
fn measure_batches() {
    const LANES: usize = 64;
    let framed = std::env::var("FRAME_PATH").unwrap() == "batch";
    let count: i32 = std::env::var("FRAME_COUNT").unwrap().parse().unwrap();
    let mut pool = Pool::new(&program().create(), LANES, Some(4)).unwrap();
    pool.reset_batch(&[Some(0); LANES]).unwrap();
    let (mut step_ns, mut deliver_ns, mut consume_ns) = (vec![], vec![], vec![]);
    let (mut copied, mut requested) = (0, 0);
    let mut digest = Sha256::new();
    let mut batch = vec![0; LANES * 84 * 84 * 4];
    let start = memory();
    for i in 0..=count {
        let timer = Instant::now();
        let steps = pool.step_batch(&[i; LANES]).unwrap();
        step_ns.push(timer.elapsed().as_nanos() as u64);
        let before = ALLOCATED.get();
        let timer = Instant::now();
        let states = pool.snapshots();
        let frames: Vec<_> = states
            .iter()
            .zip(&steps)
            .map(|(state, step)| Frame::read(state.memory(), step.observation as u32).unwrap())
            .collect();
        if framed {
            copy_batch(&frames, &mut batch).unwrap();
            copied = batch.len();
        } else {
            // Serialized bytes per world, then one concatenation.
            let parts: Vec<_> = frames.iter().map(|f| f.payload().to_vec()).collect();
            batch = parts.concat();
            copied = 2 * batch.len();
        }
        deliver_ns.push(timer.elapsed().as_nanos() as u64);
        requested = ALLOCATED.get() - before;
        let timer = Instant::now();
        let sum = black_box(consume(&batch));
        consume_ns.push(timer.elapsed().as_nanos() as u64);
        digest.update(sum.to_le_bytes());
    }
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    println!(
        r#"WLK_RESULT {{"step":{step_ns:?},"deliver":{deliver_ns:?},"consume":{consume_ns:?},"copied":{copied},"allocated":{requested},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
    );
}
