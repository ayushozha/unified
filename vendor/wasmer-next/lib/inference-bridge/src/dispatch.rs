//! The queue of parked requests and the HTTP calls that answer them.

use crate::{
    Config, Error, lock,
    request::{Request, body},
    ticket::{Call, Reply, Ticket},
    wire::{Event, Lines, retry_after},
};
use reqwest::{
    Client, Response, StatusCode, Url,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue},
    redirect::Policy,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, OwnedSemaphorePermit, Semaphore},
    task::{JoinHandle, yield_now},
    time::{Instant, sleep_until, timeout},
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Shorter than uvicorn's 5 s, so the server does not close a connection
/// at the moment it is used again.
const IDLE_CONNECTION: Duration = Duration::from_secs(4);
/// Time for the end of a stream whose answers are all complete.
const DRAIN: Duration = Duration::from_secs(1);
const FIRST_DELAY: Duration = Duration::from_millis(500);
const MAX_DELAY: Duration = Duration::from_secs(8);
/// A server that asks for more than this is treated as down.
const MAX_SERVER_DELAY: Duration = Duration::from_secs(120);
/// Part of an error body kept for the message.
const MAX_ERROR_BYTES: usize = 4096;

/// Sends requests from many worlds to one inference server.
pub struct Bridge {
    shared: Arc<Shared>,
    dispatcher: JoinHandle<()>,
}

impl Bridge {
    /// Starts the dispatcher. Must be called inside a Tokio runtime.
    pub fn new(config: Config) -> Result<Self, Error> {
        let invalid = |message: String| Error::Config(message.into());
        for (name, value) in [
            ("max_parked", config.max_parked),
            ("max_in_flight", config.max_in_flight),
        ] {
            if !(1..=Semaphore::MAX_PERMITS).contains(&value) {
                return Err(invalid(format!("{name} is out of range")));
            }
        }
        if config.max_batch == 0 {
            return Err(invalid("max_batch is out of range".into()));
        }
        let endpoint = |path: &str| {
            Url::parse(&format!("{}/{path}", config.url.trim_end_matches('/')))
                .map_err(|error| invalid(error.to_string()))
        };
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(key) = &config.api_key {
            let mut value = HeaderValue::try_from(format!("Bearer {key}"))
                .map_err(|_| invalid("api_key is not a valid header value".into()))?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let http = Client::builder()
            .default_headers(headers)
            .redirect(Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .pool_idle_timeout(IDLE_CONNECTION)
            .build()
            .map_err(|error| invalid(error.to_string()))?;
        let shared = Arc::new(Shared {
            http,
            completions: endpoint("completions")?,
            chat: endpoint("chat/completions")?,
            queue: Mutex::default(),
            arrived: Notify::new(),
            room: Arc::new(Semaphore::new(config.max_parked)),
            slots: Arc::new(Semaphore::new(config.max_in_flight)),
            config,
        });
        let dispatcher = tokio::spawn(shared.clone().dispatch());
        Ok(Self { shared, dispatcher })
    }

    /// Queue a request. Waits while `max_parked` requests are queued or running.
    pub async fn submit(&self, request: Request) -> Result<Ticket, Error> {
        let room = self.shared.room.clone().acquire_owned().await;
        let room = room.map_err(|_| Error::Closed)?;
        let reply = Arc::new(Reply::default());
        let deadline = Instant::now() + self.shared.config.timeout;
        let mut queue = lock(&self.shared.queue);
        let sequence = queue.next;
        queue.next += 1;
        queue.waiting.insert(
            sequence,
            Entry {
                sequence,
                request,
                reply: reply.clone(),
                deadline,
                refusals: 0,
                alone: false,
                slot: None,
                _room: room,
            },
        );
        drop(queue);
        self.shared.arrived.notify_one();
        Ok(Ticket {
            reply,
            shared: self.shared.clone(),
            sequence,
            deadline,
        })
    }

    /// Requests queued or running now.
    pub fn parked(&self) -> usize {
        self.shared.config.max_parked - self.shared.room.available_permits()
    }
}

impl Drop for Bridge {
    /// Queued requests fail with [`Error::Closed`]. Calls already sent finish.
    fn drop(&mut self) {
        self.dispatcher.abort();
        let mut queue = lock(&self.shared.queue);
        queue.closed = true;
        let waiting = std::mem::take(&mut queue.waiting);
        drop(queue);
        for entry in waiting.into_values() {
            entry.reply.fail(Error::Closed);
        }
    }
}

struct Entry {
    sequence: u64,
    request: Request,
    reply: Arc<Reply>,
    deadline: Instant,
    refusals: u32,
    /// A shared call was invalid, so this prompt goes out by itself.
    alone: bool,
    /// Held until the server finishes the prompt, even if the world is gone.
    slot: Option<OwnedSemaphorePermit>,
    _room: OwnedSemaphorePermit,
}

impl Entry {
    fn joins(&self, other: &Self) -> bool {
        !self.alone && !other.alone && self.request.joins(&other.request)
    }
}

#[derive(Default)]
struct Queue {
    /// Ordered by arrival. A refused request returns to its old place.
    waiting: BTreeMap<u64, Entry>,
    next: u64,
    resume_at: Option<Instant>,
    closed: bool,
}

pub(crate) struct Shared {
    config: Config,
    http: Client,
    completions: Url,
    chat: Url,
    queue: Mutex<Queue>,
    arrived: Notify,
    room: Arc<Semaphore>,
    slots: Arc<Semaphore>,
}

/// What to do with the worlds a failed call left unanswered.
enum Resend {
    /// The server may have run them.
    Never,
    /// The server did not run them and may later.
    Later(Option<Duration>),
    /// The server rejected the call as a whole; one prompt may be the cause.
    Alone,
}

struct Failure {
    error: Error,
    resend: Resend,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            error,
            resend: Resend::Never,
        }
    }
}

fn interrupted(error: reqwest::Error) -> Error {
    Error::Interrupted(describe(&error))
}

/// The error with its causes. reqwest prints only the outermost one.
fn describe(error: &dyn std::error::Error) -> Arc<str> {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text.into()
}

impl Shared {
    pub fn forget(&self, sequence: u64) {
        let entry = lock(&self.queue).waiting.remove(&sequence);
        drop(entry);
    }

    async fn dispatch(self: Arc<Self>) {
        while let Ok(slot) = self.slots.clone().acquire_owned().await {
            // Answers often end together. Let their slots come free first, so that
            // the next worlds share calls.
            yield_now().await;
            let batch = self.next_batch(slot).await;
            tokio::spawn(self.clone().call(batch));
        }
    }

    async fn next_batch(&self, slot: OwnedSemaphorePermit) -> Vec<Entry> {
        let mut slot = Some(slot);
        loop {
            let pause = {
                let mut queue = lock(&self.queue);
                let pause = queue.resume_at.filter(|at| *at > Instant::now());
                if pause.is_none() {
                    let batch = self.take_batch(&mut queue, &mut slot);
                    if !batch.is_empty() {
                        return batch;
                    }
                }
                pause
            };
            match pause {
                Some(at) => sleep_until(at).await,
                None => self.arrived.notified().await,
            }
        }
    }

    /// The oldest request and those right behind it that can share its call.
    fn take_batch(&self, queue: &mut Queue, slot: &mut Option<OwnedSemaphorePermit>) -> Vec<Entry> {
        let now = Instant::now();
        let mut batch: Vec<Entry> = Vec::new();
        while batch.len() < self.config.max_batch
            && let Some(oldest) = queue.waiting.first_entry()
        {
            if oldest.get().deadline <= now {
                oldest.remove().reply.fail(Error::Timeout);
                continue;
            }
            if batch
                .first()
                .is_some_and(|first| !first.joins(oldest.get()))
            {
                break;
            }
            let Some(slot) = slot
                .take()
                .or_else(|| self.slots.clone().try_acquire_owned().ok())
            else {
                break;
            };
            let mut entry = oldest.remove();
            entry.slot = Some(slot);
            batch.push(entry);
        }
        batch
    }

    async fn call(self: Arc<Self>, batch: Vec<Entry>) {
        let call = Arc::new(Call::default());
        let mut members: Vec<_> = batch
            .into_iter()
            .filter(|entry| entry.reply.attach(&call))
            .map(Some)
            .collect();
        let Some(deadline) = members.iter().flatten().map(|entry| entry.deadline).max() else {
            return;
        };
        let result = tokio::select! {
            result = self.exchange(&mut members, &call) => result,
            () = call.abandoned() => return,
            () = sleep_until(deadline) => Err(Error::Timeout.into()),
        };
        if let Err(failure) = result {
            self.settle(members.into_iter().flatten(), failure);
        }
    }

    /// One HTTP call. Members leave the list when the server finishes them.
    async fn exchange(&self, members: &mut [Option<Entry>], call: &Call) -> Result<(), Failure> {
        let requests: Vec<_> = members
            .iter()
            .flatten()
            .map(|entry| &entry.request)
            .collect();
        let (body, stream) = body(&requests)?;
        let url = if requests[0].is_chat() {
            &self.chat
        } else {
            &self.completions
        };
        let sent = self.http.post(url.clone()).body(body).send().await;
        let mut response = sent.map_err(|error| {
            if error.is_connect() {
                Failure {
                    error: Error::Connect(describe(&error)),
                    resend: Resend::Later(None),
                }
            } else {
                interrupted(error).into()
            }
        })?;
        if !response.status().is_success() {
            return Err(refusal(response, members.len()).await);
        }
        let limit = self.config.max_response_bytes;
        let mut lines = Lines::default();
        while let Some(chunk) = response.chunk().await.map_err(interrupted)? {
            lines.push(&chunk);
            if stream {
                while let Some(data) = lines.next_data() {
                    if data != b"[DONE]" {
                        deliver(data, members, limit)?;
                    }
                }
            }
            if lines.unfinished() > limit.saturating_mul(members.len()) {
                return Err(Error::TooLarge.into());
            }
            if members.iter().all(Option::is_none) {
                // Reading to the end lets the connection be used again.
                let _ = timeout(DRAIN, async {
                    while let Ok(Some(_)) = response.chunk().await {}
                })
                .await;
                return Ok(());
            }
            if call.is_abandoned() {
                return Ok(());
            }
        }
        if !stream {
            deliver(lines.rest(), members, limit)?;
        }
        if members.iter().any(Option::is_some) {
            return Err(Error::Interrupted("the server ended early".into()).into());
        }
        Ok(())
    }

    fn settle(&self, left: impl Iterator<Item = Entry>, failure: Failure) {
        let Failure { error, resend } = failure;
        let mut delay = match resend {
            Resend::Later(delay) => delay,
            _ => None,
        };
        let mut again = Vec::new();
        for mut entry in left {
            match resend {
                Resend::Later(_) if entry.refusals < self.config.max_retries => {
                    let backoff = FIRST_DELAY.saturating_mul(1 << entry.refusals.min(8));
                    delay.get_or_insert(backoff.min(MAX_DELAY));
                    entry.refusals += 1;
                }
                Resend::Alone => entry.alone = true,
                _ => {
                    entry.reply.fail(error.clone());
                    continue;
                }
            }
            entry.slot = None;
            again.push(entry);
        }
        let mut queue = lock(&self.queue);
        if let Some(delay) = delay {
            queue.resume_at = queue.resume_at.max(Some(Instant::now() + delay));
        }
        for entry in again {
            if queue.closed {
                entry.reply.fail(Error::Closed);
            } else if !entry.reply.is_done() {
                queue.waiting.insert(entry.sequence, entry);
            }
        }
        drop(queue);
        self.arrived.notify_one();
    }
}

async fn refusal(mut response: Response, members: usize) -> Failure {
    let status = response.status();
    let delay = retry_after(response.headers());
    let mut body = Vec::new();
    while body.len() < MAX_ERROR_BYTES
        && let Ok(Some(chunk)) = response.chunk().await
    {
        body.extend_from_slice(&chunk);
    }
    body.truncate(MAX_ERROR_BYTES);
    let resend = match status {
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
            if delay.is_none_or(|delay| delay <= MAX_SERVER_DELAY) =>
        {
            Resend::Later(delay)
        }
        StatusCode::BAD_REQUEST
        | StatusCode::PAYLOAD_TOO_LARGE
        | StatusCode::UNPROCESSABLE_ENTITY
            if members > 1 =>
        {
            Resend::Alone
        }
        _ => Resend::Never,
    };
    Failure {
        error: Error::Status {
            status: status.as_u16(),
            body: String::from_utf8_lossy(&body).into(),
        },
        resend,
    }
}

/// Gives each choice in one event to the world whose prompt it answers.
fn deliver(data: &[u8], members: &mut [Option<Entry>], limit: usize) -> Result<(), Error> {
    let event: Event =
        serde_json::from_slice(data).map_err(|error| Error::Protocol(error.to_string().into()))?;
    if let Some(error) = event.error {
        return Err(Error::Interrupted(error.get().into()));
    }
    for choice in event.choices {
        let Some(member) = members.get_mut(choice.index) else {
            return Err(Error::Protocol(
                "answer for a prompt that was not sent".into(),
            ));
        };
        let finished = choice.finish_reason.is_some();
        if let Some(entry) = member {
            entry.reply.append(choice, limit);
        }
        if finished {
            *member = None;
        }
    }
    Ok(())
}
