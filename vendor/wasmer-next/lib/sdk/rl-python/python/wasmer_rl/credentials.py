"""Host-owned, fixed HTTPS reads for offline Python commands."""

import json
import ssl
from contextlib import closing
from http.client import HTTPSConnection
from urllib.parse import urlsplit

from .config import WorldConfig
from .monty import DIGEST, MAX_MESSAGE, _check_timeout


class AuthorizedGet:
    """One trusted HTTPS endpoint, credential resolver and response projection."""

    def __init__(self, url, *, credential, project, kind="bearer", timeout=5.0, ca_pem=None):
        if (
            not isinstance(url, str)
            or not url.isascii()
            or any(ord(c) <= 32 or ord(c) == 127 or c in "\\?#" for c in url)
        ):
            raise ValueError("expected a fixed HTTPS resource")
        parts = urlsplit(url)
        if (
            parts.scheme != "https"
            or not parts.hostname
            or parts.username is not None
            or parts.port == 0
            or parts.netloc.endswith(":")
        ):
            raise ValueError("expected a fixed HTTPS resource")
        if kind not in ("bearer", "api_key"):
            raise ValueError("unknown authentication type")
        if not callable(credential) or not callable(project):
            raise TypeError("expected a credential resolver and response projection")
        self._address = (parts.hostname, parts.port or 443)
        self._path = parts.path or "/"
        self._timeout = _check_timeout(timeout)
        self._kind = kind
        self._credential = credential
        self._project = project
        self._tls = ssl.create_default_context(cadata=ca_pem)

    def _read(self, request):
        if request:
            raise ValueError("unexpected request body")
        with closing(HTTPSConnection(*self._address, timeout=self._timeout, context=self._tls)) as conn:
            # Verify the peer before resolving a short-lived host credential.
            conn.connect()
            token = self._credential()
            if type(token) is not str or not token or not all(33 <= ord(char) <= 126 for char in token):
                raise ValueError("invalid credential")
            headers = {"Accept": "application/json"}
            if self._kind == "bearer":
                headers["Authorization"] = "Bearer " + token
            else:
                headers["X-API-Key"] = token
            conn.request("GET", self._path, headers=headers)
            with conn.getresponse() as response:
                if (
                    response.status != 200
                    or response.headers.get_content_type() != "application/json"
                    or response.getheader("Content-Encoding", "identity") != "identity"
                    or (response.length or 0) > MAX_MESSAGE
                ):
                    raise ValueError("unexpected service response")
                raw = response.read(MAX_MESSAGE + 1)
                if len(raw) > MAX_MESSAGE or response.length:
                    raise ValueError("invalid response size")
        secret = token.encode("ascii")
        if secret in raw:
            raise ValueError("credential reflected")
        data = json.loads(raw.decode("utf-8"))
        if token in json.dumps(data, allow_nan=False):
            raise ValueError("credential reflected")
        reply = self._project(data)
        if type(reply) is not bytes or len(reply) > MAX_MESSAGE or secret in reply:
            raise ValueError("invalid projected reply")
        return reply


class CredentialBroker:
    """Create only fully restricted commands. Requests never select destinations."""

    def __init__(self, package, services, *, timeout_ms=30000):
        if type(package) is not bytes or not isinstance(services, dict) or not services:
            raise TypeError("expected package bytes and approved services")
        if any(not isinstance(k, str) or not isinstance(v, AuthorizedGet) for k, v in services.items()):
            raise TypeError("expected a mapping of names to HTTPS reads")
        self._package = package
        self._tools = {name: service._read for name, service in services.items()}
        manifest = {
            "package_sha256": [DIGEST],
            "commands": ["python"],
            "stdin": True,
            "host_tools": list(self._tools),
            "network": "disabled",
            "workspace": False,
        }
        self._config = WorldConfig(
            timeout_ms=timeout_ms, output_bytes=MAX_MESSAGE, manifest=json.dumps(manifest)
        )

    def run(self, code, *, replay=None, max_calls=1, cancel=None):
        with self._config.sandbox([self._package]) as guest:
            return guest.exec_rpc(
                code,
                tools=self._tools if replay is None else None,
                replay=replay,
                max_calls=max_calls,
                cancel=cancel,
            )
