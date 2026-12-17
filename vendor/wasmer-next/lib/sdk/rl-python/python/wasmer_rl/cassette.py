"""Durable record of outbound host calls, so a restarted agent never repeats a completed one."""

import fcntl
import hashlib
import ipaddress
import os
import ssl
import struct
from contextlib import closing
from http.client import HTTPConnection, HTTPSConnection
from threading import Lock
from urllib.parse import urlsplit

from .monty import MAX_MESSAGE, _check_timeout

MAGIC = b"WRLCAS1\n"
KEY_HEADER = "Idempotency-Key"
_SIZE = struct.Struct("<I")
_TURN = struct.Struct("<Q")
_HASH = hashlib.sha256().digest_size
_INTENT, _DONE = b"I", b"C"
_MAX_RECORD = 1 + _TURN.size + _HASH + 3 + MAX_MESSAGE


class CassetteError(RuntimeError):
    """The journal cannot safely answer this call. Nothing was sent."""


class OutcomeUnknown(CassetteError):
    """A request without provider idempotency was in flight at a crash. Resolve it on the host."""


def _frame(data):
    return _SIZE.pack(len(data)) + data


def call_key(scope, turn, name, request):
    """Stable digest of one call. The same bytes in the same position give the same key."""
    if type(scope) is not bytes or type(name) is not bytes or type(request) is not bytes:
        raise TypeError("expected bytes")
    if type(turn) is not int or not 0 <= turn < 2**64:
        raise ValueError("invalid turn")
    return hashlib.sha256(_frame(scope) + _TURN.pack(turn) + _frame(name) + _frame(request)).digest()


def _loopback(host):
    if host == "localhost":
        return True
    try:
        return ipaddress.ip_address(host).is_loopback
    except ValueError:
        return False


class HttpOperation:
    """One host-chosen method and URL. The guest supplies only the request body.

    The reply is the three-digit status code followed by the response body. Set
    ``key_header=None`` for a provider that ignores idempotency keys: an interrupted
    call then needs a host decision instead of an automatic resend.
    """

    def __init__(
        self,
        url,
        *,
        method="POST",
        content_type="application/json",
        credential=None,
        kind="bearer",
        key_header=KEY_HEADER,
        timeout=5.0,
        ca_pem=None,
    ):
        if (
            not isinstance(url, str)
            or not url.isascii()
            or any(ord(c) <= 32 or ord(c) == 127 or c in "\\#" for c in url)
        ):
            raise ValueError("expected a fixed HTTP resource")
        parts = urlsplit(url)
        if (
            parts.scheme not in ("https", "http")
            or not parts.hostname
            or parts.username is not None
            or parts.port == 0
            or parts.netloc.endswith(":")
            or (parts.scheme == "http" and not _loopback(parts.hostname))
        ):
            raise ValueError("expected HTTPS, or HTTP to a loopback address")
        if method not in ("GET", "POST", "PUT", "PATCH", "DELETE"):
            raise ValueError("unsupported method")
        if kind not in ("bearer", "api_key") or (credential is not None and not callable(credential)):
            raise ValueError("invalid credential settings")
        if key_header is not None and (
            not isinstance(key_header, str) or not key_header.isascii() or not key_header
        ):
            raise ValueError("invalid key header")
        self._https = parts.scheme == "https"
        self._address = (parts.hostname, parts.port or (443 if self._https else 80))
        self._target = parts.path or "/"
        if parts.query:
            self._target += "?" + parts.query
        self._method = method
        self._type = content_type
        self._credential = credential
        self._kind = kind
        self._timeout = _check_timeout(timeout)
        self._tls = ssl.create_default_context(cadata=ca_pem) if self._https else None
        self.key_header = key_header

    @property
    def keyed(self):
        return self.key_header is not None

    def send(self, body, key):
        if type(body) is not bytes or len(body) > MAX_MESSAGE:
            raise ValueError("invalid request body")
        if self._https:
            conn = HTTPSConnection(*self._address, timeout=self._timeout, context=self._tls)
        else:
            conn = HTTPConnection(*self._address, timeout=self._timeout)
        with closing(conn):
            conn.connect()
            headers = {"Content-Type": self._type, "Content-Length": str(len(body))}
            if self.key_header is not None:
                headers[self.key_header] = key
            secret = None
            if self._credential is not None:
                # Resolve after the peer is verified, as in AuthorizedGet.
                token = self._credential()
                if type(token) is not str or not token or not all(33 <= ord(c) <= 126 for c in token):
                    raise ValueError("invalid credential")
                secret = token.encode("ascii")
                if self._kind == "bearer":
                    headers["Authorization"] = "Bearer " + token
                else:
                    headers["X-API-Key"] = token
            conn.request(self._method, self._target, body=body, headers=headers)
            with conn.getresponse() as response:
                if (
                    response.getheader("Content-Encoding", "identity") != "identity"
                    or (response.length or 0) > MAX_MESSAGE
                ):
                    raise ValueError("unexpected service response")
                raw = response.read(MAX_MESSAGE + 1)
                if len(raw) > MAX_MESSAGE or response.length:
                    raise ValueError("invalid response size")
                status = response.status
        if secret is not None and secret in raw:
            raise ValueError("credential reflected")
        if not 100 <= status <= 999:
            raise ValueError("invalid status")
        return b"%03d" % status + raw


class HttpCassette:
    """An append-only journal for one agent scope, held by one process at a time.

    Records are a length, a SHA-256 and a payload. Opening truncates only an
    incomplete last record and refuses any other damage. Each write is followed by
    fsync, or F_FULLFSYNC on macOS when ``full_sync`` is set.

    With ``wait=True`` a standby process blocks until the current owner exits. The
    kernel releases the lock as soon as that process dies, so a prepared standby
    can take over without a separate failure detector.
    """

    def __init__(self, path, scope, *, full_sync=False, wait=False):
        if type(scope) is not bytes or not scope or len(scope) > 1024:
            raise ValueError("invalid scope")
        self._scope = scope
        self._full = bool(full_sync) and hasattr(fcntl, "F_FULLFSYNC")
        self._lock = Lock()
        self._index = {}
        self._fd = os.open(path, os.O_RDWR | os.O_CREAT | os.O_APPEND | os.O_CLOEXEC, 0o600)
        try:
            try:
                fcntl.flock(self._fd, fcntl.LOCK_EX if wait else fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                raise CassetteError("journal is open in another process") from None
            self._load(path)
        except BaseException:
            os.close(self._fd)
            raise

    def _sync(self):
        if self._full:
            fcntl.fcntl(self._fd, fcntl.F_FULLFSYNC)
        else:
            os.fsync(self._fd)

    def _load(self, path):
        header = MAGIC + _frame(self._scope)
        with open(self._fd, "rb", closefd=False) as journal:
            journal.seek(0)
            data = journal.read()
        if not data:
            os.write(self._fd, header)
            self._sync()
            directory = os.open(os.path.dirname(os.path.abspath(path)), os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
            return
        if not data.startswith(header):
            raise CassetteError("journal belongs to another scope or format")
        offset = len(header)
        while offset < len(data):
            head = offset + _SIZE.size + _HASH
            if head > len(data):
                break
            (size,) = _SIZE.unpack_from(data, offset)
            if size > _MAX_RECORD:
                raise CassetteError("damaged journal")
            payload = data[head : head + size]
            if len(payload) < size:
                break
            if hashlib.sha256(payload).digest() != data[offset + _SIZE.size : head]:
                if head + size == len(data):
                    break
                raise CassetteError("damaged journal")
            self._apply(payload)
            offset = head + size
        if offset < len(data):
            # A crash during the last append. Only the unacknowledged tail is dropped.
            os.ftruncate(self._fd, offset)
            self._sync()

    def _apply(self, payload):
        kind, rest = payload[:1], payload[1:]
        if kind not in (_INTENT, _DONE) or len(rest) < _TURN.size + _HASH:
            raise CassetteError("damaged journal")
        (turn,) = _TURN.unpack_from(rest)
        key = rest[_TURN.size : _TURN.size + _HASH]
        reply = rest[_TURN.size + _HASH :] if kind == _DONE else None
        known = self._index.get(turn)
        if known is not None and (known[0] != key or known[1] is not None):
            raise CassetteError("conflicting journal entries")
        self._index[turn] = (key, reply)

    def _append(self, kind, turn, key, reply=b""):
        payload = kind + _TURN.pack(turn) + key + reply
        record = _SIZE.pack(len(payload)) + hashlib.sha256(payload).digest() + payload
        if os.write(self._fd, record) != len(record):
            raise CassetteError("short journal write")
        self._sync()
        self._apply(payload)

    def __len__(self):
        return sum(reply is not None for _, reply in self._index.values())

    def pending(self):
        """Turns with a durable intent and no recorded reply."""
        return sorted(turn for turn, (_, reply) in self._index.items() if reply is None)

    def resolve(self, turn, reply):
        """Record a reply the host verified with the provider for an interrupted call."""
        if type(reply) is not bytes or len(reply) > MAX_MESSAGE:
            raise ValueError("invalid reply")
        with self._lock:
            known = self._index.get(turn)
            if known is None or known[1] is not None:
                raise CassetteError("no interrupted call at this turn")
            self._append(_DONE, turn, known[0], reply)

    def call(self, turn, name, request, operation):
        """Return the recorded reply, or send once and record it before returning."""
        if type(request) is not bytes or len(request) > MAX_MESSAGE:
            raise ValueError("invalid request")
        key = call_key(self._scope, turn, name.encode(), request)
        with self._lock:
            known = self._index.get(turn)
            if known is not None:
                if known[0] != key:
                    raise CassetteError("call differs from the journal at this turn")
                if known[1] is not None:
                    return known[1]
                if not operation.keyed:
                    raise OutcomeUnknown("interrupted call needs a host decision")
            elif not operation.keyed:
                self._append(_INTENT, turn, key)
            reply = operation.send(request, key.hex())
            if type(reply) is not bytes or len(reply) > MAX_MESSAGE:
                raise ValueError("invalid reply")
            self._append(_DONE, turn, key, reply)
            return reply

    def tools(self, operations, *, first_turn=0):
        """Callables for one ``exec_rpc`` attempt. Calls are numbered from ``first_turn``.

        Pass a new map to each attempt. A restarted attempt with the same first turn
        receives recorded replies until it reaches a call the journal has not seen.
        """
        if not isinstance(operations, dict) or not operations:
            raise TypeError("expected named operations")
        for name, operation in operations.items():
            if not isinstance(name, str) or not callable(getattr(operation, "send", None)):
                raise TypeError("expected operations with send(request, key)")
        if type(first_turn) is not int or first_turn < 0:
            raise ValueError("invalid first turn")
        position = [first_turn]

        def bind(name, operation):
            def tool(request):
                turn = position[0]
                position[0] += 1
                return self.call(turn, name, request, operation)

            return tool

        return {name: bind(name, operation) for name, operation in operations.items()}

    def close(self):
        if self._fd >= 0:
            os.close(self._fd)
            self._fd = -1

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.close()
