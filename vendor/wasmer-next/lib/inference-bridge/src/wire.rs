//! Server-sent events, answer chunks and retry headers.

use reqwest::header::HeaderMap;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::time::{Duration, SystemTime};

/// One streamed chunk, or a whole answer that was not streamed.
#[derive(Deserialize)]
pub(crate) struct Event {
    #[serde(default)]
    pub choices: Vec<Choice>,
    pub error: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
pub(crate) struct Choice {
    #[serde(default)]
    pub index: usize,
    pub text: Option<String>,
    #[serde(alias = "message")]
    pub delta: Option<Delta>,
    pub logprobs: Option<Box<RawValue>>,
    pub finish_reason: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Delta {
    pub content: Option<String>,
    pub tool_calls: Option<Vec<CallPart>>,
}

#[derive(Deserialize)]
pub(crate) struct CallPart {
    /// Missing in answers that were not streamed; the position counts then.
    pub index: Option<usize>,
    pub id: Option<String>,
    pub function: Option<FunctionPart>,
}

#[derive(Deserialize)]
pub(crate) struct FunctionPart {
    pub name: Option<String>,
    pub arguments: Option<String>,
}

/// Splits a byte stream into lines that may cross chunk borders.
#[derive(Default)]
pub(crate) struct Lines {
    bytes: Vec<u8>,
    start: usize,
    scanned: usize,
}

impl Lines {
    pub fn push(&mut self, chunk: &[u8]) {
        self.bytes.drain(..self.start);
        self.scanned -= self.start;
        self.start = 0;
        self.bytes.extend_from_slice(chunk);
    }

    /// The payload of the next `data:` line. Other lines are skipped.
    pub fn next_data(&mut self) -> Option<&[u8]> {
        loop {
            let Some(length) = self.bytes[self.scanned..].iter().position(|b| *b == b'\n') else {
                self.scanned = self.bytes.len();
                return None;
            };
            let (start, end) = (self.start, self.scanned + length);
            self.start = end + 1;
            self.scanned = self.start;
            if self.bytes[start..end].starts_with(b"data:") {
                return Some(self.bytes[start + b"data:".len()..end].trim_ascii());
            }
        }
    }

    /// Everything not yet returned, for an answer that was not streamed.
    pub fn rest(&self) -> &[u8] {
        &self.bytes[self.start..]
    }

    pub fn unfinished(&self) -> usize {
        self.bytes.len() - self.start
    }
}

/// How long the server asks to wait: `retry-after-ms`, then `retry-after` as
/// seconds or an HTTP date, in the order the OpenAI SDK reads them.
pub(crate) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let number = |name, unit: f64| {
        let value: f64 = headers.get(name)?.to_str().ok()?.trim().parse().ok()?;
        Duration::try_from_secs_f64(value / unit).ok()
    };
    number("retry-after-ms", 1000.0)
        .or_else(|| number("retry-after", 1.0))
        .or_else(|| {
            let date = httpdate::parse_http_date(headers.get("retry-after")?.to_str().ok()?);
            Some(
                date.ok()?
                    .duration_since(SystemTime::now())
                    .unwrap_or_default(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_survive_every_split() {
        let stream =
            "data: {\"é\":1}\r\n\r\n: ping\nevent: x\ndata:[DONE]\n\ndata: open".as_bytes();
        for size in 1..stream.len() {
            let (mut lines, mut found) = (Lines::default(), Vec::new());
            for chunk in stream.chunks(size) {
                lines.push(chunk);
                while let Some(data) = lines.next_data() {
                    found.push(String::from_utf8(data.to_vec()).unwrap());
                }
            }
            assert_eq!(found, ["{\"é\":1}", "[DONE]"]);
            assert_eq!(lines.unfinished(), "data: open".len());
        }
    }

    #[test]
    fn reads_every_retry_header_form() {
        let read = |name: &'static str, value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(name, value.parse().unwrap());
            retry_after(&headers)
        };
        assert_eq!(read("retry-after", "2"), Some(Duration::from_secs(2)));
        assert_eq!(
            read("retry-after-ms", "250"),
            Some(Duration::from_millis(250))
        );
        let date = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(30));
        let wait = read("retry-after", &date).unwrap();
        assert!((28..=30).contains(&wait.as_secs()), "{wait:?}");
        let past = "Sun, 06 Nov 1994 08:49:37 GMT";
        assert_eq!(read("retry-after", past), Some(Duration::ZERO));
        for bad in ["-1", "NaN", "inf", "soon"] {
            assert_eq!(read("retry-after", bad), None);
        }
    }
}
