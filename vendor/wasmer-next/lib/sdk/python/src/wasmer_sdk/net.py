"""Networks for sandboxes.

A network is a description built by chaining functions. An exit says where
traffic leaves: ``host()`` or ``offline()``. A layer wraps a network:
``policy(inner, allow=..., deny=..., resolve=..., connect=...)`` decides what
reaches it, with lists and with functions for what the lists leave open, and
``routes(inner, {...})`` answers the HTTP requests of the names it is given.
The description holds no sockets; a sandbox builds its network from it when it
is created, and its commands share that network.

    from wasmer_sdk import Response
    from wasmer_sdk.net import host, policy, routes

    network = routes(
        policy(host(), allow=["pypi.org:443"], deny=["private"]),
        {
            "deb.debian.org": "https://mirror.example/debian",
            "api.local": lambda request: Response.json({"ok": True}),
        },
    )
    sandbox = await wasmer.sandboxes.create(network=network)
"""

from __future__ import annotations

import json as _json
import math as _math
from dataclasses import dataclass, field
from typing import (
    Any,
    Awaitable,
    Callable,
    Iterable,
    Literal,
    Mapping,
    Optional,
    Sequence,
    Tuple,
    Union,
)

__all__ = [
    "Connect",
    "Connection",
    "Handler",
    "Network",
    "Question",
    "Request",
    "Resolve",
    "Response",
    "host",
    "offline",
    "policy",
    "routes",
]


@dataclass(frozen=True)
class Network:
    """A description of a network. Only the functions of this module make one."""

    _exit: str
    # The layers around the exit, innermost first. A layer is `("policy",
    # (allow, deny, resolve, connect, timeout, sniff))`, where `allow` is `None`
    # for everything, and so is a function or a timeout that was not given;
    # `sniff` is `None` for the usual ports or pairs of a port and `"tls"` or
    # `"http"`. Or it is
    # `("routes", ((host, target), ...))`, where a target is a URL or a
    # function.
    _layers: Tuple[Tuple[str, tuple], ...] = ()


@dataclass(frozen=True)
class Request:
    """A guest's HTTP request to a routed name.

    ``url`` is ``http://HOST/path?query`` with the name the guest connected
    to. ``headers`` has lower-case names, and the values of a name the guest
    sent more than once joined by ``", "``. ``body`` is the whole body.
    """

    method: str
    url: str
    headers: Mapping[str, str] = field(default_factory=dict)
    body: bytes = b""

    def text(self) -> str:
        """The body as text."""
        return self.body.decode("utf-8", "replace")

    def json(self) -> Any:
        """The body read as JSON."""
        return _json.loads(self.body)


class Response:
    """The answer to a guest's request.

    ``body`` is bytes, or a string, which is sent as UTF-8 text. ``headers``
    is a mapping, or a list of ``(name, value)`` pairs to give a name more
    than once. The SDK frames the body: it sets ``content-length``.

    ``sandbox.fetch`` returns one for what a guest's server answered: its
    ``status``, its ``headers`` as pairs with lower-case names, one for each
    value of a name, and its whole ``body``.
    """

    __slots__ = ("status", "headers", "body")

    def __init__(
        self,
        body: Union[bytes, bytearray, memoryview, str, None] = None,
        *,
        status: int = 200,
        headers: Union[Mapping[str, str], Iterable[Tuple[str, str]], None] = None,
    ) -> None:
        if isinstance(status, bool) or not isinstance(status, int):
            raise TypeError("`status` is an integer, as in `status=404`")
        if not 200 <= status <= 599:
            raise ValueError("`status` is an HTTP status from 200 to 599")
        if isinstance(headers, Mapping):
            headers = headers.items()
        pairs = tuple((name, value) for name, value in headers or ())
        if not all(isinstance(part, str) for pair in pairs for part in pair):
            raise TypeError("a header's name and value are strings")
        if isinstance(body, str):
            body = body.encode()
            if not any(name.lower() == "content-type" for name, _ in pairs):
                pairs += (("content-type", "text/plain; charset=utf-8"),)
        elif body is None:
            body = b""
        elif isinstance(body, (bytes, bytearray, memoryview)):
            body = bytes(body)
        else:
            raise TypeError("`body` is bytes or a string")
        self.status = status
        self.headers = pairs
        self.body = body

    @classmethod
    def json(
        cls,
        data: Any,
        *,
        status: int = 200,
        headers: Union[Mapping[str, str], Iterable[Tuple[str, str]], None] = None,
    ) -> "Response":
        """A response whose body is ``data`` as JSON."""
        if isinstance(headers, Mapping):
            headers = headers.items()
        pairs = tuple(headers or ())
        if not any(pair[0].lower() == "content-type" for pair in pairs):
            pairs += (("content-type", "application/json"),)
        return cls(_json.dumps(data).encode(), status=status, headers=pairs)

    def __repr__(self) -> str:
        return f"Response(status={self.status}, headers={self.headers!r}, body={self.body!r})"


Handler = Callable[[Request], Union[Response, Awaitable[Response]]]
"""A function that answers a route: plain, or ``async def``."""


@dataclass(frozen=True)
class Question:
    """A guest's DNS question that a policy's lists did not decide.

    ``name`` is in lower case and has no trailing dot.
    """

    name: str


@dataclass(frozen=True)
class Connection:
    """A guest's TCP connection or UDP flow that a policy's lists did not decide.

    A UDP flow is what one socket sends to one address and port. ``transport``
    is ``"tcp"`` or ``"udp"``, and ``address`` is the IP address the guest
    connects or sends to. ``name`` is the host name the connection is for when
    the policy knows it, and ``name_source`` says how: ``"tls"`` or ``"http"``
    when the guest wrote the name first thing on a sniffed port (see ``sniff``
    of ``policy``), and ``"dns"`` when the guest was answered with ``address``
    for that name through this policy. When several names were answered with
    one address, it is the one asked last.
    """

    transport: str
    address: str
    port: int
    name: Optional[str] = None
    name_source: Optional[str] = None


_ResolveWord = Union[bool, None, Sequence[str]]
Resolve = Callable[[Question], Union[_ResolveWord, Awaitable[_ResolveWord]]]
"""A function that decides a DNS question: plain, or ``async def``."""

_ConnectWord = Union[bool, None, Mapping[str, Union[str, int]]]
Connect = Callable[[Connection], Union[_ConnectWord, Awaitable[_ConnectWord]]]
"""A function that decides a connection: plain, or ``async def``."""


def host() -> Network:
    """The host's sockets and resolver.

    Guest listeners stay private to the sandbox unless they are published:
    see ``publish`` and ``auto_publish`` of ``wasmer.sandboxes.create``.
    """
    return Network("host")


def offline() -> Network:
    """No exit: the sandbox's commands share loopback, and nothing leaves."""
    return Network("offline")


def policy(
    inner: Network,
    *,
    allow: Optional[Iterable[str]] = None,
    deny: Iterable[str] = (),
    resolve: Optional[Resolve] = None,
    connect: Optional[Connect] = None,
    timeout: Optional[float] = None,
    sniff: Union[Mapping[int, str], Literal[False], None] = None,
) -> Network:
    """Wrap ``inner`` in lists that admit or refuse names and addresses, and
    in functions that decide what the lists leave open.

    A pattern is ``[transport://]target[:ports]``. The transport is ``tcp`` or
    ``udp``, both when left out. The target is a name, ``*.name``, ``*``, an
    IP address, a CIDR block, ``[ipv6]``, or one of the sets ``private``,
    ``loopback`` and ``link-local``. The ports are one port or ``first-last``,
    all when left out.

    ``private`` is 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and fc00::/7
    only. It does not cover the host's loopback, which a guest reaches at the
    gateway address 10.0.2.2, link-local addresses (``169.254.169.254``, the
    cloud metadata address) or 100.64.0.0/10: deny ``private``, ``loopback``
    and ``link-local`` together to keep a guest off all but the last.

    ``deny`` is checked first. With an ``allow`` list, what it does not match
    is refused; with none, what ``deny`` does not match goes through. A name
    pattern admits the DNS question for the name and connections to the
    addresses it was answered with. An address pattern admits connections to
    those addresses however the guest learned them.

    A refused connection fails with ``EPERM`` in the guest, and a refused name
    is answered ``REFUSED``. A pattern that cannot be read fails
    ``wasmer.sandboxes.create``.

    ``resolve`` is asked about each DNS question the lists did not decide,
    with a ``Question``, and ``connect`` about each TCP connection and UDP
    flow, with a ``Connection``:

        policy(host(), connect=lambda c: c.transport == "tcp" and c.port == 443)

    ====================  ==========================  ==========================
    A function returns    ``resolve``                 ``connect``
    ====================  ==========================  ==========================
    ``True`` or ``None``  ``inner`` resolves the      ``inner`` makes the
                          name                        connection
    ``False``             the question is refused     the connection is refused
    a value               a list of IP addresses,     ``{"host": ..., "port":
                          which are the answer        ...}``: connect there
                                                      instead
    ====================  ==========================  ==========================

    A function decides only what the lists left open: what ``deny`` matches is
    refused and what ``allow`` matches goes through without calling it. With a
    function, what the lists do not match is the function's to decide, also
    under an ``allow`` list. A name that ``resolve`` lets through under an
    ``allow`` list admits connections to the addresses it was answered with,
    unless there is a ``connect`` function to ask.

    Where ``connect`` sends a connection, the guest is not told, and the
    functions are not asked again, but ``deny`` still holds: where it refuses
    the new destination, the connection is refused. ``host`` is an IP address
    or a name, which ``inner`` resolves (the first of its addresses ``deny``
    leaves, IPv4 first), and a part left out stays the guest's. The addresses ``resolve`` answers with hold for 60 seconds, and
    the name's other records are still ``inner``'s.

    A function may be plain or ``async def``. It runs on the event loop the
    sandbox was created on, so a plain function that blocks holds that loop.
    While it decides, a question waits for its answer, a TCP connection is
    connecting, and a UDP flow holds up to 16 datagrams. A function that
    raises, returns something else, or takes longer than ``timeout`` seconds
    (10 when not given) refuses, and so does the sandbox closing first; what
    it raised is logged to the ``wasmer_sdk.net`` logger, and an ``async def``
    that is no longer waited for is cancelled.

    A question about the name of an address (``PTR``) is asked of ``resolve``
    with the address's reverse name, such as ``4.3.2.1.in-addr.arpa``. A
    policy waits for 4096 calls of its functions at a time: a question past
    that is answered ``SERVFAIL``, and a connection or datagram fails with
    ``ENOBUFS``.

    ``sniff`` names the ports whose TCP connections ``connect`` is asked about
    with the host name the guest writes first, and what those first bytes are
    read as: ``{443: "tls", 80: "http"}`` when not given, and ``False`` for
    none. ``"tls"`` reads the server name of a TLS hello and ``"http"`` the
    ``Host`` of an HTTP/1 request. Without a ``connect`` function nothing is
    sniffed. A connection to such a port that the lists leave open is open for
    the guest at once, and decided when the guest has named a host, has sent
    something that names none, or has sent nothing for five seconds:

    - The lists have already decided, by the address, when the guest
      connected. The name the guest wrote does not change what they say.
    - ``connect`` is told the written name as ``Connection.name``, with
      ``"tls"`` or ``"http"`` as ``name_source``, only when this policy
      answered that name with ``Connection.address``: it picks which of the
      address's names the connection is for, as behind a CDN. Any other
      written name is not told and not resolved, and ``connect`` is told the
      name the address was answered for, if any.
    - The connection goes to ``Connection.address``, or where ``connect``
      sends it, as on any other port.
    - A refusal resets the connection, which was open by then, where the
      guest's ``connect`` fails with ``EPERM`` on other ports.

    Only a connection's first bytes are read: the requests that follow on it
    are not. A request for a proxy, whose target is a URL, names no host, and
    neither does one with two ``Host`` headers.
    """
    if not isinstance(inner, Network):
        raise TypeError("`policy` wraps a network, as in `policy(host(), allow=[...])`")
    for name, function in (("resolve", resolve), ("connect", connect)):
        if function is not None and not callable(function):
            raise TypeError(f"`{name}` is a function, as in `{name}=lambda asked: True`")
    if timeout is not None:
        if isinstance(timeout, bool) or not isinstance(timeout, (int, float)):
            raise TypeError("`timeout` is a number of seconds, as in `timeout=2.5`")
        if not _math.isfinite(timeout) or timeout <= 0:
            raise ValueError("`timeout` is a number of seconds above zero")
    layer = (
        None if allow is None else _patterns("allow", allow),
        _patterns("deny", deny),
        resolve,
        connect,
        timeout,
        _sniffed(sniff),
    )
    return Network(inner._exit, inner._layers + (("policy", layer),))


def _sniffed(
    sniff: Union[Mapping[int, str], Literal[False], None],
) -> Optional[Tuple[Tuple[int, str], ...]]:
    how = '`sniff` maps ports to "tls" or "http", as in `sniff={8443: "tls"}`, or is False'
    if sniff is None:
        return None
    if sniff is False:
        return ()
    if not isinstance(sniff, Mapping):
        raise TypeError(how)
    for port, protocol in sniff.items():
        if isinstance(port, bool) or not isinstance(port, int) or not isinstance(protocol, str):
            raise TypeError(how)
        if not 1 <= port <= 65535:
            raise ValueError(f"`sniff` names a port between 1 and 65535, not {port}")
        if protocol not in ("tls", "http"):
            raise ValueError(f'{how}: {protocol!r} is neither')
    return tuple(sniff.items())


def routes(inner: Network, map: Mapping[str, Union[str, Handler]]) -> Network:
    """Wrap ``inner`` in names whose HTTP requests are answered from the host.

    A key is a host name, or ``*.name`` for the names under it, with ``:port``
    when the route is not for port 80. The route that spells out most of the
    name wins. Routes right around routes join them into one map, where a key
    given again replaces the earlier one.

    A string forwards the request: ``http://HOST/path?q`` becomes
    ``BASE/path?q``, sent by the SDK from the host with the method, the body
    and the headers that are not about one connection. Bodies stream both
    ways, and no Python runs. A request whose path would leave ``BASE``
    (``/../x``) is answered ``400`` and not sent.

    A function gets a ``Request`` and returns a ``Response``. It may be plain
    or ``async def``, and it runs on the event loop the sandbox was created
    on, so a plain function that blocks holds that loop. The request's body is
    read whole first, up to 64 MiB, past which the guest is answered ``413``.
    The bodies of the requests being answered together are held up to 256 MiB,
    past which a request is answered ``503``.
    A function that raises answers ``500`` and is logged to the
    ``wasmer_sdk.net`` logger. When the guest closes its connection or the
    sandbox closes before the answer, an ``async def`` is cancelled.

    A routed name resolves, for the guest, to an address only its sandbox
    sees. A connection to it on a port without a route goes on to ``inner``
    under the real name, so ``https://deb.debian.org`` still reaches Debian
    when ``http://deb.debian.org`` is routed. A policy around ``routes``
    decides that connection by the name's real address.

    A forward, and what a function fetches, leave from the host and not
    through ``inner``: no policy sees where they go. A route is an opening
    written on purpose, and a policy around ``routes`` must admit the routed
    name for the guest to reach it.

    A key or a URL that cannot be read fails ``wasmer.sandboxes.create``.
    """
    if not isinstance(inner, Network):
        raise TypeError("`routes` wraps a network, as in `routes(host(), {...})`")
    if not isinstance(map, Mapping):
        raise TypeError(
            "`routes` takes a map of hosts, as in `routes(host(), {'api.local': answer})`"
        )
    entries = []
    for key, target in map.items():
        if not isinstance(key, str):
            raise TypeError("a route's key is a host name, as in 'api.local'")
        if not isinstance(target, str) and not callable(target):
            raise TypeError(f"the route for `{key}` is a URL or a function")
        entries.append((key, target))
    return Network(inner._exit, inner._layers + (("routes", tuple(entries)),))


def _patterns(name: str, patterns: Iterable[str]) -> Tuple[str, ...]:
    # A string is an iterable of its characters, which is never what was meant.
    if isinstance(patterns, (str, bytes)):
        raise TypeError(f"`{name}` is a list of patterns, as in `{name}=[{patterns!r}]`")
    patterns = tuple(patterns)
    if not all(isinstance(pattern, str) for pattern in patterns):
        raise TypeError(f"`{name}` is a list of strings")
    return patterns
