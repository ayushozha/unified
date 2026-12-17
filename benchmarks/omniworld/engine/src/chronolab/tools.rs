//! Public tool calls on the same fitted guest and transactional order book.
use super::{PooledPythonWorld, ThreadWorldPool, exec, services};
use crate::query_process_memory_bytes as memory;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

const OBSERVE: &str = "<sql>SELECT count(*) FROM orders WHERE settled IS NULL</sql>";
const OPEN: &str = r#"
from chronolab_tools import Session
episode=Session(app)
tool_turn=episode.respond
"#;

pub(super) fn start(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, case: &Value) {
    let mut config = case["initial"].clone();
    config["settings"]["horizon"] = json!(8);
    config["settings"]["damaged"] = json!(true);
    assert!(services::send(pool, world, c"open_case", &config));
    exec(pool, world, OPEN);
}

pub(super) fn patch(case: &Value) -> String {
    let path = case["edit"][0].as_str().expect("file");
    let body = case["edit"][1].as_str().expect("source");
    format!("<patch file=\"{path}\">{body}</patch>")
}

pub(super) fn turn(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    command: &str,
    text: bool,
) -> Value {
    let data = serde_json::to_vec(command).expect("string");
    if text {
        // Only integer byte values enter the reference interpreter command.
        let output = exec(
            pool,
            world,
            &format!("print(tool_turn(bytes({data:?})).decode(),flush=True)"),
        );
        return serde_json::from_str(&output).expect("text reply");
    }
    let mut output = [0u8; 8192];
    let n = pool
        .call_bytes(world, c"tool_turn", &data, &mut output)
        .expect("tool call");
    serde_json::from_slice(&output[..n]).expect("byte reply")
}

#[test]
#[ignore = "needs real deployment fixtures and public cases"]
fn branch_tools() {
    let (mut pool, mut world, cases) = services::setup();
    let case = &cases[0];
    start(&mut pool, &mut world, case);
    let report = turn(&mut pool, &mut world, OBSERVE, false);
    assert_eq!(report["result"]["rows"], json!([[4]]), "{report}");
    for command in ["<python>reconcile()</python>", "<python>settle()</python>"] {
        let report = turn(&mut pool, &mut world, command, false);
        assert_eq!(report["ok"], true, "{report}");
    }
    let snapshot = pool.snapshot_multi_instance(&world);
    let original = services::state(&mut pool, &mut world);
    let mut child = pool.fork_multi_instance_world(&snapshot, 0);
    let denied = turn(&mut pool, &mut child, "<sql>SELECT random()</sql>", false);
    assert_eq!(denied["ok"], false);
    assert_eq!(denied["turn"], 4);
    let settled = turn(&mut pool, &mut child, OBSERVE, false);
    assert_eq!(settled["result"]["rows"], json!([[0]]));
    assert_eq!(services::state(&mut pool, &mut world), original);
    pool.rewind_multi_instance(&mut child, &snapshot);
    assert_eq!(services::state(&mut pool, &mut child), original);
    let mut responses = Vec::new();
    for command in [&patch(case), "<pytest/>", "<submit/>"] {
        let report = turn(&mut pool, &mut child, command, false);
        assert_eq!(report["ok"], true, "{report}");
        responses.push(report);
    }
    assert_eq!(responses[0]["turn"], 4);
    assert_eq!(responses[1]["result"]["passed"], 3);
    assert_eq!(responses[2]["submitted"], true);
    assert_eq!(responses[2]["turn"], 8);
    let repaired = services::state(&mut pool, &mut child);
    assert_ne!(original, repaired);
    assert!(!services::send(
        &mut pool,
        &mut child,
        c"tool_turn",
        &json!("<submit/>")
    ));
    assert_eq!(services::state(&mut pool, &mut child), repaired);
    let ok = exec(
        &mut pool,
        &mut child,
        "assert app.book.db.in_transaction and episode.attempts==6 and episode.errors==0",
    );
    assert!(ok.is_empty());
    assert_eq!(services::state(&mut pool, &mut world), original);
}

#[test]
#[ignore = "run with chrono_tools.py"]
fn measure_turns() -> Result<(), &'static str> {
    let text = match std::env::var("UNIFIED_MODE").as_deref() {
        Ok("text") => true,
        Ok("bytes") => false,
        _ => return Err("select text or bytes"),
    };
    let first = memory();
    let setup = Instant::now();
    let (mut pool, mut world, cases) = services::setup();
    let setup = setup.elapsed().as_nanos();
    let mut times = Vec::with_capacity(8 * cases.len());
    let mut digest = Sha256::new();
    for case in &cases {
        start(&mut pool, &mut world, case);
        let path = case["edit"][0].as_str().expect("path");
        let read = format!("<python>read('{path}')</python>");
        for (i, command) in [
            OBSERVE,
            "<python>reconcile()</python>",
            "<python>settle()</python>",
            &read,
            &patch(case),
            "<python>filter()</python>",
            "<python>mean('order_amount')</python>",
            "<submit/>",
        ]
        .into_iter()
        .enumerate()
        {
            let begin = Instant::now();
            let report = turn(&mut pool, &mut world, command, text);
            times.push(begin.elapsed().as_nanos());
            assert_eq!(report["ok"], true, "{report}");
            assert_eq!(report["turn"], i + 1);
            assert_eq!(report["done"], i == 7);
            assert_eq!(report["submitted"], i == 7);
            match i {
                0 => assert_eq!(report["result"]["rows"], json!([[4]])),
                3 => assert_eq!(report["result"], case["initial"]["files"][path]),
                4 => assert_eq!(report["result"], path),
                6 => assert!(report["result"].as_f64().is_some_and(|mean| mean > 0.0)),
                _ => {}
            }
            digest.update(report.to_string());
        }
        digest.update(services::state(&mut pool, &mut world));
    }
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT {}",
        json!([first, memory(), setup, times, sha])
    );
    Ok(())
}
