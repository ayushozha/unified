//! Real Wasm worlds ask, park, and resume with their own answers.

mod support;

use futures::future::join_all;
use serde_json::json;
use std::time::Duration;
use support::{Server, Settings, expected};
use wasmer_inference_bridge::{Bridge, Config, Params, Request};
use wasmer_world::{Limits, Program, Value, World};

/// `ask` mixes the last answer into the state and returns the next question.
const GUEST: &str = r#"(module
  (memory (export "memory") 1)
  (global $state (mut i32) (i32.const 0))
  (func (export "ask") (param i32) (result i32)
    global.get $state i32.const 31 i32.mul local.get 0 i32.add global.set $state
    i32.const 64 global.get $state i32.store
    global.get $state))"#;

const TURNS: usize = 3;

fn ask(world: &mut World, answer: i32) -> i32 {
    match *world.call("ask", &[Value::I32(answer)]).unwrap() {
        [Value::I32(question)] => question,
        ref other => panic!("unexpected result {other:?}"),
    }
}

/// What the world makes of the model's text.
fn reading(text: &str) -> i32 {
    text.bytes().fold(7, |hash: i32, byte| {
        hash.wrapping_mul(33).wrapping_add(byte.into())
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn wasm_worlds_park_and_resume_with_their_own_answers() {
    let (server, url) = Server::start(Settings {
        window: Duration::from_millis(2),
        ..Settings::default()
    })
    .await;
    let bridge = Bridge::new(Config::new(url)).unwrap();
    let params = Params::new(json!({"model": "policy"})).unwrap();
    let limits = Limits {
        pages: 1,
        fuel: 1000,
    };
    let program = Program::compile(GUEST, limits).unwrap();
    let bridge = &bridge;
    let rollouts = (0..1000).map(|id: i32| {
        let mut world = program.create();
        let params = params.clone();
        async move {
            let mut question = ask(&mut world, id);
            for turn in 0..TURNS {
                let prompt = format!("w{id} t{turn} q{question}");
                let ticket = bridge.submit(Request::text(&params, prompt)).await.unwrap();
                // The world is plain data here: no thread waits for the model.
                let text = ticket.wait().await.unwrap().text;
                question = ask(&mut world, reading(&text));
            }
            question
        }
    });
    let ends = join_all(rollouts).await;
    for (id, end) in (0..).zip(ends) {
        let mut state: i32 = id;
        for turn in 0..TURNS {
            let answer = expected(&format!("w{id} t{turn} q{state}"));
            state = state.wrapping_mul(31).wrapping_add(reading(&answer));
        }
        assert_eq!(end, state, "world {id} saw another world's answer");
    }
    let log = server.log.lock().unwrap();
    assert_eq!(log.runs.len(), 1000 * TURNS);
    assert!(log.runs.values().all(|runs| *runs == 1));
}
