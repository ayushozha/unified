//! Read a batch of nonnegative integer nanosecond samples from stdin.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let samples: Vec<u64> = serde_json::from_reader(std::io::stdin().lock())?;
    println!("{}", benchmark_latency::nanoseconds(&samples)?);
    Ok(())
}
