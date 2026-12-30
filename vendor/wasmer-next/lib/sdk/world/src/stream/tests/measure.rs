use super::*;
use crate::admission::memory_counters;
use sha2::{Digest, Sha256};
use std::time::Instant;

#[test]
#[ignore = "run with benchmarks/wlk/duplex_stream.py"]
fn bursts() -> Result<(), Error> {
    const SIZE: usize = 64;
    const COUNT: usize = 4097;
    let packed = std::env::var_os("WORLD_PACKED").is_some();
    let width = if packed { WORD } else { 1 };
    let start = memory_counters()?;
    let setup = Instant::now();
    let (mut guest, mut stream) = Client::new(SIZE)?;
    let setup_ns = setup.elapsed().as_nanos();
    let mut output = [0; SIZE];
    let mut digest = Sha256::new();
    let mut times = Vec::with_capacity(COUNT);
    let run = Instant::now();
    for index in 0..COUNT {
        let input: [u8; SIZE] = std::array::from_fn(|i| (index + i) as u8);
        let tick = Instant::now();
        for chunk in input.chunks(width) {
            assert_eq!(stream.write(chunk)?, chunk.len());
        }
        for _ in 0..SIZE / width {
            assert_eq!(guest.next()?, 1);
        }
        stream.read_exact(&mut output)?;
        times.push(tick.elapsed().as_nanos());
        assert_eq!(output, input.map(|b| b ^ 1));
        digest.update(output);
    }
    let elapsed_ns = run.elapsed().as_nanos();
    stream.close_write()?;
    assert_eq!(guest.next()?, 1);
    assert_eq!(stream.read(&mut output)?, 0);
    let live = memory_counters()?;
    let sha256: [u8; 32] = digest.finalize().into();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "packed":packed,"width":width,"bytes":COUNT*SIZE,"setup_ns":setup_ns,
            "cold":times[0],"warm":&times[1..],"elapsed_ns":elapsed_ns,"sha256":sha256,"start":start,"live":live
        })
    );
    Ok(())
}
