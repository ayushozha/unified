//! What a world asks, and the JSON body for one or more worlds.

use crate::Error;
use serde::Serialize;
use serde_json::{Map, Value, value::RawValue};
use std::sync::Arc;

/// Model and sampling fields shared by many requests.
#[derive(Clone)]
pub struct Params(Arc<Shared>);

#[derive(PartialEq)]
struct Shared {
    fields: Map<String, Value>,
    stream: bool,
}

/// Fields the bridge sets itself, or that would break one answer per prompt.
const RESERVED: [&str; 5] = ["prompt", "messages", "stream_options", "n", "best_of"];

impl Params {
    /// Takes the fields of an OpenAI request body, without the prompt or messages.
    pub fn new(fields: Value) -> Result<Self, Error> {
        let Value::Object(mut fields) = fields else {
            return Err(Error::Request("parameters must be a JSON object".into()));
        };
        if let Some(name) = RESERVED.iter().find(|name| fields.contains_key(**name)) {
            return Err(Error::Request(format!("`{name}` is not allowed").into()));
        }
        let stream = match fields.remove("stream") {
            None => false,
            Some(Value::Bool(stream)) => stream,
            Some(_) => return Err(Error::Request("`stream` must be a boolean".into())),
        };
        Ok(Self(Arc::new(Shared { fields, stream })))
    }
}

/// One question from one world.
#[derive(Clone)]
pub struct Request {
    params: Params,
    input: Input,
}

#[derive(Clone)]
enum Input {
    Text(Box<str>),
    Tokens(Box<[u32]>),
    Chat(Box<RawValue>),
}

impl Request {
    /// Complete a text prompt.
    pub fn text(params: &Params, prompt: impl Into<Box<str>>) -> Self {
        Self::with(params, Input::Text(prompt.into()))
    }

    /// Complete a prompt that is already tokenized.
    pub fn tokens(params: &Params, prompt: impl Into<Box<[u32]>>) -> Self {
        Self::with(params, Input::Tokens(prompt.into()))
    }

    /// Answer a list of chat messages, possibly with tool calls.
    pub fn chat(params: &Params, messages: &impl Serialize) -> Result<Self, Error> {
        let messages = serde_json::value::to_raw_value(messages)
            .map_err(|error| Error::Request(error.to_string().into()))?;
        Ok(Self::with(params, Input::Chat(messages)))
    }

    fn with(params: &Params, input: Input) -> Self {
        Self {
            params: params.clone(),
            input,
        }
    }

    pub(crate) fn is_chat(&self) -> bool {
        matches!(self.input, Input::Chat(_))
    }

    /// Whether both prompts can go in one HTTP call.
    pub(crate) fn joins(&self, other: &Self) -> bool {
        matches!(
            (&self.input, &other.input),
            (Input::Text(_), Input::Text(_)) | (Input::Tokens(_), Input::Tokens(_))
        ) && (Arc::ptr_eq(&self.params.0, &other.params.0) || self.params.0 == other.params.0)
    }
}

#[derive(Serialize)]
struct Body<'a> {
    #[serde(flatten)]
    fields: &'a Map<String, Value>,
    #[serde(flatten)]
    input: Inputs<'a>,
    stream: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Inputs<'a> {
    Prompt(Prompt<'a>),
    Messages(&'a RawValue),
}

#[derive(Serialize)]
#[serde(untagged)]
enum Prompt<'a> {
    One(&'a str),
    OneTokens(&'a [u32]),
    Many(Vec<&'a str>),
    ManyTokens(Vec<&'a [u32]>),
}

/// The body for requests that all join the first, and whether it asks for a stream.
/// A shared call is always streamed so that each world resumes at its own end.
pub(crate) fn body(requests: &[&Request]) -> Result<(Vec<u8>, bool), Error> {
    let first = requests[0];
    let stream = first.params.0.stream || requests.len() > 1;
    let input = match (&first.input, requests.len()) {
        (Input::Chat(messages), _) => Inputs::Messages(messages),
        (Input::Text(text), 1) => Inputs::Prompt(Prompt::One(text)),
        (Input::Tokens(tokens), 1) => Inputs::Prompt(Prompt::OneTokens(tokens)),
        (Input::Text(_), _) => Inputs::Prompt(Prompt::Many(
            requests
                .iter()
                .filter_map(|request| match &request.input {
                    Input::Text(text) => Some(&**text),
                    _ => None,
                })
                .collect(),
        )),
        (Input::Tokens(_), _) => Inputs::Prompt(Prompt::ManyTokens(
            requests
                .iter()
                .filter_map(|request| match &request.input {
                    Input::Tokens(tokens) => Some(&**tokens),
                    _ => None,
                })
                .collect(),
        )),
    };
    let body = Body {
        fields: &first.params.0.fields,
        input,
        stream,
    };
    let bytes =
        serde_json::to_vec(&body).map_err(|error| Error::Request(error.to_string().into()))?;
    Ok((bytes, stream))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sent(requests: &[&Request]) -> Value {
        serde_json::from_slice(&body(requests).unwrap().0).unwrap()
    }

    #[test]
    fn bodies_follow_the_openai_shapes() {
        let params = Params::new(json!({"model": "m", "max_tokens": 3})).unwrap();
        let (a, b) = (Request::text(&params, "a"), Request::text(&params, "b"));
        assert_eq!(
            sent(&[&a]),
            json!({"model": "m", "max_tokens": 3, "prompt": "a", "stream": false})
        );
        assert_eq!(
            sent(&[&a, &b]),
            json!({"model": "m", "max_tokens": 3, "prompt": ["a", "b"], "stream": true})
        );
        let (c, d) = (
            Request::tokens(&params, vec![1, 2]),
            Request::tokens(&params, vec![3]),
        );
        assert_eq!(sent(&[&c])["prompt"], json!([1, 2]));
        assert_eq!(sent(&[&c, &d])["prompt"], json!([[1, 2], [3]]));
        let messages = json!([{"role": "user", "content": "hi"}]);
        let chat = Request::chat(&params, &messages).unwrap();
        assert_eq!(sent(&[&chat])["messages"], messages);
    }

    #[test]
    fn only_equal_parameters_and_kinds_share_a_call() {
        let new = |tokens| Params::new(json!({"max_tokens": tokens})).unwrap();
        let text = Request::text(&new(1), "a");
        assert!(text.joins(&Request::text(&new(1), "b")));
        assert!(!text.joins(&Request::text(&new(2), "b")));
        assert!(!text.joins(&Request::tokens(&new(1), vec![1])));
        let chat = Request::chat(&new(1), &json!([])).unwrap();
        assert!(!chat.joins(&chat));
    }

    #[test]
    fn refuses_fields_the_bridge_controls() {
        for name in RESERVED {
            assert!(Params::new(json!({name: 1})).is_err());
        }
        assert!(Params::new(json!({"stream": "yes"})).is_err());
        assert!(Params::new(json!([])).is_err());
    }
}
