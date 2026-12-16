"""Only the trusted HTTPS peer receives a synthetic credential."""

import os
import secrets
import ssl
from pathlib import Path

import pytest
from credential_service import service
from wasmer_rl.credentials import AuthorizedGet, CredentialBroker
from wasmer_rl.monty import PACKAGE

ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
READ = "result=external_lookup('balance')"


@pytest.fixture(scope="module")
def package():
    return (ROOT / PACKAGE).read_bytes()


@pytest.fixture
def peer():
    with service() as endpoint:
        yield endpoint


def approved(peer, path="/balance", **options):
    config = {
        "credential": lambda: peer.token,
        "project": lambda data: str(data["public"]).encode(),
        "ca_pem": peer.ca,
    }
    return AuthorizedGet(peer.url + path, **{**config, **options})


def verify_clean(report, peer):
    for key in ("tape", "result", "stderr"):
        output = report[key] or b""
        assert peer.token.encode() not in output
        assert b"sensitive field" not in output


@pytest.mark.parametrize("kind", ["bearer", "api_key"])
def test_authenticated_only_on_host_and_offline_replay(peer, package, monkeypatch, kind):
    monkeypatch.setenv("TEST_HOST_SECRET", peer.token)
    resolved = []

    def read():
        resolved.append(True)
        return os.environ["TEST_HOST_SECRET"]

    broker = CredentialBroker(package, {"balance": approved(peer, kind=kind, credential=read)})
    program = """import os
assert 'TEST_HOST_SECRET' not in os.environ
assert not os.path.exists('/workspace')
result=external_lookup('balance')
"""
    live = broker.run(program)
    assert live["result"] == b"17" and live["reason"] == "exited", live["reason"]
    verify_clean(live, peer)
    monkeypatch.delenv("TEST_HOST_SECRET")
    assert broker.run(program, replay=live["tape"]) == live
    assert resolved == [True] and peer.requests == [("/balance", kind, True)]


def test_rotation_and_gate_before_resolution(package, peer):
    calls = []

    def fresh():
        calls.append(True)
        return peer.token

    broker = CredentialBroker(package, {"balance": approved(peer, credential=fresh)})
    assert broker.run("result=external_lookup('missing')")["reason"] == "tool denied"
    wrong = broker.run("result=external_lookup('balance',b'other path')")
    assert wrong["result"] is None and not calls and not peer.requests
    for value in (8, 15):
        peer.token = secrets.token_urlsafe(24)
        peer.value = value
        live = broker.run(READ)
        assert live["result"] == str(value).encode()
        verify_clean(live, peer)
    assert len(calls) == 2 and all(ok for _, _, ok in peer.requests)


def test_never_resolve_before_tls_verification(peer):
    seen = []
    tool = approved(peer, ca_pem=None, credential=lambda: seen.append(True))
    with pytest.raises(ssl.SSLCertVerificationError):
        tool._read(b"")
    assert not seen and not peer.requests


@pytest.mark.parametrize(
    "path", ["/echo", "/escaped", "/redirect", "/large", "/short", "/error", "/html", "/broken"]
)
def test_reject_service_response_before_projection(peer, path):
    seen = []
    tool = approved(peer, path, project=seen.append)
    with pytest.raises(ValueError):
        tool._read(b"")
    assert peer.requests == [(path, "bearer", True)] and not seen


def test_unsafe_projection_and_provider_error_are_redacted(peer, package):
    def fail():
        raise RuntimeError(peer.token)

    tools = {
        "error": approved(peer, credential=fail),
        "echo": approved(peer, "/echo"),
        "leak": approved(peer, project=lambda value: peer.token.encode()),
        "wrong": approved(peer, project=lambda value: object()),
        "long": approved(peer, project=lambda value: bytes(65537)),
    }
    code = """result=b''
for name in ('error','echo','leak','wrong','long'):
    try:
        external_lookup(name)
    except RuntimeError as exc:
        result+=str(exc).encode()
"""
    broker = CredentialBroker(package, tools)
    live = broker.run(code, max_calls=5)
    assert live["result"] == b"tool failed" * 5
    verify_clean(live, peer)
    assert broker.run(code, max_calls=5, replay=live["tape"]) == live
    assert len(peer.requests) == 4


@pytest.mark.parametrize(
    "url",
    [
        "http://example.invalid",
        "https://",
        "https://a:0",
        "https://host:",
        "https://user@host/",
        "https://a/b?x",
        "https://a#b",
        "https://a\\b",
        "https://a\r\nx",
    ],
)
def test_reject_nonfixed_resource(url):
    with pytest.raises(ValueError):
        AuthorizedGet(url, credential=str, project=bytes)


@pytest.mark.parametrize("token", [None, 1, "", "hello world", "x\ry", "x\ny", "☃"])
def test_invalid_credentials_never_sent(peer, token):
    with pytest.raises(ValueError, match="invalid credential"):
        approved(peer, credential=lambda: token)._read(b"")
    assert not peer.requests


def test_no_fallback_when_endpoint_is_unavailable(package):
    with service() as peer:
        tool = approved(peer)
    report = CredentialBroker(package, {"balance": tool}).run(READ)
    assert report["result"] is None and b"tool failed" in report["stderr"]
    verify_clean(report, peer)


def test_wrong_package_rejected_before_resolution(peer):
    with pytest.raises(PermissionError, match="package"):
        CredentialBroker(b"bad", {"balance": approved(peer)}).run(READ)
    assert not peer.requests


def test_replay_requires_current_host_permission(peer, package):
    first = CredentialBroker(package, {"balance": approved(peer)})
    live = first.run(READ)
    assert live["result"] == b"17"
    other = CredentialBroker(package, {"summary": approved(peer)})
    denied = other.run(READ, replay=live["tape"])
    assert denied["reason"] == "tool denied" and denied["result"] is None
    assert len(peer.requests) == 1
    verify_clean(denied, peer)


def test_call_budget_prevents_a_second_request(peer, package):
    broker = CredentialBroker(package, {"balance": approved(peer)})
    live = broker.run(READ + "\n" + READ)
    assert live["result"] is None and live["reason"] == "call limit"
    assert broker.run(READ, replay=live["tape"])["result"] == b"17"
    assert len(peer.requests) == 1
    verify_clean(live, peer)
