use super::super::{FunctionBodyData, LocalFunctionIndex, PrimaryMap, build_function_buckets};

// Independent first-fit oracle. Placing each body into the earliest group
// with space is equivalent to the previous repeated scan in descending order.
fn check(sizes: &[usize], limit: u64) {
    let backing = vec![0; sizes.iter().copied().max().unwrap_or(0)];
    let mut data = PrimaryMap::<LocalFunctionIndex, _>::new();
    for (index, &len) in sizes.iter().enumerate() {
        data.push(FunctionBodyData {
            data: &backing[..len],
            module_offset: index as u64,
        });
    }
    let mut expected: Vec<(usize, Vec<u64>)> = Vec::new();
    let mut order: Vec<_> = sizes.iter().copied().zip(0u64..).collect();
    order.sort_unstable();
    for (len, index) in order.into_iter().rev() {
        if let Some((size, ids)) = expected
            .iter_mut()
            .find(|(used, _)| *used + len <= limit as usize)
        {
            *size += len;
            ids.push(index);
        } else {
            expected.push((len, vec![index]));
        }
    }
    let actual = build_function_buckets(&data, limit);
    let groups: Vec<_> = actual
        .into_iter()
        .map(|bucket| {
            let ids: Vec<_> = bucket
                .functions
                .into_iter()
                .map(|(id, body)| {
                    assert!(std::ptr::eq(body, &data[id]));
                    body.module_offset
                })
                .collect();
            (bucket.size, ids)
        })
        .collect();
    assert_eq!(groups, expected, "sizes {sizes:?}, limit {limit}");
}

#[test]
fn preserves_empty_equal_oversized_and_exact_groups() {
    for limit in [0, 1, 2, 8, 9, 13, u64::MAX] {
        for sizes in [
            &[][..],
            &[0],
            &[0, 0],
            &[4, 4, 4, 4, 4, 4],
            &[8, 0, 9, 0, 8],
            &[9, 4, 5, 2, 3, 1, 0, 0],
        ] {
            check(sizes, limit);
        }
    }
}

#[test]
fn identical_order_across_mixed_inputs() {
    let mut state = 13_u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        state >> 32
    };
    for _ in 0..2048 {
        let limit = next() % 128;
        let sizes: Vec<_> = (0..next() % 128).map(|_| (next() % 64) as usize).collect();
        check(&sizes, limit);
    }
}
