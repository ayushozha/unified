//! A string route: the guest's request, sent on to the route's URL by the client's HTTP
//! client, from the host.

use crate::{
    Error,
    net::{Body, Request, Response},
};
use futures::StreamExt;
use http::{HeaderMap, HeaderName, StatusCode, Uri, header};
use std::io;
use wasmer_package::http::{HttpClient, HttpRequestOptions, HttpStreamRequest, request_stream};

/// Sends `request` on to `base`: `http://name/path?query` becomes `base/path?query`, with
/// the request's method, its body, and the headers that are not about the guest's own
/// connection. The response comes back the same way, its body as it arrives. `Err` is the
/// status the guest is answered with when there is no response: `400` for a path that
/// leaves the base, `502` for a request that could not be sent.
pub(super) async fn send(
    http: &(dyn HttpClient + Send + Sync),
    base: &url::Url,
    request: Request,
) -> Result<Response, StatusCode> {
    let (parts, body) = request.into_parts();
    let url = target(base, &parts.uri).ok_or(StatusCode::BAD_REQUEST)?;

    let mut headers = parts.headers;
    end_to_end(&mut headers);
    // The name the guest asked for is not the target's, and the go-ahead for a body was
    // between the guest and the route.
    headers.remove(header::HOST);
    headers.remove(header::EXPECT);
    let body = (body.length() != Some(0))
        .then(|| body.map(|chunk| chunk.map_err(anyhow::Error::from)).boxed());
    let request = HttpStreamRequest {
        url,
        method: parts.method,
        headers,
        body,
        options: HttpRequestOptions::default(),
    };
    let answer = request_stream(http, request)
        .await
        .map_err(|_| StatusCode::BAD_GATEWAY)?;

    let body = answer
        .body
        .map(|chunk| chunk.map_err(|error| Error::Io(io::Error::other(error))));
    let mut response = Response::new(Body::from_stream(body));
    *response.status_mut() = answer.status;
    *response.headers_mut() = answer.headers;
    end_to_end(response.headers_mut());
    Ok(response)
}

/// Where a request for `uri` goes under `base`: the base's path, then the request's, with
/// the request's query. `None` when that is not under the base's path: `..` in the
/// request's path, however it is written, would climb out of it, to what the route was
/// not made for.
fn target(base: &url::Url, uri: &Uri) -> Option<url::Url> {
    let under = base.path().trim_end_matches('/');
    let mut url = base.clone();
    // `Url` resolves the `.` and `..` of a path, so the check is of what comes out.
    url.set_path(&format!("{under}{}", uri.path()));
    url.set_query(uri.query());
    let inside = url
        .path()
        .strip_prefix(under)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
    inside.then_some(url)
}

/// Removes the headers that speak of one connection and not of the message (RFC 9110
/// 7.6.1): the ones `Connection` lists, and the ones older software leaves out of it.
fn end_to_end(headers: &mut HeaderMap) {
    let listed: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .into_iter()
        .flat_map(|value| value.as_bytes().split(|byte| *byte == b','))
        .filter_map(|name| HeaderName::from_bytes(name.trim_ascii()).ok())
        .collect();
    let always = [
        header::CONNECTION,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ];
    for name in listed.iter().chain(&always) {
        headers.remove(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    #[test]
    fn headers_about_one_connection_do_not_travel() {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("connection", "keep-alive, X-Hop"),
            ("keep-alive", "timeout=5"),
            ("x-hop", "1"),
            ("transfer-encoding", "chunked"),
            ("te", "trailers"),
            ("upgrade", "websocket"),
            ("accept", "*/*"),
            ("content-length", "3"),
            ("authorization", "Bearer token"),
        ] {
            headers.insert(
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        end_to_end(&mut headers);
        let mut left: Vec<_> = headers.keys().map(HeaderName::as_str).collect();
        left.sort_unstable();
        assert_eq!(left, ["accept", "authorization", "content-length"]);
    }

    #[test]
    fn a_request_stays_under_the_base() {
        let sent = |base: &str, path: &str| {
            let uri: Uri = format!("http://mirror.test{path}").parse().unwrap();
            target(&base.parse().unwrap(), &uri).map(String::from)
        };
        let pool = "https://mirror.example/debian/pool";
        assert_eq!(
            sent(pool, "/main/a.deb?x=1").as_deref(),
            Some("https://mirror.example/debian/pool/main/a.deb?x=1")
        );
        assert_eq!(
            sent("https://mirror.example/debian/", "/").as_deref(),
            Some("https://mirror.example/debian/")
        );
        // Inside the base, `..` is only another way to write a path.
        assert_eq!(
            sent(pool, "/main/../a.deb").as_deref(),
            Some("https://mirror.example/debian/pool/a.deb")
        );
        for out in [
            "/..",
            "/../x",
            "/../../x",
            "/%2e%2e/x",
            "/.%2E/x",
            "/main/../../x",
            "/../poolside/x",
        ] {
            assert_eq!(sent(pool, out), None, "{out}");
        }
        // A base with no path has nothing above it.
        assert_eq!(
            sent("https://mirror.example", "/../x").as_deref(),
            Some("https://mirror.example/x")
        );
    }
}
