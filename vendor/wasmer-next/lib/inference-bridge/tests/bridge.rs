//! The bridge against a local stand-in server over real sockets.

mod support;

use futures::{StreamExt, future::join_all, stream::FuturesUnordered};
use serde_json::json;
use std::time::{Duration, Instant};
use support::{Server, Settings, expected};
use tokio::time::sleep;
use wasmer_inference_bridge::{Bridge, Config, Error, Params, Request};

fn params() -> Params {
    Params::new(json!({"model": "stand-in", "max_tokens": 8})).unwrap()
}

fn streaming() -> Params {
    Params::new(json!({"model": "stand-in", "stream": true})).unwrap()
}

/// Waits for a condition on the server that follows a client action.
async fn eventually(what: &str, check: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !check() {
        assert!(Instant::now() < end, "never happened: {what}");
        sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn twelve_thousand_parked_worlds_each_get_their_own_answer() {
    const WORLDS: usize = 12_000;
    let (server, url) = Server::start(Settings {
        slots: 0,
        window: Duration::from_millis(5),
        ..Settings::default()
    })
    .await;
    let bridge = Bridge::new(Config {
        max_in_flight: 64,
        max_batch: 16,
        ..Config::new(url)
    })
    .unwrap();
    let params = params();
    let mut tickets = Vec::new();
    for world in 0..WORLDS {
        let request = Request::text(&params, format!("world {world}"));
        tickets.push(bridge.submit(request).await.unwrap());
    }
    // Nothing has run yet, so every world is parked at the same time.
    assert_eq!(bridge.parked(), WORLDS);
    server.batch.add_permits(256);
    let answers = join_all(tickets.into_iter().map(|ticket| ticket.wait())).await;
    for (world, answer) in answers.into_iter().enumerate() {
        let answer = answer.unwrap();
        assert_eq!(answer.text, expected(&format!("world {world}")));
        assert_eq!(answer.finish_reason, "stop");
    }
    assert_eq!(bridge.parked(), 0);
    let log = server.log.lock().unwrap();
    assert_eq!(log.runs.len(), WORLDS);
    assert!(
        log.runs.values().all(|runs| *runs == 1),
        "a prompt ran twice"
    );
    assert!(log.peak <= 64, "{} prompts at once", log.peak);
    assert!(log.calls.iter().all(|prompts| *prompts <= 16));
    assert!(log.calls.len() < WORLDS, "no call was shared");
}

#[tokio::test]
async fn streamed_text_arrives_in_order_and_before_the_end() {
    let (_server, url) = Server::start(Settings {
        interval: Duration::from_millis(30),
        ..Settings::default()
    })
    .await;
    let bridge = Bridge::new(Config::new(url)).unwrap();
    let params = streaming();
    let prompt = (0..)
        .map(|n| format!("p{n}"))
        .find(|p| expected(p).ends_with("|3"))
        .unwrap();
    let read = async |mut ticket: wasmer_inference_bridge::Ticket| {
        let mut parts = Vec::new();
        while let Some(text) = ticket.next().await.unwrap() {
            parts.push(text);
        }
        (parts, ticket.wait().await.unwrap())
    };
    let ticket = bridge
        .submit(Request::text(&params, prompt.clone()))
        .await
        .unwrap();
    let (parts, end) = read(ticket).await;
    assert_eq!(parts.concat(), expected(&prompt));
    assert!(parts.len() > 1, "all text came at once");
    assert_eq!((end.text.as_str(), end.logprobs.len()), ("", 5));

    // A world that reads late still gets everything, in order.
    let mut ticket = bridge
        .submit(Request::text(&params, prompt.clone()))
        .await
        .unwrap();
    sleep(Duration::from_millis(400)).await;
    assert_eq!(ticket.next().await.unwrap(), Some(expected(&prompt)));
    assert_eq!(ticket.next().await.unwrap(), None);
}

#[tokio::test]
async fn chat_token_and_tool_answers_are_mapped_in_both_modes() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        api_key: Some("test-key".into()),
        ..Config::new(url)
    })
    .unwrap();
    for stream in [false, true] {
        let plain = Params::new(json!({"model": "m", "stream": stream})).unwrap();
        let tools = json!([{"type": "function", "function": {"name": "search"}}]);
        let tools = Params::new(json!({"model": "m", "stream": stream, "tools": tools})).unwrap();
        let messages = [json!({"role": "user", "content": "where?"})];
        let chat = Request::chat(&plain, &messages).unwrap();
        let answer = bridge.submit(chat).await.unwrap().wait().await.unwrap();
        assert_eq!(answer.text, expected("where?"));

        let tool = Request::chat(&tools, &messages).unwrap();
        let answer = bridge.submit(tool).await.unwrap().wait().await.unwrap();
        let [call] = &answer.tool_calls[..] else {
            panic!("expected one tool call: {answer:?}");
        };
        assert_eq!(
            (call.id.as_str(), call.name.as_str()),
            ("call-where?", "search")
        );
        assert_eq!(call.arguments, r#"{"q":"where?"}"#);

        let tokens = Request::tokens(&plain, vec![7, 8]);
        let answer = bridge.submit(tokens).await.unwrap().wait().await.unwrap();
        assert_eq!(answer.text, expected("[7,8]"));
    }
    let log = server.log.lock().unwrap();
    assert_eq!(log.authorization.as_deref(), Some("Bearer test-key"));
}

#[tokio::test]
async fn cancelled_worlds_leave_the_queue_and_the_server() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        max_in_flight: 2,
        ..Config::new(url)
    })
    .unwrap();
    let params = params();
    let submit = async |prompt: &str| bridge.submit(Request::text(&params, prompt)).await.unwrap();
    let running = [submit("hang a").await, submit("hang b").await];
    eventually("both running", || server.log.lock().unwrap().open == 2).await;

    // Queued: dropped at once, never sent.
    let queued = submit("never sent").await;
    assert_eq!(bridge.parked(), 3);
    drop(queued);
    assert_eq!(bridge.parked(), 2);

    // Running: the call is closed, and its place goes to the next world.
    drop(running);
    eventually("both aborted", || server.log.lock().unwrap().aborted == 2).await;
    let answer = submit("next").await.wait().await.unwrap();
    assert_eq!(answer.text, expected("next"));
    assert!(!server.log.lock().unwrap().runs.contains_key("never sent"));
}

#[tokio::test]
async fn one_cancelled_world_does_not_disturb_the_others_in_its_call() {
    let (server, url) = Server::start(Settings {
        latency: Duration::from_millis(100),
        ..Settings::default()
    })
    .await;
    let bridge = Bridge::new(Config::new(url)).unwrap();
    let params = params();
    // No await that yields between submits, so all four are sent together.
    let mut tickets = Vec::new();
    for prompt in ["a", "b", "c", "d"] {
        tickets.push(bridge.submit(Request::text(&params, prompt)).await.unwrap());
    }
    eventually("sent", || server.log.lock().unwrap().open == 4).await;
    assert_eq!(server.log.lock().unwrap().calls, [4]);
    drop(tickets.remove(1));
    for (ticket, prompt) in tickets.into_iter().zip(["a", "c", "d"]) {
        assert_eq!(ticket.wait().await.unwrap().text, expected(prompt));
    }
    eventually("room is free", || bridge.parked() == 0).await;
}

#[tokio::test]
async fn a_timeout_frees_the_server_and_is_not_resent() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        max_in_flight: 1,
        timeout: Duration::from_millis(300),
        ..Config::new(url)
    })
    .unwrap();
    let params = params();
    let stuck = bridge.submit(Request::text(&params, "hang")).await.unwrap();
    let behind = bridge.submit(Request::text(&params, "late")).await.unwrap();
    let (stuck, behind) = tokio::join!(stuck.wait(), behind.wait());
    assert!(matches!(stuck, Err(Error::Timeout)), "{stuck:?}");
    assert!(matches!(behind, Err(Error::Timeout)), "{behind:?}");
    eventually("aborted", || server.log.lock().unwrap().aborted == 1).await;
    let next = bridge.submit(Request::text(&params, "next")).await.unwrap();
    assert_eq!(next.wait().await.unwrap().text, expected("next"));
    let log = server.log.lock().unwrap();
    assert_eq!((log.runs["hang"], log.runs.get("late")), (1, None));
}

#[tokio::test]
async fn refused_calls_wait_as_told_and_run_once() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config::new(url)).unwrap();
    server
        .log
        .lock()
        .unwrap()
        .refusals
        .extend([(429, Some("1".into())), (503, Some("1".into()))]);
    let started = Instant::now();
    let params = params();
    let mut tickets = Vec::new();
    for n in 0..100 {
        let request = Request::text(&params, format!("r{n}"));
        tickets.push(bridge.submit(request).await.unwrap());
    }
    for (n, answer) in join_all(tickets.into_iter().map(|t| t.wait()))
        .await
        .into_iter()
        .enumerate()
    {
        assert_eq!(answer.unwrap().text, expected(&format!("r{n}")));
    }
    assert!(started.elapsed() >= Duration::from_secs(1), "did not wait");
    let log = server.log.lock().unwrap();
    assert_eq!(log.refused, 2);
    assert_eq!(log.runs.len(), 100);
    assert!(log.runs.values().all(|runs| *runs == 1));
}

#[tokio::test]
async fn refusals_end_in_the_servers_error() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        max_retries: 1,
        ..Config::new(url)
    })
    .unwrap();
    let ask = async || {
        let request = Request::text(&params(), "x");
        bridge.submit(request).await.unwrap().wait().await
    };
    let zero = || (503, Some("0".into()));
    server.log.lock().unwrap().refusals.extend([zero(), zero()]);
    assert!(matches!(
        ask().await,
        Err(Error::Status { status: 503, .. })
    ));
    // A server that asks for an hour is down; the world hears that now.
    let hour = (429, Some("3600".into()));
    server.log.lock().unwrap().refusals.push_back(hour);
    assert!(matches!(
        ask().await,
        Err(Error::Status { status: 429, .. })
    ));
    assert_eq!(ask().await.unwrap().text, expected("x"));
    assert_eq!(server.log.lock().unwrap().runs["x"], 1);
}

#[tokio::test]
async fn one_bad_prompt_fails_only_its_own_world() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config::new(url)).unwrap();
    let params = params();
    let mut tickets = Vec::new();
    for prompt in ["a", "poison", "b"] {
        tickets.push(bridge.submit(Request::text(&params, prompt)).await.unwrap());
    }
    let answers = join_all(tickets.into_iter().map(|t| t.wait())).await;
    assert_eq!(answers[0].as_ref().unwrap().text, expected("a"));
    assert!(matches!(
        &answers[1],
        Err(Error::Status { status: 400, .. })
    ));
    assert_eq!(answers[2].as_ref().unwrap().text, expected("b"));
    let log = server.log.lock().unwrap();
    assert_eq!((log.runs["a"], log.runs["b"], log.runs.len()), (1, 1, 2));
}

#[tokio::test]
async fn unknown_outcomes_are_reported_and_never_resent() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config::new(url)).unwrap();
    for (params, prompt) in [
        (params(), "cut whole"),
        (streaming(), "cut stream"),
        (params(), "broken"),
    ] {
        let request = Request::text(&params, prompt);
        let error = bridge.submit(request).await.unwrap().wait().await;
        match prompt {
            "broken" => assert!(matches!(error, Err(Error::Status { status: 500, .. }))),
            _ => assert!(matches!(error, Err(Error::Interrupted(_))), "{error:?}"),
        }
        assert_eq!(server.log.lock().unwrap().runs[prompt], 1);
    }
}

#[tokio::test]
async fn a_server_that_starts_late_gets_every_request_once() {
    // Reserve a port, close it, and open the server there after the first attempt.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let bridge = Bridge::new(Config::new(format!("http://{address}/v1"))).unwrap();
    let ticket = bridge
        .submit(Request::text(&params(), "early"))
        .await
        .unwrap();
    sleep(Duration::from_millis(200)).await;
    let listener = tokio::net::TcpListener::bind(address).await.unwrap();
    let (server, _) = Server::serve(Settings::default(), listener);
    assert_eq!(ticket.wait().await.unwrap().text, expected("early"));
    assert_eq!(server.log.lock().unwrap().runs["early"], 1);
}

#[tokio::test]
async fn submit_waits_when_the_bridge_is_full() {
    let (_server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        max_parked: 2,
        ..Config::new(url)
    })
    .unwrap();
    let params = params();
    let ask = || bridge.submit(Request::text(&params, "hang"));
    let held = (ask().await.unwrap(), ask().await.unwrap());
    let blocked = tokio::time::timeout(Duration::from_millis(100), ask()).await;
    assert!(blocked.is_err(), "accepted a third request");
    drop(held);
    let third = tokio::time::timeout(Duration::from_secs(5), ask()).await;
    assert!(third.is_ok(), "room was not given back");
}

#[tokio::test]
async fn an_oversized_answer_ends_only_its_own_world() {
    let (_server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        max_response_bytes: 400,
        ..Config::new(url)
    })
    .unwrap();
    let params = params();
    let big = "x".repeat(300);
    let mut tickets = Vec::new();
    for prompt in ["small", &big] {
        tickets.push(bridge.submit(Request::text(&params, prompt)).await.unwrap());
    }
    let answers = join_all(tickets.into_iter().map(|t| t.wait())).await;
    assert_eq!(answers[0].as_ref().unwrap().text, expected("small"));
    assert!(
        matches!(answers[1], Err(Error::TooLarge)),
        "{:?}",
        answers[1]
    );
}

#[tokio::test]
async fn closing_the_bridge_ends_queued_requests() {
    let (_server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        max_in_flight: 1,
        ..Config::new(url)
    })
    .unwrap();
    let params = params();
    let _running = bridge.submit(Request::text(&params, "hang")).await.unwrap();
    sleep(Duration::from_millis(50)).await;
    let queued = bridge
        .submit(Request::text(&params, "queued"))
        .await
        .unwrap();
    drop(bridge);
    assert!(matches!(queued.wait().await, Err(Error::Closed)));
}

#[tokio::test(flavor = "multi_thread")]
async fn random_cancels_lose_nothing_and_leak_nothing() {
    let (server, url) = Server::start(Settings::default()).await;
    let bridge = Bridge::new(Config {
        max_in_flight: 32,
        ..Config::new(url)
    })
    .unwrap();
    let params = params();
    let mut worlds = FuturesUnordered::new();
    for n in 0..4000_u64 {
        let ticket = bridge
            .submit(Request::text(&params, format!("c{n}")))
            .await
            .unwrap();
        worlds.push(async move {
            if n % 3 == 0 {
                let patience = Duration::from_micros(n * 7919 % 50_000);
                let _ = tokio::time::timeout(patience, ticket.wait()).await;
            } else {
                assert_eq!(
                    ticket.wait().await.unwrap().text,
                    expected(&format!("c{n}"))
                );
            }
        });
    }
    while worlds.next().await.is_some() {}
    eventually("room is free", || bridge.parked() == 0).await;
    let log = server.log.lock().unwrap();
    assert!(log.runs.values().all(|runs| *runs == 1));
    assert!(log.runs.len() >= 2666);
}

#[tokio::test]
async fn bad_configuration_is_refused() {
    for config in [
        Config::new("not a url"),
        Config {
            max_in_flight: 0,
            ..Config::new("http://127.0.0.1:1/v1")
        },
        Config {
            api_key: Some("line\nbreak".into()),
            ..Config::new("http://127.0.0.1:1/v1")
        },
    ] {
        assert!(matches!(Bridge::new(config), Err(Error::Config(_))));
    }
}
