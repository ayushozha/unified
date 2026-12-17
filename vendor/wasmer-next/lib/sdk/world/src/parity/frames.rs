//! WPR1 uses packed little-endian scalars. Input need not be aligned.
use super::{Error, Expected, MAX_EPISODE_BYTES, ParityReport, Program};

const HEADER: usize = 20;
const ROW: usize = 17;
const MAX_ROWS: usize = (MAX_EPISODE_BYTES as usize - HEADER) / ROW;

// Used only with constant offsets inside a checked fixed-size header or row.
fn field<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    let mut result = [0; N];
    result.copy_from_slice(&bytes[offset..offset + N]);
    result
}

fn reward(bytes: &[u8; ROW]) -> f64 {
    f64::from_le_bytes(field(bytes, 8))
}

fn expected(bytes: &[u8; ROW]) -> Expected {
    Expected {
        action: i32::from_le_bytes(field(bytes, 0)),
        observation: i32::from_le_bytes(field(bytes, 4)),
        reward: reward(bytes),
        terminated: bytes[16] & 1 != 0,
        truncated: bytes[16] & 2 != 0,
    }
}

impl Program {
    /// Verify one or more borrowed WPR1 episodes. See the SDK README for the
    /// wire layout. No alignment, pointer casts or intermediate step list.
    pub fn verify_parity_frames(
        &self,
        mut bytes: &[u8],
        expected_runs: Option<usize>,
    ) -> Result<ParityReport, Error> {
        let mut report = ParityReport::default();
        while !bytes.is_empty() {
            let invalid = |reason| Error::Record {
                run: report.runs + 1,
                reason,
            };
            let (header, remaining) = bytes
                .split_first_chunk::<HEADER>()
                .ok_or_else(|| invalid("incomplete frame header"))?;
            if &header[..4] != b"WPR1" {
                return Err(invalid("unrecognized episode frame"));
            }
            let count = u32::from_le_bytes(field(header, 4)) as usize;
            if !(1..=MAX_ROWS).contains(&count) {
                return Err(invalid("step count outside the episode limit"));
            }
            let (payload, next) = remaining
                .split_at_checked(count * ROW)
                .ok_or_else(|| invalid("incomplete episode steps"))?;
            let (rows, _) = payload.as_chunks::<ROW>();
            // A mismatch can short-circuit execution. Validate even the skipped rows.
            if rows
                .iter()
                .any(|row| row[16] > 3 || !reward(row).is_finite())
            {
                return Err(invalid("invalid step flags or reward"));
            }
            let seed = u64::from_le_bytes(field(header, 8));
            let initial = i32::from_le_bytes(field(header, 16));
            report.record(self, seed, initial, rows.iter().map(expected));
            bytes = next;
        }
        report.finish(expected_runs)
    }
}

#[cfg(test)]
mod tests;
