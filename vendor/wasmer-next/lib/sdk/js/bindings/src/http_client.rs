//! Registry queries and package downloads through the host's `fetch`.
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use anyhow::{Context as _, anyhow};
use futures::future::BoxFuture;
use http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use js_sys::{Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasmer_package::http::{
    HttpBodyEvent, HttpBodyObserver, HttpClient, HttpRequest, HttpResponse,
};

#[derive(Debug, Default)]
pub(crate) struct FetchClient;

impl HttpClient for FetchClient {
    fn request(&self, request: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
        Box::pin(LocalSend(Box::pin(fetch(request, None))))
    }

    /// Reports each body chunk as `fetch` delivers it.
    fn request_with_body_progress(
        &self,
        request: HttpRequest,
        progress: HttpBodyObserver,
    ) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
        Box::pin(LocalSend(Box::pin(fetch(request, Some(progress)))))
    }
}

/// Aborts the request when the download is dropped, such as when its last
/// subscriber cancels the load.
struct AbortOnDrop(Option<web_sys::AbortController>);
impl AbortOnDrop {
    fn signal(&self) -> Option<web_sys::AbortSignal> {
        self.0.as_ref().map(web_sys::AbortController::signal)
    }
    /// The response is complete; there is nothing left to abort.
    fn disarm(mut self) {
        self.0 = None;
    }
}
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(controller) = self.0.take() {
            controller.abort();
        }
    }
}

/// A `fetch` holds JavaScript values, which belong to the worker that made them.
/// The SDK polls a download where it started it (the client's thread), like the
/// other JavaScript futures the scheduler drives; it never moves one across
/// workers.
struct LocalSend<F>(Pin<Box<F>>);
// SAFETY: see above; the future is created and polled on one worker.
unsafe impl<F> Send for LocalSend<F> {}
impl<F: Future> Future for LocalSend<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(cx)
    }
}

async fn fetch(
    request: HttpRequest,
    progress: Option<HttpBodyObserver>,
) -> anyhow::Result<HttpResponse> {
    let url = match &request.options.cors_proxy {
        Some(proxy) => format!("{}/{}", proxy.trim_end_matches('/'), request.url),
        None => request.url.to_string(),
    };
    let init = web_sys::RequestInit::new();
    init.set_method(request.method.as_str());
    let headers = web_sys::Headers::new().map_err(js_error)?;
    for (name, value) in &request.headers {
        // Left out, `fetch` asks for the codings it decodes. A caller's own list can
        // name one this host's `fetch` does not, such as zstd in Node 22.
        if name == header::ACCEPT_ENCODING {
            continue;
        }
        let value = value.to_str().context("non-ASCII request header")?;
        headers.append(name.as_str(), value).map_err(js_error)?;
    }
    init.set_headers(&headers);
    let abort = AbortOnDrop(Some(web_sys::AbortController::new().map_err(js_error)?));
    init.set_signal(abort.signal().as_ref());
    if let Some(body) = &request.body {
        // A copy: `fetch` cannot read from shared memory.
        init.set_body(&Uint8Array::from(body.as_slice()));
    }
    let request = web_sys::Request::new_with_str_and_init(&url, &init).map_err(js_error)?;
    let fetch: js_sys::Function = Reflect::get(&js_sys::global(), &JsValue::from_str("fetch"))
        .map_err(js_error)?
        .dyn_into()
        .map_err(|_| anyhow!("the JavaScript host has no `fetch`"))?;
    let response: web_sys::Response = JsFuture::from(js_sys::Promise::from(
        fetch
            .call1(&JsValue::UNDEFINED, &request)
            .map_err(js_error)?,
    ))
    .await
    .map_err(js_error)?
    .dyn_into()
    .map_err(|_| anyhow!("`fetch` did not return a Response"))?;

    let mut response_headers = HeaderMap::new();
    if let Some(entries) = js_sys::try_iter(&response.headers()).map_err(js_error)? {
        for entry in entries {
            let pair: js_sys::Array = entry.map_err(js_error)?.into();
            let (Some(name), Some(value)) = (pair.get(0).as_string(), pair.get(1).as_string())
            else {
                continue;
            };
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(&value),
            ) {
                response_headers.append(name, value);
            }
        }
    }
    forget_decoded_coding(&mut response_headers);
    let status = StatusCode::from_u16(response.status())?;
    let body = match (&progress, response.body()) {
        (Some(progress), Some(stream)) => {
            progress(HttpBodyEvent::Head {
                status,
                headers: &response_headers,
                cached: false,
            });
            read_stream(&stream, progress).await?
        }
        _ => {
            let buffer = JsFuture::from(response.array_buffer().map_err(js_error)?)
                .await
                .map_err(js_error)?;
            let body = Uint8Array::new(&buffer).to_vec();
            if let Some(progress) = &progress {
                progress(HttpBodyEvent::Head {
                    status,
                    headers: &response_headers,
                    cached: false,
                });
                progress(HttpBodyEvent::Chunk(&body));
            }
            body
        }
    };
    abort.disarm();
    Ok(HttpResponse {
        body: Some(body),
        redirected: response.redirected(),
        status,
        headers: response_headers,
    })
}

/// The content codings `fetch` decodes a body from, when it knows every coding of the
/// response.
const DECODED_BY_FETCH: [&str; 5] = ["gzip", "x-gzip", "deflate", "br", "zstd"];

/// Removes `Content-Encoding` and `Content-Length` from the headers of a body `fetch`
/// decoded: `fetch` leaves them as they came, true of the encoded body only. With them
/// the package loader decodes the body again or stops at a coding it cannot decode, and
/// a route cuts the body at the encoded length.
/// A coding `fetch` does not know leaves the body encoded, and the headers true.
fn forget_decoded_coding(headers: &mut HeaderMap) {
    let mut codings = headers
        .get_all(header::CONTENT_ENCODING)
        .into_iter()
        .flat_map(|value| value.as_bytes().split(|byte| *byte == b','))
        .map(<[u8]>::trim_ascii)
        .peekable();
    let decoded = codings.peek().is_some()
        && codings.all(|coding| {
            DECODED_BY_FETCH
                .iter()
                .any(|known| coding.eq_ignore_ascii_case(known.as_bytes()))
        });
    if decoded {
        headers.remove(header::CONTENT_ENCODING);
        headers.remove(header::CONTENT_LENGTH);
    }
}

/// Reads a response body chunk by chunk, reporting each one.
async fn read_stream(
    stream: &web_sys::ReadableStream,
    progress: &HttpBodyObserver,
) -> anyhow::Result<Vec<u8>> {
    let reader: web_sys::ReadableStreamDefaultReader = stream
        .get_reader()
        .dyn_into()
        .map_err(|_| anyhow!("the response body has no default reader"))?;
    let mut body = Vec::new();
    loop {
        let chunk = JsFuture::from(reader.read()).await.map_err(js_error)?;
        let done = Reflect::get(&chunk, &JsValue::from_str("done"))
            .map_err(js_error)?
            .as_bool()
            .unwrap_or(true);
        if done {
            return Ok(body);
        }
        let value: Uint8Array = Reflect::get(&chunk, &JsValue::from_str("value"))
            .map_err(js_error)?
            .dyn_into()
            .map_err(|_| anyhow!("the response body produced a non-byte chunk"))?;
        let bytes = value.to_vec();
        progress(HttpBodyEvent::Chunk(&bytes));
        body.extend_from_slice(&bytes);
    }
}

fn js_error(value: JsValue) -> anyhow::Error {
    anyhow!(
        "{}",
        value
            .as_string()
            .or_else(|| js_sys::Error::from(value.clone()).message().as_string())
            .unwrap_or_else(|| format!("{value:?}"))
    )
}
