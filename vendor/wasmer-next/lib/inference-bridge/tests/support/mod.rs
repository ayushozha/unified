//! A local stand-in for vLLM and SGLang. It speaks the OpenAI-compatible wire
//! format and runs prompts through a fixed number of batch slots. No model runs.
//!
//! The answer to prompt `P` is `P|0|1|..`, so a wrong mapping is visible.
//! Words in a prompt inject faults: `poison` (400 for the whole call),
//! `cut` (the connection breaks after one token), `hang` (no answer), `broken`
//! (500 after the prompt was accepted).

use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{StatusCode, header::RETRY_AFTER},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, mpsc},
    time::{Instant, sleep, sleep_until},
};

pub struct Settings {
    /// Prompts generated at once. Others wait, as in a real server.
    pub slots: usize,
    /// Prompts join the batch only at multiples of this time.
    pub window: Duration,
    /// Time to the first token.
    pub latency: Duration,
    /// Time between tokens.
    pub interval: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            slots: 256,
            window: Duration::ZERO,
            latency: Duration::from_millis(1),
            interval: Duration::ZERO,
        }
    }
}

#[derive(Default)]
pub struct Log {
    /// How often each prompt was run.
    pub runs: HashMap<String, u32>,
    /// Prompts per accepted HTTP call.
    pub calls: Vec<usize>,
    /// Prompts accepted and not finished, now and at most.
    pub open: usize,
    pub peak: usize,
    /// Prompts whose client went away first.
    pub aborted: usize,
    pub refused: usize,
    /// Status and `retry-after` for the next calls, used once each.
    pub refusals: VecDeque<(u16, Option<String>)>,
    pub authorization: Option<String>,
}

pub struct Server {
    settings: Settings,
    /// Start with no slots and add some later to hold every prompt.
    pub batch: Semaphore,
    started: Instant,
    pub log: Mutex<Log>,
}

impl Server {
    /// Serves on a free loopback port. Returns the server and its base URL.
    pub async fn start(settings: Settings) -> (Arc<Self>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self::serve(settings, listener)
    }

    pub fn serve(settings: Settings, listener: TcpListener) -> (Arc<Self>, String) {
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = Arc::new(Self {
            batch: Semaphore::new(settings.slots),
            settings,
            started: Instant::now(),
            log: Mutex::default(),
        });
        let router = Router::new()
            .route("/v1/completions", post(answer))
            .route("/v1/chat/completions", post(answer))
            .route("/calls", get(calls))
            .with_state(server.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (server, url)
    }

    async fn run(
        self: Arc<Self>,
        index: usize,
        prompt: String,
        chat: bool,
        tool: Option<String>,
        out: mpsc::UnboundedSender<io::Result<Value>>,
    ) {
        let finished = tokio::select! {
            () = self.generate(index, &prompt, chat, tool, &out) => true,
            () = out.closed() => false,
        };
        let mut log = self.log.lock().unwrap();
        log.open -= 1;
        log.aborted += usize::from(!finished);
    }

    async fn generate(
        &self,
        index: usize,
        prompt: &str,
        chat: bool,
        tool: Option<String>,
        out: &mpsc::UnboundedSender<io::Result<Value>>,
    ) {
        let _slot = self.batch.acquire().await.unwrap();
        let window = self.settings.window;
        if !window.is_zero() {
            let ticks = self.started.elapsed().as_nanos() / window.as_nanos() + 1;
            sleep_until(self.started + window * u32::try_from(ticks).unwrap()).await;
        }
        sleep(self.settings.latency).await;
        if prompt.contains("hang") {
            std::future::pending::<()>().await;
        }
        let mut parts: Vec<Value> = Vec::new();
        if let Some(name) = tool {
            let arguments = json!({ "q": prompt }).to_string();
            let (head, tail) = arguments.split_at(3);
            let part = |id: Value, name: Value, text: &str| {
                json!({"delta": {"tool_calls": [{
                    "index": 0, "id": id, "function": {"name": name, "arguments": text},
                }]}})
            };
            parts.push(part(json!(format!("call-{prompt}")), json!(name), head));
            parts.push(part(Value::Null, Value::Null, tail));
        } else {
            for text in tokens(prompt) {
                parts.push(if chat {
                    json!({"delta": {"content": text}})
                } else {
                    json!({"text": text, "logprobs": {"tokens": [text]}})
                });
            }
        }
        let last = parts.len() - 1;
        for (step, mut choice) in parts.into_iter().enumerate() {
            if step > 0 && !self.settings.interval.is_zero() {
                sleep(self.settings.interval).await;
            }
            choice["index"] = json!(index);
            choice["finish_reason"] = if step == last {
                json!("stop")
            } else {
                Value::Null
            };
            let _ = out.send(Ok(choice));
            if prompt.contains("cut") {
                let _ = out.send(Err(io::ErrorKind::ConnectionReset.into()));
                return;
            }
        }
    }
}

/// The tokens the stand-in produces. Lengths differ, so shared calls end unevenly.
fn tokens(prompt: &str) -> impl Iterator<Item = String> {
    let count = prompt.bytes().map(usize::from).sum::<usize>() % 5;
    std::iter::once(prompt.to_owned()).chain((0..count).map(|n| format!("|{n}")))
}

pub fn expected(prompt: &str) -> String {
    tokens(prompt).collect()
}

fn prompts(body: &Value) -> Vec<String> {
    let one = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if let Some(messages) = body["messages"].as_array() {
        return vec![one(&messages.last().unwrap()["content"])];
    }
    match &body["prompt"] {
        Value::Array(items) if !items.first().is_some_and(Value::is_number) => {
            items.iter().map(one).collect()
        }
        single => vec![one(single)],
    }
}

/// Accepted HTTP calls so far, for a client in another process.
async fn calls(State(server): State<Arc<Server>>) -> String {
    server.log.lock().unwrap().calls.len().to_string()
}

async fn answer(
    State(server): State<Arc<Server>>,
    headers: axum::http::HeaderMap,
    bytes: Bytes,
) -> Response {
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let prompts = prompts(&body);
    {
        let mut log = server.log.lock().unwrap();
        log.authorization = headers
            .get("authorization")
            .map(|value| value.to_str().unwrap().to_owned());
        if let Some((status, after)) = log.refusals.pop_front() {
            log.refused += 1;
            let mut response = StatusCode::from_u16(status).unwrap().into_response();
            if let Some(after) = after {
                response
                    .headers_mut()
                    .insert(RETRY_AFTER, after.parse().unwrap());
            }
            return response;
        }
        if prompts.iter().any(|prompt| prompt.contains("poison")) {
            log.refused += 1;
            return (StatusCode::BAD_REQUEST, "prompt is too long").into_response();
        }
        for prompt in &prompts {
            *log.runs.entry(prompt.clone()).or_default() += 1;
        }
        log.calls.push(prompts.len());
        if prompts.iter().any(|prompt| prompt.contains("broken")) {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        log.open += prompts.len();
        log.peak = log.peak.max(log.open);
    }
    let (out, mut chunks) = mpsc::unbounded_channel();
    let chat = body["messages"].is_array();
    let tool = body["tools"][0]["function"]["name"]
        .as_str()
        .map(str::to_owned);
    // Reverse order, so the client cannot rely on choices arriving by index.
    for (index, prompt) in prompts.into_iter().enumerate().rev() {
        let run = server
            .clone()
            .run(index, prompt, chat, tool.clone(), out.clone());
        tokio::spawn(run);
    }
    drop(out);
    if body["stream"] == true {
        let events = futures::stream::unfold(Some(chunks), |chunks| async {
            let mut chunks = chunks?;
            Some(match chunks.recv().await {
                Some(Ok(choice)) => {
                    let event = format!("data: {}\n\n", json!({ "choices": [choice] }));
                    (Ok(Bytes::from(event)), Some(chunks))
                }
                Some(Err(error)) => (Err(error), None),
                None => (Ok(Bytes::from_static(b"data: [DONE]\n\n")), None),
            })
        });
        return Body::from_stream(events).into_response();
    }
    let mut whole: Option<Value> = None;
    while let Some(choice) = chunks.recv().await {
        let Ok(choice) = choice else {
            let cut = io::Error::from(io::ErrorKind::ConnectionReset);
            let cut = futures::stream::iter([Err::<Bytes, _>(cut)]);
            return Body::from_stream(cut).into_response();
        };
        whole = Some(match whole {
            None => choice,
            Some(whole) => merge(whole, &choice),
        });
    }
    let mut choice = whole.unwrap();
    if let Some(message) = choice.as_object_mut().unwrap().remove("delta") {
        choice["message"] = message;
    }
    json!({ "choices": [choice] }).to_string().into_response()
}

/// Joins two chunks of one answer for a client that did not ask for a stream.
fn merge(mut whole: Value, next: &Value) -> Value {
    for path in [
        "/text",
        "/delta/content",
        "/delta/tool_calls/0/function/arguments",
    ] {
        if let (Some(Value::String(text)), Some(more)) = (
            whole.pointer_mut(path),
            next.pointer(path).and_then(Value::as_str),
        ) {
            text.push_str(more);
        }
    }
    whole["finish_reason"] = next["finish_reason"].clone();
    whole
}
