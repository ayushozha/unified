use super::*;
use crate::Limits;

fn program() -> Result<Program, Error> {
    Program::compile(
        include_bytes!("../../../tests/fixtures/episode.wat"),
        Limits::default(),
    )
}

fn success(seed: u64) -> Vec<u8> {
    let mut buf = b"WPR1".to_vec();
    buf.extend(2_u32.to_le_bytes());
    buf.extend(seed.to_le_bytes());
    let state = seed as i32;
    buf.extend(state.to_le_bytes());
    for (action, delta, flags) in [(1_i32, 1, 0_u8), (3, 4, 2)] {
        buf.extend(action.to_le_bytes());
        buf.extend(state.wrapping_add(delta).to_le_bytes());
        buf.extend(f64::from(action).to_le_bytes());
        buf.push(flags);
    }
    buf
}

#[test]
fn borrowed_unaligned_records_match_text_and_first_error() -> Result<(), Error> {
    let program = program()?;
    let mut input = vec![0xff];
    let mut text = String::new();
    for (i, seed) in [5_u64, 6, 99, 7].into_iter().enumerate() {
        let mut records = success(seed);
        if i == 1 {
            *records.last_mut().expect("flags") = 0;
        }
        input.extend(records);
        text.push_str(&serde_json::json!({
            "seed":seed,"initial":seed,
            "steps":[
               {"action":1,"observation":seed+1,"reward":1,"terminated":false,"truncated":false},
               {"action":3,"observation":seed+4,"reward":3,"terminated":false,"truncated":i!=1}
            ]
        }).to_string());
        text.push('\n');
    }
    let report = program.verify_parity_frames(&input[1..], Some(4))?;
    assert_eq!(
        report.json()?,
        program.verify_parity(text.as_bytes(), Some(4))?.json()?
    );
    assert_eq!((report.matched, report.failed), (2, 2));
    let first = report.first_mismatch.expect("first difference");
    assert_eq!((first.run, first.step, first.field), (2, 2, "truncated"));
    assert!(program.verify_parity_frames(&input[1..], Some(5)).is_err());
    assert_eq!(
        program
            .verify_parity_frames(&success(u64::MAX), None)?
            .matched,
        1
    );
    Ok(())
}

#[test]
fn every_truncation_and_unbounded_count_fails() -> Result<(), Error> {
    let program = program()?;
    let frame = success(15);
    for cut in 0..frame.len() {
        assert!(program.verify_parity_frames(&frame[..cut], None).is_err());
    }
    for count in [0, MAX_ROWS as u32 + 1, u32::MAX] {
        let mut changed = frame.clone();
        changed[4..8].copy_from_slice(&count.to_le_bytes());
        assert!(matches!(
            program.verify_parity_frames(&changed, None),
            Err(Error::Record { run: 1, .. })
        ));
    }
    let mut extra = frame.clone();
    extra.push(0);
    assert!(matches!(
        program.verify_parity_frames(&extra, None),
        Err(Error::Record { run: 2, .. })
    ));
    extra[3] = b'2';
    assert!(matches!(
        program.verify_parity_frames(&extra, None),
        Err(Error::Record { run: 1, .. })
    ));
    Ok(())
}

#[test]
fn an_early_mismatch_does_not_hide_invalid_rows() -> Result<(), Error> {
    let program = program()?;
    let mut frame = success(4);
    frame[16] ^= 1;
    assert_eq!(program.verify_parity_frames(&frame, None)?.failed, 1);
    let start = HEADER + ROW + 8;
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut bad = frame.clone();
        bad[start..start + 8].copy_from_slice(&invalid.to_le_bytes());
        assert!(matches!(
            program.verify_parity_frames(&bad, None),
            Err(Error::Record { run: 1, .. })
        ));
    }
    *frame.last_mut().expect("flags") = 4;
    assert!(program.verify_parity_frames(&frame, None).is_err());
    Ok(())
}

#[cfg(target_os = "macos")]
mod measure;
