//! The host name a connection's first bytes are for: the server name of a TLS
//! `ClientHello`, or the `Host` of an HTTP/1 request. Both are what the guest wrote.

use crate::net::normalize_name;

/// What the bytes a guest has sent so far say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Sniffed {
    /// Not enough yet to tell.
    More,
    Name(String),
    /// They name no host, and whatever follows will not change that.
    Nothing,
}

/// Reads the name from a connection's first bytes as they come. A guest may send them a
/// byte at a time, so the bytes are not read again from their start each time: a look is
/// skipped until there are enough of them to say more.
pub(super) struct Sniffer {
    http: bool,
    /// How many bytes the next look needs at least.
    needs: usize,
}

impl Sniffer {
    pub(super) fn tls() -> Self {
        Self {
            http: false,
            needs: 1,
        }
    }

    pub(super) fn http() -> Self {
        Self {
            http: true,
            needs: 1,
        }
    }

    /// What `bytes` say, all the guest has sent so far.
    pub(super) fn look(&mut self, bytes: &[u8]) -> Sniffed {
        if bytes.len() < self.needs {
            return Sniffed::More;
        }
        if self.http {
            // A head is read once it has ended, and its end is looked for in what is new:
            // an empty line, after a line that ends with or without a carriage return.
            let new = &bytes[self.needs.saturating_sub(3)..];
            let ended = new.windows(2).any(|two| two == b"\n\n")
                || new.windows(3).any(|three| three == b"\n\r\n");
            self.needs = bytes.len() + 1;
            if !ended {
                // What is no request is known from how it begins.
                return match http(&bytes[..bytes.len().min(BEGINNING)]) {
                    Sniffed::Nothing => Sniffed::Nothing,
                    _ => Sniffed::More,
                };
            }
            return http(bytes);
        }
        let (sniffed, needs) = tls_with_need(bytes);
        self.needs = needs;
        sniffed
    }
}

/// How much of what is no HTTP request is looked at to know that.
const BEGINNING: usize = 16;

/// A TLS record's content type for the handshake, and the handshake's type for a
/// `ClientHello`.
const HANDSHAKE: u8 = 22;
const CLIENT_HELLO: u8 = 1;

/// The most a TLS record carries.
const RECORD: usize = 1 << 14;

/// The extension that carries the server's name, and the kind of name a host name is.
const SERVER_NAME: u16 = 0;
const HOST_NAME: u8 = 0;

/// What [`tls_with_need`] says of `bytes`.
#[cfg(test)]
fn tls(bytes: &[u8]) -> Sniffed {
    tls_with_need(bytes).0
}

/// The server name (SNI) of the `ClientHello` that `bytes` begin with, and how many bytes
/// there must be for a look at them to say more than this one did.
fn tls_with_need(bytes: &[u8]) -> (Sniffed, usize) {
    // The hello may come in several records: their payloads are one message.
    let mut message = Vec::new();
    let mut at = 0;
    loop {
        let records = &bytes[at..];
        let Some((&kind, head)) = records.split_first() else {
            return (Sniffed::More, at + 1);
        };
        if kind != HANDSHAKE {
            return (Sniffed::Nothing, 0);
        }
        let Some(&[major, _, high, low]) = head.first_chunk() else {
            // A version that is not TLS's is known as soon as it is there.
            return match head.first() {
                Some(&major) if major != 3 => (Sniffed::Nothing, 0),
                _ => (Sniffed::More, at + 5),
            };
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        if major != 3 || length == 0 || length > RECORD {
            return (Sniffed::Nothing, 0);
        }
        let payload = &head[4..];
        if payload.len() < length {
            // What the record has so far may already say that it is no hello.
            message.extend_from_slice(payload);
            return match hello(&message) {
                Sniffed::Nothing => (Sniffed::Nothing, 0),
                _ => (Sniffed::More, at + 5 + length),
            };
        }
        message.extend_from_slice(&payload[..length]);
        match hello(&message) {
            Sniffed::More => at += 5 + length,
            said => return (said, 0),
        }
    }
}

/// The server name of a `ClientHello` handshake message, which may not be whole yet.
fn hello(message: &[u8]) -> Sniffed {
    let Some(&[kind, a, b, c]) = message.first_chunk() else {
        return match message.first() {
            Some(&kind) if kind != CLIENT_HELLO => Sniffed::Nothing,
            _ => Sniffed::More,
        };
    };
    if kind != CLIENT_HELLO {
        return Sniffed::Nothing;
    }
    let length = usize::from(a) << 16 | usize::from(b) << 8 | usize::from(c);
    let Some(body) = message[4..].get(..length) else {
        return Sniffed::More;
    };
    server_name(body).map_or(Sniffed::Nothing, Sniffed::Name)
}

/// Takes a field with a length before it, of `width` bytes, off the front of `bytes`.
fn field<'a>(bytes: &mut &'a [u8], width: usize) -> Option<&'a [u8]> {
    let (length, rest) = bytes.split_at_checked(width)?;
    let length = length
        .iter()
        .fold(0usize, |length, &byte| length << 8 | usize::from(byte));
    let (field, rest) = rest.split_at_checked(length)?;
    *bytes = rest;
    Some(field)
}

/// The server a hello names: its one `server_name` extension's one name, a host name,
/// as a hello has them (RFC 6066). Servers differ on what they make of a hello with
/// more, so such a hello names nothing.
fn server_name(mut body: &[u8]) -> Option<String> {
    // The version and the random.
    body = body.get(34..)?;
    let _session = field(&mut body, 1)?;
    let _cipher_suites = field(&mut body, 2)?;
    let _compression = field(&mut body, 1)?;
    let mut extensions = field(&mut body, 2)?;
    let mut named = None;
    while !extensions.is_empty() {
        let (kind, rest) = extensions.split_first_chunk()?;
        extensions = rest;
        let mut extension = field(&mut extensions, 2)?;
        if u16::from_be_bytes(*kind) != SERVER_NAME {
            continue;
        }
        if named.is_some() {
            return None;
        }
        let mut names = field(&mut extension, 2)?;
        let (&kind, rest) = names.split_first()?;
        names = rest;
        let name = field(&mut names, 2)?;
        if kind != HOST_NAME || !names.is_empty() || !extension.is_empty() {
            return None;
        }
        named = Some(host_name(std::str::from_utf8(name).ok()?)?);
    }
    named
}

/// The most headers a request's head is read with.
const HEADERS: usize = 100;

/// The `Host` of the HTTP/1 request that `bytes` begin with.
///
/// It is the host a server acts on only in a request with one `Host` that asks for a
/// path, or for `*`. A request whose target is a URL or an authority is one for a proxy,
/// which the guest connected to, and a server takes the host from such a target. Servers
/// differ on which of two `Host`s they take. So those name nothing.
pub(super) fn http(bytes: &[u8]) -> Sniffed {
    let mut headers = [httparse::EMPTY_HEADER; HEADERS];
    let mut request = httparse::Request::new(&mut headers);
    match request.parse(bytes) {
        Ok(httparse::Status::Partial) => Sniffed::More,
        Ok(httparse::Status::Complete(_)) => {
            let for_a_path = request
                .path
                .is_some_and(|target| target.starts_with('/') || target == "*");
            let mut hosts = request
                .headers
                .iter()
                .filter(|header| header.name.eq_ignore_ascii_case("host"));
            match (for_a_path, hosts.next(), hosts.next()) {
                (true, Some(host), None) => std::str::from_utf8(host.value)
                    .ok()
                    .and_then(|host| host_name(authority_host(host)))
                    .map_or(Sniffed::Nothing, Sniffed::Name),
                _ => Sniffed::Nothing,
            }
        }
        Err(_) => Sniffed::Nothing,
    }
}

/// The host of `host[:port]`.
fn authority_host(authority: &str) -> &str {
    let authority = authority.trim();
    match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => host,
        _ => authority,
    }
}

/// `name` as the lists compare names, unless it is an address: a connection to an
/// address has no name. A name whose last label is a number is an address to whoever
/// resolves it, in one of the forms `inet_aton` reads, such as `127.1` or `0x7f000001`.
fn host_name(name: &str) -> Option<String> {
    let name = normalize_name(name)?;
    let last = name.rsplit('.').next()?;
    let digits = |digits: &str, digit: fn(&u8) -> bool| digits.bytes().all(|byte| digit(&byte));
    let number = digits(last, u8::is_ascii_digit)
        || last
            .strip_prefix("0x")
            .is_some_and(|hex| digits(hex, u8::is_ascii_hexdigit));
    (!number).then_some(name)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The records of a `ClientHello` for the server `name`.
    pub(in super::super) fn hello(name: &str) -> Vec<u8> {
        records(&named(name), RECORD)
    }

    fn sized(width: usize, bytes: &[u8]) -> Vec<u8> {
        let mut sized = bytes.len().to_be_bytes()[8 - width..].to_vec();
        sized.extend_from_slice(bytes);
        sized
    }

    fn extension(kind: u16, bytes: &[u8]) -> Vec<u8> {
        [&kind.to_be_bytes()[..], &sized(2, bytes)].concat()
    }

    fn server_name_extension(names: &[(u8, &str)]) -> Vec<u8> {
        let names: Vec<u8> = names
            .iter()
            .flat_map(|&(kind, name)| [vec![kind], sized(2, name.as_bytes())].concat())
            .collect();
        extension(SERVER_NAME, &sized(2, &names))
    }

    /// A `ClientHello` handshake message with these extensions.
    fn client_hello(extensions: Option<&[u8]>) -> Vec<u8> {
        let mut body = vec![3, 3];
        body.extend_from_slice(&[7; 32]);
        body.extend(sized(1, &[9; 32]));
        body.extend(sized(2, &[0x13, 0x01, 0x13, 0x02]));
        body.extend(sized(1, &[0]));
        if let Some(extensions) = extensions {
            body.extend(sized(2, extensions));
        }
        [vec![CLIENT_HELLO], sized(3, &body)].concat()
    }

    /// `message` as TLS records of at most `most` bytes each.
    fn records(message: &[u8], most: usize) -> Vec<u8> {
        message
            .chunks(most)
            .flat_map(|chunk| [vec![HANDSHAKE, 3, 1], sized(2, chunk)].concat())
            .collect()
    }

    fn named(name: &str) -> Vec<u8> {
        let extensions = [
            extension(0x002b, &[2, 3, 4]),
            server_name_extension(&[(HOST_NAME, name)]),
            extension(0x0010, &[0, 3, 2, b'h', b'2']),
        ]
        .concat();
        client_hello(Some(&extensions))
    }

    #[test]
    fn a_client_hello_names_its_server() {
        let hello = records(&named("Example.ORG"), RECORD);
        assert_eq!(tls(&hello), Sniffed::Name("example.org".into()));
        // What follows the hello is not looked at.
        let more = [hello.clone(), vec![0xff; 64]].concat();
        assert_eq!(tls(&more), Sniffed::Name("example.org".into()));
        // Every shorter beginning needs more, and none is taken for another name.
        for length in 0..hello.len() {
            assert_eq!(tls(&hello[..length]), Sniffed::More, "{length}");
        }
    }

    #[test]
    fn a_client_hello_in_several_records_is_one_message() {
        let message = named("split.example.org");
        for most in [1, 3, 5, 40, message.len() - 1] {
            let hello = records(&message, most);
            assert_eq!(
                tls(&hello),
                Sniffed::Name("split.example.org".into()),
                "{most}"
            );
            for length in 0..hello.len() {
                assert_eq!(tls(&hello[..length]), Sniffed::More, "{most}: {length}");
            }
        }
    }

    #[test]
    fn a_client_hello_without_a_host_name_names_nothing() {
        let hellos = [
            client_hello(None),
            client_hello(Some(&[])),
            client_hello(Some(&extension(0x002b, &[2, 3, 4]))),
            // A name of another kind, an address, and what is no name.
            client_hello(Some(&server_name_extension(&[(1, "example.org")]))),
            named("192.0.2.1"),
            named("192.0.2.1."),
            named("127.1"),
            named("0x7f000001"),
            named("2130706433"),
            named("exa mple.org"),
            named(""),
            // An extension that says it is longer than the hello.
            client_hello(Some(&[0, 0, 0, 200, 0, 0])),
            // Two names, of one kind or of two, and the extension twice: servers differ
            // on which they take.
            client_hello(Some(&server_name_extension(&[
                (HOST_NAME, "first.test"),
                (HOST_NAME, "second.test"),
            ]))),
            client_hello(Some(&server_name_extension(&[
                (HOST_NAME, "first.test"),
                (1, "second.test"),
            ]))),
            client_hello(Some(
                &[
                    server_name_extension(&[(HOST_NAME, "first.test")]),
                    server_name_extension(&[(HOST_NAME, "second.test")]),
                ]
                .concat(),
            )),
        ];
        for hello in hellos {
            assert_eq!(tls(&records(&hello, RECORD)), Sniffed::Nothing, "{hello:?}");
        }
    }

    #[test]
    fn what_is_no_client_hello_is_known_at_once() {
        let nothing: [&[u8]; 8] = [
            b"G",
            b"GET / HTTP/1.1\r\n\r\n",
            // A record that is not a handshake's, and versions that are not TLS's.
            &[23, 3, 3, 0, 1, 0],
            &[HANDSHAKE, 2],
            &[HANDSHAKE, 4, 0, 0, 1],
            // A record without a payload, and one longer than a record is.
            &[HANDSHAKE, 3, 1, 0, 0],
            &[HANDSHAKE, 3, 1, 0x40, 1],
            // A handshake message that is no hello.
            &[HANDSHAKE, 3, 1, 0, 4, 2, 0, 0, 0],
        ];
        for bytes in nothing {
            assert_eq!(tls(bytes), Sniffed::Nothing, "{bytes:?}");
        }
        // A handshake record after the hello's that is not a handshake's.
        let message = named("split.example.org");
        let mut hello = records(&message[..10], RECORD);
        hello.extend_from_slice(&[23, 3, 3, 0, 1, 0]);
        assert_eq!(tls(&hello), Sniffed::Nothing);
    }

    #[test]
    fn a_request_names_its_host() {
        let named = |host: &str| {
            http(format!("GET /x HTTP/1.1\r\nAccept: */*\r\nhOsT: {host}\r\n\r\nbody").as_bytes())
        };
        assert_eq!(named("Example.ORG"), Sniffed::Name("example.org".into()));
        assert_eq!(
            named("example.org:8080"),
            Sniffed::Name("example.org".into())
        );
        assert_eq!(named(" example.org. "), Sniffed::Name("example.org".into()));
        for none in [
            "192.0.2.1",
            "192.0.2.1:80",
            "192.0.2.1.",
            "127.1",
            "0x7F000001",
            "[2001:db8::1]",
            "[2001:db8::1]:80",
            "a b",
            "",
        ] {
            assert_eq!(named(none), Sniffed::Nothing, "{none}");
        }
        assert_eq!(http(b"GET / HTTP/1.0\r\n\r\n"), Sniffed::Nothing);
        assert_eq!(
            http(b"OPTIONS * HTTP/1.1\r\nHost: api.test\r\n\r\n"),
            Sniffed::Name("api.test".into())
        );
        // A request for a proxy, whose target says where to: a server takes the host
        // from the target, and the guest connected to the proxy.
        for target in ["http://other.test/x", "other.test:443"] {
            let request = format!("GET {target} HTTP/1.1\r\nHost: api.test\r\n\r\n");
            assert_eq!(http(request.as_bytes()), Sniffed::Nothing, "{target}");
        }
        // Two hosts: servers differ on which they take.
        assert_eq!(
            http(b"GET / HTTP/1.1\r\nHost: api.test\r\nHost: other.test\r\n\r\n"),
            Sniffed::Nothing
        );
        let head = b"POST / HTTP/1.1\r\nHost: api.test\r\n\r\n";
        for length in 0..head.len() {
            assert_eq!(http(&head[..length]), Sniffed::More, "{length}");
        }
        assert_eq!(http(head), Sniffed::Name("api.test".into()));
    }

    #[test]
    fn a_sniffer_looks_again_only_when_there_is_more_to_say() {
        let hello = records(&named("split.example.org"), 40);
        let request = b"POST /a HTTP/1.1\r\nAccept: */*\r\nHost: api.test\r\n\r\nbody";
        let cases: [(bool, &[u8], &str); 2] = [
            (false, &hello, "split.example.org"),
            (true, request, "api.test"),
        ];
        for (http, bytes, name) in cases {
            // A byte at a time, a few at a time, and all at once.
            for step in [1, 7, bytes.len()] {
                let mut sniffer = if http {
                    Sniffer::http()
                } else {
                    Sniffer::tls()
                };
                let mut said = Sniffed::More;
                let mut length = 0;
                while said == Sniffed::More {
                    assert!(length < bytes.len(), "{name}: {step}");
                    length = (length + step).min(bytes.len());
                    said = sniffer.look(&bytes[..length]);
                }
                assert_eq!(said, Sniffed::Name(name.into()), "{step}");
            }
        }
        // A request that ends its lines without a carriage return, or only some of
        // them: read as it comes, a head ends where it does read at once.
        for head in [
            &b"GET / HTTP/1.1\nHost: bare.test\n\n"[..],
            b"GET / HTTP/1.1\nHost: bare.test\n\r\n",
            b"GET / HTTP/1.1\r\nHost: bare.test\n\n",
            b"GET / HTTP/1.1\r\nHost: bare.test\r\n\n",
        ] {
            assert_eq!(super::http(head), Sniffed::Name("bare.test".into()));
            let mut sniffer = Sniffer::http();
            for length in 1..head.len() {
                assert_eq!(sniffer.look(&head[..length]), Sniffed::More, "{length}");
            }
            assert_eq!(sniffer.look(head), Sniffed::Name("bare.test".into()));
        }
        // A look is skipped until there is enough to say more: a record is waited for
        // whole, and a head for more than it had.
        let mut sniffer = Sniffer::tls();
        assert_eq!(sniffer.look(&hello[..6]), Sniffed::More);
        assert_eq!(sniffer.needs, 5 + 40);
        let mut sniffer = Sniffer::http();
        assert_eq!(sniffer.look(&request[..20]), Sniffed::More);
        assert_eq!(sniffer.needs, 21);
        // What is neither is known from its first bytes.
        assert_eq!(Sniffer::tls().look(b"G"), Sniffed::Nothing);
        assert_eq!(Sniffer::http().look(&hello[..3]), Sniffed::Nothing);
        let mut slow = Sniffer::http();
        assert_eq!(slow.look(b"\x16"), Sniffed::Nothing);
    }

    #[test]
    fn what_is_no_request_is_known_at_once() {
        let hello = records(&named("example.org"), RECORD);
        assert_eq!(http(&hello), Sniffed::Nothing);
        assert_eq!(http(b"\x00\x01"), Sniffed::Nothing);
        assert_eq!(http(b"GET / HTTP/3\r\n"), Sniffed::Nothing);
        let many = format!("GET / HTTP/1.1\r\n{}\r\n", "X: y\r\n".repeat(HEADERS + 1));
        assert_eq!(http(many.as_bytes()), Sniffed::Nothing);
    }
}
