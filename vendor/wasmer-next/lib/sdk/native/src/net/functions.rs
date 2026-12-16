//! The functions of a policy ([`Policy::on_resolve`](super::Policy::on_resolve),
//! [`Policy::on_connect`](super::Policy::on_connect)): what they are asked and what they
//! say.

use futures::future::BoxFuture;
use std::{fmt, net::IpAddr, sync::Arc};

/// How a guest reaches an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Transport {
    Tcp,
    Udp,
}

impl Transport {
    /// `tcp` or `udp`, as a pattern spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }
}

/// A DNS question that a policy's lists did not decide.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Question {
    /// The name asked about, in lower case and without the trailing dot. For a question
    /// about the name of an address (`PTR`) it is the address's reverse name, such as
    /// `4.3.2.1.in-addr.arpa`.
    pub name: String,
}

/// A TCP connection or a UDP flow that a policy's lists did not decide. A UDP flow is what
/// one socket sends to one address and port.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Connection {
    pub transport: Transport,
    /// The address the guest connects or sends to.
    pub address: IpAddr,
    pub port: u16,
    /// The host name the connection is for, when the policy knows it: one this policy
    /// answered with `address`. On a sniffed port it is the one the guest wrote, when
    /// that is one of them ([`Policy::sniff`](super::Policy::sniff)).
    pub name: Option<String>,
    /// How `name` is known. `None` when it is not.
    pub name_source: Option<NameSource>,
}

impl Connection {
    /// A connection to `address` and `port` that no name is known for.
    #[must_use]
    pub fn new(transport: Transport, address: IpAddr, port: u16) -> Self {
        Self {
            transport,
            address,
            port,
            name: None,
            name_source: None,
        }
    }
}

/// How a policy knows the host name a [`Connection`] is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NameSource {
    /// The guest wrote the name as the server name (SNI) of the TLS `ClientHello` it
    /// opened the connection with, on a port the policy sniffs
    /// ([`Policy::sniff`](super::Policy::sniff)).
    Tls,
    /// The guest wrote the name as the `Host` of the HTTP request it opened the
    /// connection with, on a port the policy sniffs.
    Http,
    /// The guest was given the connection's address as an answer for the name, by a DNS
    /// question that went through this policy. When several names were answered with
    /// one address, it is the one asked last.
    Dns,
}

impl NameSource {
    /// `tls`, `http` or `dns`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tls => "tls",
            Self::Http => "http",
            Self::Dns => "dns",
        }
    }
}

/// What the first bytes a guest sends on a port are read as, for the host name its
/// connection is for ([`Policy::sniff`](super::Policy::sniff)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Sniff {
    /// A TLS `ClientHello`, which names its server (SNI).
    Tls,
    /// An HTTP/1 request, which names its `Host`.
    Http,
}

impl Sniff {
    /// `tls` or `http`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tls => "tls",
            Self::Http => "http",
        }
    }
}

/// What a policy's function says about a [`Question`]. `true` is [`Self::Pass`] and `false`
/// is [`Self::Refuse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveVerdict {
    /// The network under the policy resolves the name.
    Pass,
    /// The guest is answered `REFUSED`.
    Refuse,
    /// These addresses are the name's, possibly none, and the network under the policy is
    /// not asked for them. Its other records (`MX`, `TXT` and so on) are still the
    /// network's.
    Answer(Vec<IpAddr>),
}

impl From<bool> for ResolveVerdict {
    fn from(pass: bool) -> Self {
        if pass { Self::Pass } else { Self::Refuse }
    }
}

impl From<Vec<IpAddr>> for ResolveVerdict {
    fn from(addresses: Vec<IpAddr>) -> Self {
        Self::Answer(addresses)
    }
}

impl From<IpAddr> for ResolveVerdict {
    fn from(address: IpAddr) -> Self {
        Self::Answer(vec![address])
    }
}

/// What a policy's function says about a [`Connection`]. `true` is [`Self::Pass`] and
/// `false` is [`Self::Refuse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectVerdict {
    /// The network under the policy makes the connection.
    Pass,
    /// The guest's call fails with `EPERM`.
    Refuse,
    /// The connection is made to `host` and `port` instead, and the guest is not told. A
    /// part left out is the guest's own. `host` is an address or a name, which the
    /// network under the policy resolves; a host it cannot read refuses the connection.
    /// The functions are not asked about where it goes, but `deny` and the sandbox's own
    /// rules (`Sandbox::network_rules`) are: where they refuse it, the connection is
    /// refused. Of a name's addresses, the first they admit is used, IPv4 first.
    To {
        host: Option<String>,
        port: Option<u16>,
    },
}

impl ConnectVerdict {
    /// The connection goes to `host` and `port` instead.
    #[must_use]
    pub fn to(host: impl Into<String>, port: u16) -> Self {
        Self::To {
            host: Some(host.into()),
            port: Some(port),
        }
    }

    /// The connection goes to `host` instead, on the port the guest asked for.
    #[must_use]
    pub fn host(host: impl Into<String>) -> Self {
        Self::To {
            host: Some(host.into()),
            port: None,
        }
    }

    /// The connection goes to `port` of the address the guest asked for.
    #[must_use]
    pub fn port(port: u16) -> Self {
        Self::To {
            host: None,
            port: Some(port),
        }
    }
}

impl From<bool> for ConnectVerdict {
    fn from(pass: bool) -> Self {
        if pass { Self::Pass } else { Self::Refuse }
    }
}

/// A policy's function, asked about `Q` for a `V`.
pub(crate) enum Ask<Q, V> {
    /// Answers at once, on the thread that asks.
    Now(Arc<dyn Fn(&Q) -> V + Send + Sync>),
    /// Answers when its future does.
    Later(Arc<dyn Fn(Q) -> BoxFuture<'static, V> + Send + Sync>),
}

impl<Q, V> Clone for Ask<Q, V> {
    fn clone(&self) -> Self {
        match self {
            Self::Now(function) => Self::Now(function.clone()),
            Self::Later(function) => Self::Later(function.clone()),
        }
    }
}

impl<Q, V> fmt::Debug for Ask<Q, V> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Now(_) => "Ask::Now",
            Self::Later(_) => "Ask::Later",
        })
    }
}
