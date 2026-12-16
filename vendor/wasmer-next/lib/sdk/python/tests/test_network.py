import asyncio
import http.server
import socket
import threading
import unittest
from pathlib import Path

from wasmer_sdk import (
    AutoPublish,
    GuestStream,
    PackageCommandDefinition,
    PackageDefinition,
    Request,
    Response,
    Wasmer,
    WasmerError,
)
from wasmer_sdk._api import _fetch_request
from wasmer_sdk.net import Connection, Network, Question, host, offline, policy, routes

# A guest that posts `hello` to `http://api.local/echo?x=1` and prints the response.
GUEST = Path(__file__).resolve().parents[2] / "native/tests/fixtures/http-post.wasm"
# A guest that reads an address (a port in network order, then an IPv4 address),
# listens there, prints the port it got (two bytes) and sends back what each
# connection sends, one connection after another.
TCP_ECHO = GUEST.with_name("tcp-echo.wasm")
# A guest that listens as `TCP_ECHO` does and is an HTTP server: it answers each
# request 200 with the request as the body, its head and then its body, which it
# ends by closing the connection.
HTTP_ECHO = GUEST.with_name("http-echo.wasm")


class NetworkDescriptionTests(unittest.TestCase):
    def test_each_function_wraps_the_network_it_is_given(self) -> None:
        inner = host()
        outer = policy(
            policy(inner, deny=["private"]),
            allow=["pypi.org:443"],
            deny=("metadata.internal",),
        )
        # Innermost first, and the network that was wrapped is unchanged.
        self.assertEqual(
            outer._layers,
            (
                ("policy", (None, ("private",), None, None, None, None)),
                ("policy", (("pypi.org:443",), ("metadata.internal",), None, None, None, None)),
            ),
        )
        self.assertEqual(inner, host())
        self.assertEqual(
            policy(offline(), allow=[])._layers,
            (("policy", ((), (), None, None, None, None)),),
        )

        def resolve(question):
            return True

        def connect(connection):
            return True

        decided = policy(host(), deny=["private"], resolve=resolve, connect=connect, timeout=2.5)
        self.assertEqual(
            decided._layers, (("policy", (None, ("private",), resolve, connect, 2.5, None)),)
        )
        # The ports to sniff: the usual ones when not given, and none for `False`.
        sniffed = policy(host(), connect=connect, sniff={8443: "tls", 8080: "http"})
        self.assertEqual(sniffed._layers[0][1][5], ((8443, "tls"), (8080, "http")))
        self.assertEqual(policy(host(), connect=connect, sniff=False)._layers[0][1][5], ())

        def answer(request):
            return Response()

        routed = routes(outer, {"deb.debian.org": "https://mirror.example", "api.local": answer})
        self.assertEqual(routed._layers[:2], outer._layers)
        self.assertEqual(
            routed._layers[2],
            ("routes", (("deb.debian.org", "https://mirror.example"), ("api.local", answer))),
        )

    def test_a_list_is_not_a_string_and_a_network_is_made_by_a_function(self) -> None:
        with self.assertRaisesRegex(TypeError, "`allow` is a list of patterns"):
            policy(host(), allow="pypi.org")
        with self.assertRaisesRegex(TypeError, "`deny` is a list of strings"):
            policy(host(), deny=[443])
        with self.assertRaisesRegex(TypeError, "`policy` wraps a network"):
            policy("host", allow=[])
        with self.assertRaisesRegex(TypeError, "`resolve` is a function"):
            policy(host(), resolve=["10.0.0.1"])
        with self.assertRaisesRegex(TypeError, "`connect` is a function"):
            policy(host(), connect=True)
        with self.assertRaisesRegex(TypeError, "`timeout` is a number of seconds"):
            policy(host(), connect=lambda connection: True, timeout="10")
        for never in (0, -1, float("inf"), float("nan")):
            with self.assertRaisesRegex(ValueError, "`timeout` is a number of seconds above"):
                policy(host(), connect=lambda connection: True, timeout=never)
        for ports in (True, [443], {"443": "tls"}, {443: True}):
            with self.assertRaisesRegex(TypeError, "`sniff` maps ports to"):
                policy(host(), sniff=ports)
        with self.assertRaisesRegex(ValueError, "'quic' is neither"):
            policy(host(), sniff={443: "quic"})
        with self.assertRaisesRegex(ValueError, "a port between 1 and 65535, not 0"):
            policy(host(), sniff={0: "tls"})
        self.assertIsInstance(offline(), Network)
        with self.assertRaisesRegex(TypeError, "`routes` wraps a network"):
            routes({"api.local": "http://127.0.0.1:8000"}, host())
        with self.assertRaisesRegex(TypeError, "`routes` takes a map of hosts"):
            routes(host(), ["api.local"])
        with self.assertRaisesRegex(TypeError, "is a URL or a function"):
            routes(host(), {"api.local": 8000})
        with self.assertRaisesRegex(TypeError, "a route's key is a host name"):
            routes(host(), {80: "http://127.0.0.1:8000"})

    def test_a_response_is_a_status_headers_and_a_body(self) -> None:
        empty = Response()
        self.assertEqual((empty.status, empty.headers, empty.body), (200, (), b""))
        text = Response("caf\u00e9", status=404, headers={"X-Why": "gone"})
        self.assertEqual(text.body, "caf\u00e9".encode())
        self.assertEqual(
            text.headers,
            (("X-Why", "gone"), ("content-type", "text/plain; charset=utf-8")),
        )
        # A name is given twice as pairs, and a content type that is given is kept.
        cookies = [("set-cookie", "a=1"), ("set-cookie", "b=2"), ("Content-Type", "text/csv")]
        self.assertEqual(Response("a,b", headers=cookies).headers, tuple(cookies))
        made = Response.json({"ok": True}, status=201)
        self.assertEqual((made.status, made.body), (201, b'{"ok": true}'))
        self.assertEqual(made.headers, (("content-type", "application/json"),))
        self.assertEqual(Response(bytearray(b"raw")).body, b"raw")

        with self.assertRaisesRegex(ValueError, "from 200 to 599"):
            Response(status=101)
        with self.assertRaisesRegex(TypeError, "`status` is an integer"):
            Response(status="200")
        with self.assertRaisesRegex(TypeError, "`body` is bytes or a string"):
            Response({"ok": True})
        with self.assertRaisesRegex(TypeError, "name and value are strings"):
            Response(headers={"content-length": 3})

    def test_a_request_reads_its_body(self) -> None:
        request = Request("POST", "http://api.local/v1", {"content-type": "application/json"}, b'{"n": 1}')
        self.assertEqual(request.text(), '{"n": 1}')
        self.assertEqual(request.json(), {"n": 1})
        self.assertEqual(Request("GET", "http://api.local/").body, b"")


class SandboxNetworkTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.client = Wasmer()

    async def asyncTearDown(self) -> None:
        await self.client.close()

    async def refused(self, message: str, **options) -> None:
        with self.assertRaises(WasmerError) as raised:
            await self.client.sandboxes.create(**options)
        self.assertEqual(raised.exception.code, "INVALID_ARGUMENT")
        self.assertIn(message, str(raised.exception))

    async def test_a_network_that_cannot_be_built_fails_create(self) -> None:
        await self.refused("must be a network of `wasmer_sdk.net`", network="bridge")
        await self.refused(
            "`example.org:http` is not a pattern",
            network=policy(host(), allow=["example.org:http"]),
        )
        await self.refused(
            "published ports need", network=offline(), publish={8080: 80}
        )
        await self.refused(
            "auto-publishing needs", network=offline(), auto_publish="same"
        )
        await self.refused("`auto_publish` must be", network=host(), auto_publish="on")
        await self.refused(
            "is not a host address", network=host(), publish={"localhost:8080": 80}
        )
        await self.refused(
            "is not a guest port", network=host(), publish={8080: "http"}
        )
        await self.refused("`publish` must be an integer", network=host(), publish={8080: 0})
        await self.refused(
            "`ftp://files.example` is not a URL to route `api.local` to",
            network=routes(host(), {"api.local": "ftp://files.example"}),
        )
        await self.refused(
            "`10.0.0.1` is not a route's host",
            network=routes(offline(), {"10.0.0.1": lambda request: Response()}),
        )

    async def test_every_network_creates_a_sandbox(self) -> None:
        for network in (
            "disabled",
            offline(),
            host(),
            policy(offline(), deny=["private"]),
            policy(host(), allow=["pypi.org:443", "*.pythonhosted.org"], deny=["private"]),
            policy(offline(), resolve=lambda question: True, timeout=1),
            policy(host(), allow=[], connect=lambda connection: connection.port == 443),
            routes(
                policy(host(), deny=["private"]),
                {"deb.debian.org": "https://mirror.example", "*.local:8080": lambda _: Response()},
            ),
        ):
            sandbox = await self.client.sandboxes.create(network=network)
            await sandbox.close()
        sandbox = await self.client.sandboxes.create(
            network=host(), auto_publish=AutoPublish.LOOPBACK
        )
        await sandbox.close()

    async def test_a_published_port_is_held_from_create_to_close(self) -> None:
        with socket.socket() as reserved:
            reserved.bind(("127.0.0.1", 0))
            port = reserved.getsockname()[1]
        publish = {f"127.0.0.1:{port}": 80, port + 1 if port < 65535 else port - 1: "53/udp"}
        sandbox = await self.client.sandboxes.create(network=host(), publish=publish)
        try:
            await self.refused(
                f"cannot publish 127.0.0.1:{port} to guest port 80",
                network=host(),
                publish={port: 80},
            )
            with socket.socket() as taken:
                with self.assertRaises(OSError):
                    taken.bind(("127.0.0.1", port))
        finally:
            await sandbox.close()
        with socket.socket() as free:
            free.bind(("127.0.0.1", port))


async def take(readable, count: int) -> bytes:
    """The next `count` bytes of a stream, or fewer when it ends first."""
    taken = b""
    async for chunk in readable:
        taken += chunk
        if len(taken) >= count:
            break
    return taken


class GuestServerTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.client = Wasmer()

    async def asyncTearDown(self) -> None:
        await self.client.close()

    async def guest(self, fixture: Path):
        return await self.client.packages.create(
            PackageDefinition(
                modules={"app": fixture.read_bytes()},
                commands={"serve": PackageCommandDefinition(module="app")},
            )
        )

    async def listening(self, sandbox, guest):
        """Starts `guest` listening on the sandbox's loopback, on a port its
        system picks. Returns its process and that port."""
        process = await sandbox.command(guest).spawn(stdin="pipe", stderr="discard")
        # Port 0 in network order, then 127.0.0.1, which is all the guest reads.
        await process.stdin.write(bytes([0, 0, 127, 0, 0, 1]))
        await process.stdin.close()
        port = await asyncio.wait_for(take(process.stdout, 2), 30)
        self.assertEqual(len(port), 2, "the guest did not listen")
        return process, int.from_bytes(port, "big")

    async def fails(self, code: str, call) -> WasmerError:
        with self.assertRaises(WasmerError) as raised:
            await call
        self.assertEqual(raised.exception.code, code, str(raised.exception))
        return raised.exception

    async def test_the_host_connects_to_a_guests_server_with_no_host_port(self) -> None:
        guest = await self.guest(TCP_ECHO)
        # A policy decides what leaves the sandbox, and has no say in these connections.
        for network in (offline(), host(), policy(offline(), allow=[])):
            sandbox = await self.client.sandboxes.create(packages=[guest], network=network)
            # No program listens yet, and the call waits for none.
            await self.fails("CONNECTION_REFUSED", sandbox.connect(4000))
            for port in (0, 65536, "80", True):
                await self.fails("INVALID_ARGUMENT", sandbox.connect(port))

            process, port = await self.listening(sandbox, guest)
            async with await sandbox.connect(port) as stream:
                self.assertIsInstance(stream, GuestStream)
                await stream.writable.write(b"ping")
                self.assertEqual(await asyncio.wait_for(take(stream.readable, 4), 30), b"ping")
                # More than the connection holds on its way, sent while it is read back.
                large = bytes(at % 251 for at in range(1024 * 1024))
                _, back = await asyncio.wait_for(
                    asyncio.gather(
                        stream.writable.write(large), take(stream.readable, len(large))
                    ),
                    60,
                )
                self.assertEqual(back, large)
                # The guest reads the end of what the host sends, and closes its side.
                await stream.writable.close()
                self.assertEqual(await asyncio.wait_for(take(stream.readable, 1), 30), b"")
                await self.fails("IO_ERROR", stream.writable.write(b"late"))
            # The listener is the sandbox's own: the host has none on that port.
            with socket.socket() as outside:
                self.assertNotEqual(outside.connect_ex(("127.0.0.1", port)), 0)

            # The guest takes the next connection once it is done with one. A read
            # that waits ends when the connection is closed, and nothing is written
            # after.
            second = await sandbox.connect(port)
            await second.writable.write("again")
            self.assertEqual(await asyncio.wait_for(take(second.readable, 5), 30), b"again")
            waiting = asyncio.ensure_future(take(second.readable, 1))
            await asyncio.sleep(0.05)
            self.assertFalse(waiting.done())
            await second.close()
            self.assertEqual(await asyncio.wait_for(waiting, 30), b"")
            await self.fails("IO_ERROR", second.writable.write(b"late"))
            await second.writable.close()
            await second.close()

            # A read that is cancelled takes nothing of what the guest writes next.
            third = await sandbox.connect(port)
            with self.assertRaises(asyncio.TimeoutError):
                await asyncio.wait_for(take(third.readable, 1), 0.05)
            await third.writable.write(b"later")
            self.assertEqual(await asyncio.wait_for(take(third.readable, 5), 30), b"later")
            # Nor does one that is cancelled once it has read: what it read stays
            # with the connection, where the next read finds it.
            await third.writable.write(b"kept")
            self.assertTrue(await asyncio.wait_for(third._core.read(4), 30))
            self.assertEqual(await asyncio.wait_for(take(third.readable, 4), 30), b"kept")
            await third.close()

            await process.kill()
            await process.wait()
            # The listener went with its program, and the sandbox's network with it.
            await self.fails("CONNECTION_REFUSED", sandbox.connect(port))
            await sandbox.close()
            await self.fails("SANDBOX_CLOSED", sandbox.connect(port))

    async def test_the_host_fetches_from_a_guests_server_with_no_host_port(self) -> None:
        guest = await self.guest(HTTP_ECHO)
        silent = await self.guest(TCP_ECHO)
        for network in (offline(), host()):
            sandbox = await self.client.sandboxes.create(
                packages=[guest, silent], network=network
            )
            await self.fails("CONNECTION_REFUSED", sandbox.fetch("http://localhost:4000/"))
            # A guest's server is sent plain HTTP, at a URL that names it and a port.
            for url in (
                "https://localhost:4000/",
                "/only/a/path",
                "ftp://localhost/",
                "http://localhost:0/",
                "not a url",
                4000,
            ):
                await self.fails("INVALID_ARGUMENT", sandbox.fetch(url))
            for options in (
                {"method": b"GET"},
                {"method": "NOT A METHOD"},
                {"headers": [("accept", "*/*")]},
                {"headers": {"accept": 1}},
                {"headers": {"not a name": "x"}},
                {"body": 5},
            ):
                await self.fails(
                    "INVALID_ARGUMENT", sandbox.fetch("http://localhost:4000/", **options)
                )

            process, port = await self.listening(sandbox, guest)
            response = await sandbox.fetch(f"http://app.local:{port}/hello?x=1")
            self.assertIsInstance(response, Response)
            self.assertEqual(response.status, 200)
            self.assertIn(("x-guest", "http-echo"), response.headers)
            self.assertEqual(dict(response.headers)["content-type"], "text/plain")
            # The guest answers with the head it read: the URL's host is the `Host`
            # it was sent, and its port only chose the listener.
            head = response.body.decode()
            self.assertTrue(
                head.startswith(f"GET /hello?x=1 HTTP/1.1\r\nhost: app.local:{port}\r\n"),
                head,
            )
            self.assertTrue(head.endswith("\r\nconnection: close\r\n\r\n"), head)

            # Each request has a connection of its own. The method and the headers
            # are the caller's, and a string is sent as text.
            again = await sandbox.fetch(
                f"http://localhost:{port}/again",
                method="post",
                headers={"X-Token": "abc"},
                body="",
            )
            head = again.body.decode()
            self.assertTrue(
                head.startswith(f"POST /again HTTP/1.1\r\nhost: localhost:{port}\r\n"), head
            )
            self.assertIn("\r\nx-token: abc\r\n", head)
            self.assertIn("\r\ncontent-type: text/plain; charset=utf-8\r\n", head)
            self.assertIn("\r\ncontent-length: 0\r\n", head)

            # A server that sends something else than a response fails the request.
            other, other_port = await self.listening(sandbox, silent)
            failed = await self.fails(
                "FETCH_FAILED", sandbox.fetch(f"http://localhost:{other_port}/")
            )
            self.assertIn("cannot be read", str(failed))
            # One that does not answer is waited for until the call is cancelled:
            # the echo guest serves one connection at a time, and this one is held.
            held = await sandbox.connect(other_port)
            await held.writable.write(b"held")
            self.assertEqual(await asyncio.wait_for(take(held.readable, 4), 30), b"held")
            with self.assertRaises(asyncio.TimeoutError):
                await asyncio.wait_for(sandbox.fetch(f"http://localhost:{other_port}/"), 0.2)
            await held.close()
            self.assertEqual(
                (await sandbox.fetch(f"http://localhost:{port}/after")).status, 200
            )

            for served in (process, other):
                await served.kill()
                await served.wait()
            await sandbox.close()

    async def test_a_fetch_sends_its_body_whole(self) -> None:
        request = _fetch_request("http://localhost/", "put", {"Accept": "*/*"}, "caf\u00e9")
        self.assertEqual((request.method, request.url), ("PUT", "http://localhost/"))
        self.assertEqual(request.body, "caf\u00e9".encode())
        self.assertEqual(
            [(header.name, header.value) for header in request.headers],
            [("Accept", "*/*"), ("content-type", "text/plain; charset=utf-8")],
        )
        # Bytes are sent as they are, and a content type that is given is kept.
        for body, headers in ((bytearray(b"raw"), None), ("a,b", {"Content-Type": "text/csv"})):
            request = _fetch_request("http://localhost/", "POST", headers, body)
            self.assertEqual(request.body, bytes(body, "utf-8") if isinstance(body, str) else b"raw")
            self.assertEqual(
                [(header.name, header.value) for header in request.headers],
                list((headers or {}).items()),
            )
        self.assertEqual(_fetch_request("http://localhost/", "GET", None, None).body, b"")

        # A guest's server reads the body after the request's head, as long as
        # the head says.
        guest = await self.guest(HTTP_ECHO)
        sandbox = await self.client.sandboxes.create(packages=[guest], network=offline())
        served, port = await self.listening(sandbox, guest)
        body = bytes(range(256)) * 40
        response = await sandbox.fetch(
            f"http://localhost:{port}/upload", method="POST", body=body
        )
        self.assertEqual(response.status, 200)
        head, _, received = response.body.partition(b"\r\n\r\n")
        self.assertTrue(head.startswith(b"POST /upload HTTP/1.1\r\n"), head)
        self.assertIn(b"\r\ncontent-length: 10240\r\n", head)
        self.assertEqual(received, body)
        await served.kill()
        await served.wait()
        await sandbox.close()

    async def test_a_sandbox_without_a_network_of_its_own_has_no_server_to_reach(self) -> None:
        sandbox = await self.client.sandboxes.create(network="disabled")
        await self.fails("CAPABILITY_UNAVAILABLE", sandbox.connect(8080))
        await self.fails(
            "CAPABILITY_UNAVAILABLE", sandbox.fetch("http://localhost:8080/")
        )
        await sandbox.close()


class RouteTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self) -> None:
        self.client = Wasmer()
        self.guest = await self.client.packages.create(
            PackageDefinition(
                modules={"app": GUEST.read_bytes()},
                commands={"post": PackageCommandDefinition(module="app")},
            )
        )

    async def asyncTearDown(self) -> None:
        await self.client.close()

    async def post(self, network: Network):
        """What the guest printed: the response to its POST, and its exit code."""
        sandbox = await self.client.sandboxes.create(packages=[self.guest], network=network)
        try:
            output = await sandbox.command(self.guest).run(timeout=30, check=False)
            return output.stdout.text(), output.exit_code
        finally:
            await sandbox.close()

    async def test_a_function_answers_a_guests_request(self) -> None:
        asked = []
        loop = asyncio.get_running_loop()

        def plain(request: Request) -> Response:
            # On the loop the sandbox was created on, not on a thread of the SDK.
            asked.append((request, asyncio.get_running_loop() is loop))
            return Response.json({"got": request.text()}, status=201, headers={"X-Route": "plain"})

        printed, code = await self.post(routes(offline(), {"api.local": plain}))
        self.assertEqual(code, 0, printed)
        self.assertTrue(printed.startswith("HTTP/1.1 201 Created\r\n"), printed)
        self.assertIn("\r\nx-route: plain\r\n", printed)
        self.assertIn("\r\ncontent-type: application/json\r\n", printed)
        self.assertTrue(printed.endswith('\r\n\r\n{"got": "hello"}'), printed)
        [(request, on_loop)] = asked
        self.assertTrue(on_loop)
        self.assertEqual((request.method, request.url), ("POST", "http://api.local/echo?x=1"))
        self.assertEqual(request.headers["host"], "api.local")
        self.assertEqual(request.headers["content-length"], "5")
        self.assertEqual(request.body, b"hello")

        async def waits(request: Request) -> Response:
            await asyncio.sleep(0.01)
            return Response(request.body[::-1])

        printed, code = await self.post(routes(offline(), {"*.local": waits}))
        self.assertEqual(code, 0, printed)
        self.assertTrue(printed.startswith("HTTP/1.1 200 OK\r\n"), printed)
        self.assertTrue(printed.endswith("\r\n\r\nolleh"), printed)

    async def test_a_function_that_fails_answers_500(self) -> None:
        def raises(request: Request) -> Response:
            raise ValueError("no")

        for broken, error in ((raises, "ValueError: no"), (lambda request: "ok", "TypeError")):
            with self.assertLogs("wasmer_sdk.net", "ERROR") as logged:
                printed, code = await self.post(routes(offline(), {"api.local": broken}))
            self.assertEqual(code, 0, printed)
            self.assertTrue(
                printed.startswith("HTTP/1.1 500 Internal Server Error\r\n"), printed
            )
            # The guest is not told why, and the host is.
            self.assertNotIn("Error:", printed)
            self.assertIn("the route for `api.local` failed", logged.output[0])
            self.assertIn(error, logged.output[0])

    async def test_a_string_sends_the_request_on_from_the_host(self) -> None:
        seen = []

        class Mirror(http.server.BaseHTTPRequestHandler):
            def do_POST(self) -> None:
                body = self.rfile.read(int(self.headers["content-length"]))
                seen.append((self.path, self.headers["host"], body))
                self.send_response(200)
                self.send_header("Content-Length", "6")
                self.send_header("X-Mirror", "yes")
                self.end_headers()
                self.wfile.write(b"stored")

            def log_message(self, *args) -> None:
                pass

        server = http.server.HTTPServer(("127.0.0.1", 0), Mirror)
        serving = threading.Thread(
            target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True
        )
        serving.start()
        try:
            mirror = f"127.0.0.1:{server.server_port}"
            # The policy admits the routed name and nothing else: the route
            # reaches what the guest cannot.
            network = policy(
                routes(host(), {"api.local": f"http://{mirror}/base"}),
                allow=["api.local:80"],
            )
            printed, code = await self.post(network)
        finally:
            server.shutdown()
            server.server_close()
        self.assertEqual(code, 0, printed)
        self.assertTrue(printed.startswith("HTTP/1.1 200 OK\r\n"), printed)
        self.assertIn("\r\nx-mirror: yes\r\n", printed)
        self.assertTrue(printed.endswith("\r\n\r\nstored"), printed)
        self.assertEqual(seen, [("/base/echo?x=1", mirror, b"hello")])

    async def test_closing_the_sandbox_cancels_a_function_that_still_answers(self) -> None:
        entered = asyncio.Event()
        cancelled = asyncio.Event()

        async def never(request: Request) -> Response:
            entered.set()
            try:
                await asyncio.Event().wait()
            except asyncio.CancelledError:
                cancelled.set()
                raise
            return Response()

        sandbox = await self.client.sandboxes.create(
            packages=[self.guest], network=routes(offline(), {"api.local": never})
        )
        process = await sandbox.command(self.guest).spawn(stdout="discard", stderr="discard")
        await asyncio.wait_for(entered.wait(), 30)
        await sandbox.close()
        await asyncio.wait_for(cancelled.wait(), 30)
        del process


class PolicyFunctionTests(unittest.IsolatedAsyncioTestCase):
    # An address that leads nowhere: what the guest is answered with for `api.local`.
    NOWHERE = "203.0.113.7"
    # What the guest exits with: the code of a DNS answer that is `REFUSED`, the errno
    # of a `connect` that is, and the errno of a connection that is reset. The guest
    # connects to port 80, which a policy sniffs unless `sniff` says: there a refused
    # connection was open first, and is reset.
    REFUSED, EPERM, ECONNRESET = 5, 1, 104

    async def asyncSetUp(self) -> None:
        self.client = Wasmer()
        self.guest = await self.client.packages.create(
            PackageDefinition(
                modules={"app": GUEST.read_bytes()},
                commands={"post": PackageCommandDefinition(module="app")},
            )
        )

    async def asyncTearDown(self) -> None:
        await self.client.close()

    async def post(self, network: Network):
        """What the guest printed: the response to its POST, and its exit code."""
        sandbox = await self.client.sandboxes.create(packages=[self.guest], network=network)
        try:
            output = await sandbox.command(self.guest).run(timeout=30, check=False)
            return output.stdout.text(), output.exit_code
        finally:
            await sandbox.close()

    async def test_functions_decide_what_the_lists_leave_open(self) -> None:
        class Relay(http.server.BaseHTTPRequestHandler):
            def do_POST(self) -> None:
                body = self.rfile.read(int(self.headers["content-length"]))
                self.send_response(200)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body[::-1])

            def log_message(self, *args) -> None:
                pass

        server = http.server.HTTPServer(("127.0.0.1", 0), Relay)
        serving = threading.Thread(
            target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True
        )
        serving.start()
        asked = []
        loop = asyncio.get_running_loop()

        def resolve(question: Question):
            # On the loop the sandbox was created on, not on a thread of the SDK.
            asked.append((question, asyncio.get_running_loop() is loop))
            return [self.NOWHERE] if question.name == "api.local" else False

        async def connect(connection: Connection):
            await asyncio.sleep(0.01)
            asked.append((connection, asyncio.get_running_loop() is loop))
            return {"host": "127.0.0.1", "port": server.server_port}

        try:
            # The lists admit nothing, so the functions decide everything: the guest
            # is answered with an address that leads nowhere, and its connection to
            # it is made to the relay instead.
            printed, code = await self.post(
                policy(host(), allow=[], resolve=resolve, connect=connect)
            )
            self.assertEqual(code, 0, printed)
            self.assertTrue(printed.startswith("HTTP/1.0 200 OK\r\n"), printed)
            self.assertTrue(printed.endswith("\r\n\r\nolleh"), printed)
            # The name is the one the guest's request says it is for.
            self.assertEqual(
                asked,
                [
                    (Question("api.local"), True),
                    (Connection("tcp", self.NOWHERE, 80, "api.local", "http"), True),
                ],
            )

            # Where the port is not sniffed, or what the guest writes is not what the
            # port is sniffed for, it is the name the guest resolved the address from.
            for sniff, source in ((False, "dns"), ({80: "tls"}, "dns"), ({80: "http"}, "http")):
                del asked[:]
                printed, code = await self.post(
                    policy(host(), allow=[], resolve=resolve, connect=connect, sniff=sniff)
                )
                self.assertEqual(code, 0, printed)
                self.assertEqual(
                    asked[1][0], Connection("tcp", self.NOWHERE, 80, "api.local", source)
                )

            # What a list decides is not asked about.
            del asked[:]
            printed, code = await self.post(
                policy(host(), deny=["api.local"], resolve=resolve, connect=connect)
            )
            self.assertEqual((code, asked), (self.REFUSED, []), printed)
            printed, code = await self.post(
                policy(host(), deny=[f"{self.NOWHERE}:80"], resolve=resolve, connect=connect)
            )
            self.assertEqual((code, asked), (self.EPERM, [(Question("api.local"), True)]))
        finally:
            server.shutdown()
            server.server_close()

    async def test_a_function_that_says_no_refuses(self) -> None:
        async def later(question: Question):
            await asyncio.sleep(0.01)
            return False

        for resolve in (lambda question: False, later):
            _, code = await self.post(policy(offline(), resolve=resolve))
            self.assertEqual(code, self.REFUSED)

        def answers(question: Question):
            return (self.NOWHERE,)

        for connect in (lambda connection: False, later):
            for sniff, errno in ((None, self.ECONNRESET), (False, self.EPERM)):
                _, code = await self.post(
                    policy(offline(), resolve=answers, connect=connect, sniff=sniff)
                )
                self.assertEqual(code, errno)

    async def test_a_function_that_fails_refuses(self) -> None:
        def raises(asked):
            raise ValueError("no")

        def answers(question: Question):
            return [self.NOWHERE]

        failures = (
            (self.REFUSED, "`resolve` function failed", "ValueError: no", {"resolve": raises}),
            # One address is still a list of addresses.
            (self.REFUSED, "`resolve` function failed", "a list of IP addresses", {
                "resolve": lambda question: self.NOWHERE,
            }),
            (self.REFUSED, "`resolve` function failed", "does not appear to be", {
                "resolve": lambda question: ["db.internal"],
            }),
            (self.EPERM, "`connect` function failed", "ValueError: no", {
                "resolve": answers,
                "connect": raises,
            }),
            # On a sniffed port the connection was open, so it is reset.
            (self.ECONNRESET, "`connect` function failed", "ValueError: no", {
                "resolve": answers,
                "connect": raises,
                "sniff": None,
            }),
            (self.EPERM, "`connect` function failed", "where to connect instead", {
                "resolve": answers,
                "connect": lambda connection: ("127.0.0.1", 80),
            }),
            (self.EPERM, "`connect` function failed", "`port` is a port", {
                "resolve": answers,
                "connect": lambda connection: {"port": 0},
            }),
        )
        for code, failed, error, functions in failures:
            with self.assertLogs("wasmer_sdk.net", "ERROR") as logged:
                _, exited = await self.post(policy(offline(), **{"sniff": False, **functions}))
            self.assertEqual(exited, code, logged.output)
            self.assertIn(failed, logged.output[0])
            self.assertIn(error, logged.output[0])

    async def test_a_function_that_takes_too_long_refuses_and_is_cancelled(self) -> None:
        cancelled = asyncio.Event()

        async def never(question: Question):
            try:
                await asyncio.Event().wait()
            except asyncio.CancelledError:
                cancelled.set()
                raise

        _, code = await self.post(policy(offline(), resolve=never, timeout=0.05))
        self.assertEqual(code, self.REFUSED)
        await asyncio.wait_for(cancelled.wait(), 30)

    async def test_closing_the_sandbox_cancels_a_function_that_still_decides(self) -> None:
        entered = asyncio.Event()
        cancelled = asyncio.Event()

        async def never(connection: Connection):
            entered.set()
            try:
                await asyncio.Event().wait()
            except asyncio.CancelledError:
                cancelled.set()
                raise

        sandbox = await self.client.sandboxes.create(
            packages=[self.guest],
            network=policy(
                offline(), resolve=lambda question: [self.NOWHERE], connect=never, timeout=600
            ),
        )
        process = await sandbox.command(self.guest).spawn(stdout="discard", stderr="discard")
        await asyncio.wait_for(entered.wait(), 30)
        await sandbox.close()
        await asyncio.wait_for(cancelled.wait(), 30)
        del process


if __name__ == "__main__":
    unittest.main()
