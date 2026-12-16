"""Real TLS and WebSocket connections on a guest-only network."""

import json
from pathlib import Path

import pytest
from tls_fixture import payload
from wasix_image import python_image

DATA = (bytes(range(256)) * 65).hex()


@pytest.fixture(scope="module")
def results(fixtures, cache):
    library = Path(__file__).with_name("guest_clients.py").read_text().split('if __name__ == "__main__":')[0]
    probe = """
from contextlib import contextmanager

@contextmanager
def untrusted(kind):
    try:
        yield
    except kind as error:
        if "CERTIFICATE_VERIFY_FAILED" not in str(error):
            raise
    else:
        raise AssertionError("untrusted certificate accepted")


def reject_sync(url):
    with requests.Session() as session, untrusted(requests.exceptions.SSLError):
        session.trust_env = False
        session.post(url,timeout=TIMEOUT)
    with urllib3.PoolManager() as pool, untrusted(urllib3.exceptions.SSLError):
        pool.request("POST",url,retries=False,timeout=TIMEOUT)


async def reject_clients(port):
    url = f"https://{HOST}:{port}/echo"
    await asyncio.to_thread(reject_sync,url)
    async with httpx.AsyncClient(trust_env=False,timeout=TIMEOUT) as client:
        with untrusted(httpx.ConnectError):
            await client.post(url)
    async with aiohttp.ClientSession() as client:
        with untrusted(aiohttp.ClientConnectorCertificateError):
            await client.post(url)
    with untrusted(ssl.SSLCertVerificationError):
        async with connect(f"wss://{HOST}:{port}/ws",proxy=None,open_timeout=TIMEOUT):
            pass


async def reject(port, context, name):
    try:
        _, writer = await asyncio.open_connection(HOST,port,ssl=context,server_hostname=name)
    except ssl.SSLCertVerificationError as exc:
        return exc.verify_code
    writer.close()
    raise AssertionError("accepted invalid certificate")


async def test():
    options = json.load(sys.stdin)
    root = Path("/workspace")
    before = set(root.iterdir())
    async with server(options["identity"]) as (port,cert):
        unknown = await reject(port, ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT), HOST)
        wrong_host = await reject(port, ssl.create_default_context(cafile=cert), "wrong.invalid")
        await reject_clients(port)
        empty = await check(port,cert,b"")
        full = await check(port,cert,bytes.fromhex(options["data"]))
    print(json.dumps([unknown, wrong_host, empty, full, before == set(root.iterdir())]))

asyncio.run(asyncio.wait_for(test(),TIMEOUT*5))
"""
    with python_image("clients", fixtures, cache, loopback=True) as run:
        return json.loads(run(library + probe, payload(data=DATA)))


def test_certificate_and_hostname(results):
    assert results[:2] == [18, 62]


def test_five_clients_after_handshake_errors(results):
    assert results[2] == [""] * 5
    assert results[3] == [DATA] * 5
    assert results[4] is True


def test_no_implicit_loopback(fixtures, cache):
    with (
        pytest.raises(TypeError, match="boolean"),
        python_image("clients", fixtures, cache, loopback="false"),
    ):
        pass
    with python_image("python313", fixtures, cache) as run:
        assert (
            run("""
import socket
try:
    with socket.socket() as s:
        s.bind(("127.0.0.1",0))
        s.listen()
except OSError:
    print("denied")
""")
            == b"denied\n"
        )
