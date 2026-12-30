//! Deterministic grouping for parallel code generation.
use super::{FunctionBodyData, FunctionBucket, LocalFunctionIndex, PrimaryMap};
use std::{cmp::Reverse, collections::BTreeSet};

/// Keep the largest body that fits, breaking ties by descending function index.
pub fn build_function_buckets<'a>(
    bodies: &'a PrimaryMap<LocalFunctionIndex, FunctionBodyData<'a>>,
    bucket_threshold_size: u64,
) -> Vec<FunctionBucket<'a>> {
    if bodies.is_empty() {
        return Vec::new();
    }
    let limit = bucket_threshold_size as usize;
    // A small module needs only the final sorted vector.
    if let Some(space) = bodies
        .values()
        .try_fold(limit, |room, body| room.checked_sub(body.data.len()))
    {
        let mut functions: Vec<_> = bodies.iter().collect();
        functions.sort_unstable_by_key(|(id, body)| Reverse((body.data.len(), id.as_u32())));
        return vec![FunctionBucket {
            functions,
            size: limit - space,
        }];
    }

    let mut remaining: BTreeSet<_> = bodies
        .iter()
        .map(|(id, body)| (body.data.len(), id.as_u32()))
        .collect();
    let mut buckets = Vec::new();
    while let Some((len, id)) = remaining.pop_last() {
        let mut bucket = FunctionBucket::new();
        let id = LocalFunctionIndex::from_u32(id);
        bucket.functions.push((id, &bodies[id]));
        bucket.size = len;
        // The first body may exceed the entire budget. A full bucket can
        // still accept zero-length bodies, but an oversized one cannot.
        while let Some(space) = limit.checked_sub(bucket.size) {
            let Some(&(len, id)) = remaining.range(..=(space, u32::MAX)).next_back() else {
                break;
            };
            remaining.remove(&(len, id));
            let id = LocalFunctionIndex::from_u32(id);
            bucket.functions.push((id, &bodies[id]));
            bucket.size += len;
        }
        buckets.push(bucket);
    }
    buckets
}

#[cfg(test)]
mod tests;
