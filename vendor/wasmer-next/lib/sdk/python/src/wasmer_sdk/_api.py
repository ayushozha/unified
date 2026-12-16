from __future__ import annotations

import math
import os
from dataclasses import dataclass, field
from enum import Enum
from pathlib import Path
from typing import (
    Any,
    AsyncIterator,
    Awaitable,
    Callable,
    Iterable,
    Mapping,
    Optional,
    Union,
)

from . import _native
from ._policy import _ConnectHandler, _ResolveHandler
from ._progress import PackageLoadProgress, _ProgressObserver
from ._routes import _RouteHandler
from .net import Network, Response

BytesLike = Union[bytes, bytearray, memoryview]
FileContents = Union[str, BytesLike]
PackageSource = Union[str, os.PathLike[str], BytesLike, "Package"]
CommandSelector = Union[str, "Package", "CommandRef"]

_UINT64_MAX = (1 << 64) - 1
_DEFAULT_CHUNK_BYTES = 64 * 1024


class WasmerError(Exception):
    """An SDK failure with a machine-readable, currently provisional code."""

    def __init__(self, message: str, code: str) -> None:
        super().__init__(message)
        self.code = code

    @classmethod
    def is_error(cls, error: BaseException, code: Optional[str] = None) -> bool:
        return isinstance(error, cls) and (code is None or error.code == code)


class ExitReason(str, Enum):
    EXITED = "exited"
    TERMINATED = "terminated"
    TIMEOUT = "timeout"
    UNKNOWN = "unknown"


class NetworkPolicy(str, Enum):
    """The two networks that came before ``wasmer_sdk.net``.

    ``HOST`` is ``wasmer_sdk.net.host()``: guest listeners stay private unless
    published (``publish``, ``auto_publish``).
    """

    DISABLED = "disabled"
    HOST = "host"


class AutoPublish(str, Enum):
    """Where a guest's listeners show up on the host as they listen."""

    OFF = "off"
    # On the host address the guest binds: 127.0.0.1 stays on the host's
    # loopback, 0.0.0.0 takes all the host's addresses.
    SAME = "same"
    # On the host's loopback.
    LOOPBACK = "loopback"


# A host address, `"127.0.0.1:8080"` or a port of the host's loopback, to a
# guest port, `80` or `"53/udp"`.
Publish = Mapping[Union[str, int], Union[int, str]]


@dataclass(frozen=True)
class CapturedOutput:
    bytes: bytes
    truncated: bool

    def text(self, encoding: str = "utf-8", errors: str = "strict") -> str:
        return self.bytes.decode(encoding, errors)


@dataclass(frozen=True)
class Output:
    exit_code: int
    reason: ExitReason
    stdout: CapturedOutput
    stderr: CapturedOutput

    @property
    def ok(self) -> bool:
        return self.reason is ExitReason.EXITED and self.exit_code == 0

    def check(self) -> "Output":
        if not self.ok:
            raise ProcessExitError(self)
        return self

    def text(self, encoding: str = "utf-8", errors: str = "strict") -> str:
        self.check()
        return self.stdout.text(encoding, errors)


class ProcessExitError(Exception):
    def __init__(self, output: Output) -> None:
        self.output = output
        super().__init__(_describe_exit(output))

    @property
    def code(self) -> str:
        if self.output.reason is ExitReason.TIMEOUT:
            return "TIMEOUT"
        if self.output.reason is ExitReason.TERMINATED:
            return "PROCESS_TERMINATED"
        return "PROCESS_EXITED"


@dataclass(frozen=True)
class FileStat:
    kind: str
    size: int


@dataclass(frozen=True)
class DirectoryEntry:
    name: str
    kind: str
    size: int


@dataclass(frozen=True)
class PackageCommandDefinition:
    """A WASI/WASIX command referencing a module in the same definition."""

    module: str


@dataclass(frozen=True)
class PackageDefinition:
    """In-memory modules and files; file keys are absolute guest paths.

    The sole command is the default entrypoint. Package contents are captured
    when create() runs; use the sandbox workspace for persistent writes.
    """

    modules: Mapping[str, BytesLike]
    commands: Mapping[str, PackageCommandDefinition]
    entrypoint: Optional[str] = None
    files: Mapping[str, FileContents] = field(default_factory=dict)


class Packages:
    """Package acquisition operations for one Wasmer client."""

    def __init__(self, wasmer: "Wasmer") -> None:
        self._wasmer = wasmer

    async def create(self, definition: PackageDefinition) -> Package:
        """Create a reusable package without serializing a WEBC archive."""
        encoded = _native.PackageDefinition(
            modules={name: bytes(value) for name, value in definition.modules.items()},
            commands={
                name: _native.PackageCommandDefinition(module=command.module)
                for name, command in definition.commands.items()
            },
            entrypoint=definition.entrypoint,
            files={path: _bytes(value) for path, value in definition.files.items()},
        )
        return Package(await _async(self._wasmer._core.create_package(encoded)))

    async def load(
        self, source: PackageSource, *,
        on_progress: Optional[Callable[[PackageLoadProgress], None]] = None,
    ) -> Package:
        """Load a package with optional download progress on this asyncio loop."""
        return (await self.load_many([source], on_progress=on_progress))[0]

    async def load_many(
        self, sources: Iterable[PackageSource], *,
        on_progress: Optional[Callable[[PackageLoadProgress], None]] = None,
    ) -> list[Package]:
        """Load concurrently, sharing downloads and preserving input order."""
        encoded = []
        for source in sources:
            if isinstance(source, Package):
                encoded.append(_native.PackageLoadSource.PACKAGE(source._core))
            elif isinstance(source, str):
                encoded.append(_native.PackageLoadSource.REGISTRY(source))
            elif isinstance(source, os.PathLike):
                encoded.append(_native.PackageLoadSource.PATH(os.fspath(source)))
            elif isinstance(source, (bytes, bytearray, memoryview)):
                encoded.append(_native.PackageLoadSource.BYTES(bytes(source)))
            else:
                raise WasmerError("package source must be a registry string, pathlib path, bytes, or Package", "INVALID_PACKAGE_SOURCE")
        cancellation = _native.PackageLoadCancellation()
        observer = _ProgressObserver(on_progress) if on_progress is not None else None
        try:
            cores = await _async(self._wasmer._core.load_packages(encoded, observer, cancellation))
            if observer is not None:
                observer.flush()
            return [Package(core) for core in cores]
        finally:
            cancellation.cancel()
            if observer is not None:
                observer.close()


class Sandboxes:
    """Sandbox creation operations for one Wasmer client."""

    def __init__(self, wasmer: "Wasmer") -> None:
        self._wasmer = wasmer

    async def create(
        self,
        *,
        packages: Iterable[PackageSource] = (),
        files: Optional[Mapping[str, FileContents]] = None,
        env: Optional[Mapping[str, str]] = None,
        network: Union[Network, NetworkPolicy, str] = NetworkPolicy.DISABLED,
        publish: Optional[Publish] = None,
        auto_publish: Union[AutoPublish, str] = AutoPublish.OFF,
        shell: Optional[CommandSelector] = None,
        on_package_progress: Optional[Callable[[PackageLoadProgress], None]] = None,
    ) -> Sandbox:
        """Create a sandbox.

        ``network`` is a network of ``wasmer_sdk.net``, ``"host"`` or
        ``"disabled"`` (the default). The sandbox's network is built here and
        shared by its commands.

        ``publish`` forwards host addresses to guest ports, as in
        ``{"127.0.0.1:8080": 80}`` or ``{5353: "53/udp"}``. Each is bound here
        and released when the sandbox closes, so an address that is taken
        fails this call. ``auto_publish`` mirrors every port the guest listens
        on at the same host port (``"same"`` or ``"loopback"``). Both need
        ``wasmer_sdk.net.host()``, whose listeners are otherwise private.
        """
        options = _network_options(network, publish, auto_publish)
        resolved = await self._wasmer.packages.load_many(packages, on_progress=on_package_progress)
        encoded_files = {
            path: _bytes(contents) for path, contents in (files or {}).items()
        }
        core = await _async(
            self._wasmer._core.create_sandbox_with_network(
                [package._core for package in resolved],
                encoded_files,
                dict(env or {}),
                options,
            )
        )
        return Sandbox(self._wasmer, core, shell=shell)


class Wasmer:
    """Shared entry point for package and sandbox services."""

    def __init__(
        self,
        *,
        cache_root: Optional[Union[str, os.PathLike[str]]] = None,
        output_bytes: int = 16 * 1024 * 1024,
    ) -> None:
        output_bytes = _integer("output_bytes", output_bytes, 0, _UINT64_MAX)
        options = _native.ClientOptions(
            cache_root=None if cache_root is None else os.fspath(cache_root),
            output_bytes=output_bytes,
        )
        self._core = _sync(lambda: _native.WasmerCore(options))
        self.packages = Packages(self)
        self.sandboxes = Sandboxes(self)

    async def load_package(self, source: PackageSource) -> Package:
        """Deprecated: use ``wasmer.packages.load(source)``."""
        return await self.packages.load(source)

    async def create_sandbox(
        self,
        *,
        packages: Iterable[PackageSource] = (),
        files: Optional[Mapping[str, FileContents]] = None,
        env: Optional[Mapping[str, str]] = None,
        network: Union[Network, NetworkPolicy, str] = NetworkPolicy.DISABLED,
        shell: Optional[CommandSelector] = None,
    ) -> Sandbox:
        """Deprecated: use ``wasmer.sandboxes.create(...)``."""
        return await self.sandboxes.create(
            packages=packages,
            files=files,
            env=env,
            network=network,
            shell=shell,
        )

    async def close(self) -> None:
        await _async(self._core.close())

    async def __aenter__(self) -> "Wasmer":
        return self

    async def __aexit__(self, *_exc: object) -> None:
        await self.close()


class Package:
    def __init__(self, core: _native.PackageCore) -> None:
        self._core = core

    @property
    def id(self) -> str:
        return self._core.id()

    @property
    def commands(self) -> tuple[str, ...]:
        return tuple(self._core.commands())

    @property
    def entrypoint(self) -> Optional[str]:
        return self._core.entrypoint()

    def command(self, name: str) -> CommandRef:
        return CommandRef(self, _sync(lambda: self._core.command(name)))


class CommandRef:
    def __init__(self, package: Package, core: _native.CommandRefCore) -> None:
        self.package = package
        self._core = core

    @property
    def name(self) -> str:
        return self._core.name()


class Sandbox:
    def __init__(
        self,
        wasmer: Wasmer,
        core: _native.SandboxCore,
        *,
        shell: Optional[CommandSelector] = None,
    ) -> None:
        self.wasmer = wasmer
        self._core = core
        self._shell = shell
        self.fs = SandboxFileSystem(core.filesystem())
        self.ports = Ports(core.ports())

    def command(
        self,
        selector: CommandSelector,
        args: Iterable[str] = (),
        *,
        cwd: Optional[str] = None,
        env: Optional[Mapping[str, str]] = None,
    ) -> Command:
        arguments = list(args)
        environment = dict(env or {})
        if isinstance(selector, CommandRef):
            core = self._core.command_ref(
                selector._core, arguments, cwd, environment
            )
        elif isinstance(selector, Package):
            core = self._core.command_package(
                selector._core, arguments, cwd, environment
            )
        elif isinstance(selector, str):
            core = self._core.command_name(selector, arguments, cwd, environment)
        else:
            raise WasmerError(
                "command selector must be a command name, Package, or CommandRef",
                "INVALID_ARGUMENT",
            )
        return Command(core)

    def shell(
        self,
        script: str,
        *,
        cwd: Optional[str] = None,
        env: Optional[Mapping[str, str]] = None,
    ) -> Command:
        if self._shell is None:
            raise WasmerError(
                "no shell is configured for this sandbox",
                "SHELL_NOT_CONFIGURED",
            )
        return self.command(self._shell, ["-c", script], cwd=cwd, env=env)

    async def install_package(
        self,
        source: PackageSource,
        *,
        as_shell: Optional[str] = None,
        on_progress: Optional[Callable[[PackageLoadProgress], None]] = None,
    ) -> Package:
        loaded = await self.wasmer.packages.load(source, on_progress=on_progress)
        core = await _async(self._core.install_package_ref(loaded._core))
        package = Package(core)
        if as_shell is not None:
            self._shell = package.command(as_shell)
        return package

    async def connect(self, port: int) -> GuestStream:
        """Connect to the TCP server a program of the sandbox listens with on
        ``port``.

        The server is handed the connection inside the sandbox's network, and
        no host port is used. So this works with every network, ``offline()``
        included, and for a listener that is not published. The server may
        listen on its loopback or on every address, and is given the connection
        as a published port gives one that the host's own loopback made.

        It does not wait for a server to start, which ``ports.wait(port)``
        does. It fails with ``CONNECTION_REFUSED`` when no program listens on
        the port, and with ``CAPABILITY_UNAVAILABLE`` when the sandbox has no
        network of its own.
        """
        port = _integer("port", port, 1, 65_535)
        return GuestStream(await _async(self._core.connect(port)))

    async def fetch(
        self,
        url: str,
        *,
        method: str = "GET",
        headers: Optional[Mapping[str, str]] = None,
        body: Optional[FileContents] = None,
    ) -> Response:
        """Send one HTTP request to a server a program of the sandbox listens
        with, over a connection made as ``connect`` makes one.

        ``url`` is ``http://HOST[:PORT]/path``. Its port picks the guest port,
        80 when it names none, and its host only goes into the ``Host``
        header: ``await sandbox.fetch("http://localhost:3000/")``. ``body`` is
        bytes, or a string, which is sent as UTF-8 text. The ``Response`` has
        the server's ``status``, its ``headers`` as pairs with lower-case
        names, and its ``body``.

        The request's body and the response's are held whole, and a response
        whose body is longer than 64 MiB fails the request. Each request has a
        connection of its own, and a redirect is returned as it is. Nothing
        times the request: cancel the call to end it, as ``asyncio.wait_for``
        does.

        It fails as ``connect`` does, with ``INVALID_ARGUMENT`` for a URL that
        is not an ``http://`` one, and with ``FETCH_FAILED`` when the server
        does not answer with a response that can be read.
        """
        request = _fetch_request(url, method, headers, body)
        answered = await _async(self._core.fetch(request))
        try:
            return Response(
                bytes(answered.body),
                status=answered.status,
                headers=[(header.name, header.value) for header in answered.headers],
            )
        except ValueError as error:
            raise WasmerError(
                f"fetch failed: the guest's server answered what `Response` does not hold: {error}",
                "FETCH_FAILED",
            ) from error

    async def close(self) -> None:
        await _async(self._core.close())

    async def __aenter__(self) -> "Sandbox":
        return self

    async def __aexit__(self, *_exc: object) -> None:
        await self.close()


class Command:
    def __init__(self, core: _native.CommandCore) -> None:
        self._core = core

    async def run(
        self,
        *,
        stdin: Optional[FileContents] = None,
        timeout: Optional[float] = None,
        output_bytes: Optional[int] = None,
        check: bool = True,
    ) -> Output:
        core_output = await _async(
            self._core.run(
                _native.RunOptions(
                    input=None if stdin is None else _bytes(stdin),
                    timeout_ms=_timeout_ms(timeout),
                    output_bytes=_optional_integer(
                        "output_bytes", output_bytes, 0, _UINT64_MAX
                    ),
                )
            )
        )
        output = _output(core_output)
        return output.check() if check else output

    async def spawn(
        self,
        *,
        timeout: Optional[float] = None,
        output_bytes: Optional[int] = None,
        stdin: str = "closed",
        stdout: str = "pipe",
        stderr: str = "pipe",
    ) -> Process:
        input_mode = {
            "closed": _native.InputMode.CLOSED,
            "pipe": _native.InputMode.PIPE,
        }.get(stdin)
        if input_mode is None:
            raise WasmerError(
                "`stdin` must be 'closed' or 'pipe'", "INVALID_ARGUMENT"
            )
        modes = {
            "pipe": _native.OutputMode.PIPE,
            "capture": _native.OutputMode.CAPTURE,
            "discard": _native.OutputMode.DISCARD,
        }
        if stdout not in modes or stderr not in modes:
            raise WasmerError(
                "`stdout` and `stderr` must be 'pipe', 'capture', or 'discard'",
                "INVALID_ARGUMENT",
            )
        core = await _async(
            self._core.spawn(
                _native.SpawnOptions(
                    timeout_ms=_timeout_ms(timeout),
                    output_bytes=_optional_integer(
                        "output_bytes", output_bytes, 0, _UINT64_MAX
                    ),
                    stdin=input_mode,
                    stdout=modes[stdout],
                    stderr=modes[stderr],
                )
            )
        )
        return Process(core)


class Process:
    def __init__(self, core: _native.ProcessCore) -> None:
        self._core = core
        self.stdin = (
            WritableBytes(core.write_stdin, core.close_stdin)
            if core.has_stdin()
            else None
        )
        self.stdout = (
            ReadableBytes(_kept_read(core.fill_stdout, core.take_stdout))
            if core.has_stdout()
            else None
        )
        self.stderr = (
            ReadableBytes(_kept_read(core.fill_stderr, core.take_stderr))
            if core.has_stderr()
            else None
        )

    @property
    def id(self) -> int:
        return self._core.id()

    async def wait(self, *, check: bool = False) -> Output:
        output = _output(await _async(self._core.wait()))
        return output.check() if check else output

    async def terminate(self, *, grace_period: float = 1.0) -> None:
        timeout_ms = _timeout_ms(grace_period, "grace_period")
        assert timeout_ms is not None
        await _async(self._core.terminate(timeout_ms))

    async def kill(self) -> None:
        _sync(self._core.kill)


class WritableBytes:
    """A writable byte stream: a process's stdin, or the host's side of a
    connection to a guest's server.

    Closing it ends what is written and nothing else: a process reads the end
    of its input and is not killed, and a server can still answer.
    """

    def __init__(
        self,
        write: Callable[[bytes], Awaitable[None]],
        close: Callable[[], Awaitable[None]],
    ) -> None:
        self._write = write
        self._close = close

    async def write(self, data: FileContents) -> None:
        await _async(self._write(_bytes(data)))

    async def close(self) -> None:
        await _async(self._close())


class ReadableBytes:
    def __init__(
        self,
        read: Callable[[int], Awaitable[Optional[bytes]]],
    ) -> None:
        self._read = read

    def __aiter__(self) -> AsyncIterator[bytes]:
        return self._chunks()

    async def _chunks(self) -> AsyncIterator[bytes]:
        while True:
            chunk = await _async(self._read(_DEFAULT_CHUNK_BYTES))
            if chunk is None:
                return
            yield chunk

    async def lines(
        self,
        encoding: str = "utf-8",
        errors: str = "strict",
    ) -> AsyncIterator[str]:
        import codecs

        decoder = codecs.getincrementaldecoder(encoding)(errors=errors)
        pending = ""
        async for chunk in self:
            pending += decoder.decode(chunk)
            while "\n" in pending:
                line, pending = pending.split("\n", 1)
                yield line[:-1] if line.endswith("\r") else line
        pending += decoder.decode(b"", final=True)
        if pending:
            yield pending


def _kept_read(
    read: Callable[[int], Awaitable[bool]],
    take: Callable[[], Optional[bytes]],
) -> Callable[[int], Awaitable[Optional[bytes]]]:
    """The read of a stream whose core reads in two calls.

    Two calls, so that a read that is cancelled loses nothing: what it read
    stays with the core until it is taken, which nothing can cancel, and the
    next read finds it.
    """

    async def read_kept(size: int) -> Optional[bytes]:
        while await read(size):
            chunk = take()
            if chunk is not None:
                return chunk
        return None

    return read_kept


class GuestStream:
    """A connection to a TCP server that a program of a sandbox listens with,
    from ``sandbox.connect(port)``.

    ``readable`` gives what the server writes, and ``writable`` takes what it
    reads: the classes a process's ``stdout`` and ``stdin`` are. Closing
    ``writable`` ends what the host sends, and the server can still answer.
    ``close()`` ends the connection, and so does leaving ``async with``.
    """

    def __init__(self, core: _native.GuestStreamCore) -> None:
        self._core = core
        self.readable = ReadableBytes(_kept_read(core.read, core.take_read))
        self.writable = WritableBytes(core.write, core.close_write)

    async def close(self) -> None:
        """Close the connection. A read that waits ends, and a write that
        waits fails."""
        await _async(self._core.close())

    async def __aenter__(self) -> "GuestStream":
        return self

    async def __aexit__(self, *_exc: object) -> None:
        await self.close()


class SandboxFileSystem:
    def __init__(self, core: _native.FileSystemCore) -> None:
        self._core = core

    async def write(self, path: str, contents: FileContents) -> None:
        await _async(self._core.write(path, _bytes(contents)))

    async def write_text(self, path: str, text: str) -> None:
        await self.write(path, text)

    async def read(self, path: str) -> bytes:
        return await _async(self._core.read(path))

    async def read_text(
        self,
        path: str,
        encoding: str = "utf-8",
        errors: str = "strict",
    ) -> str:
        return (await self.read(path)).decode(encoding, errors)

    async def mkdir(self, path: str, *, recursive: bool = False) -> None:
        await _async(self._core.mkdir(path, recursive))

    async def read_dir(self, path: str) -> tuple[DirectoryEntry, ...]:
        entries = await _async(self._core.read_dir(path))
        return tuple(
            DirectoryEntry(
                name=entry.name,
                kind=_file_kind(entry.kind),
                size=entry.size,
            )
            for entry in entries
        )

    async def stat(self, path: str) -> FileStat:
        stat = await _async(self._core.stat(path))
        return FileStat(kind=_file_kind(stat.kind), size=stat.size)

    async def remove(self, path: str, *, recursive: bool = False) -> None:
        await _async(self._core.remove(path, recursive))

    async def rename(self, source: str, destination: str) -> None:
        await _async(self._core.rename(source, destination))


class Ports:
    def __init__(self, core: _native.PortsCore) -> None:
        self._core = core

    async def wait(self, port: int, *, timeout: float = 30.0) -> None:
        port = _integer("port", port, 1, 65_535)
        timeout_ms = _timeout_ms(timeout)
        assert timeout_ms is not None
        await _async(self._core.wait(port, timeout_ms))


async def _async(awaitable: Awaitable[Any]) -> Any:
    try:
        return await awaitable
    except _native.SdkError as error:
        raise WasmerError(error.message, error.code) from error


def _sync(work: Callable[[], Any]) -> Any:
    try:
        return work()
    except _native.SdkError as error:
        raise WasmerError(error.message, error.code) from error


def _bytes(value: FileContents) -> bytes:
    return value.encode() if isinstance(value, str) else bytes(value)


def _timeout_ms(
    seconds: Optional[float],
    name: str = "timeout",
) -> Optional[int]:
    if seconds is None:
        return None
    if isinstance(seconds, bool) or not isinstance(seconds, (int, float)):
        raise WasmerError(
            f"`{name}` must be a finite non-negative number",
            "INVALID_ARGUMENT",
        )
    if not math.isfinite(seconds) or seconds < 0:
        raise WasmerError(
            f"`{name}` must be a finite non-negative number",
            "INVALID_ARGUMENT",
        )
    milliseconds = seconds * 1000
    if milliseconds > _UINT64_MAX:
        raise WasmerError(f"`{name}` is too large", "INVALID_ARGUMENT")
    return int(milliseconds)


def _integer(name: str, value: int, minimum: int, maximum: int) -> int:
    if (
        isinstance(value, bool)
        or not isinstance(value, int)
        or value < minimum
        or value > maximum
    ):
        raise WasmerError(
            f"`{name}` must be an integer between {minimum} and {maximum}, inclusive",
            "INVALID_ARGUMENT",
        )
    return value


def _optional_integer(
    name: str,
    value: Optional[int],
    minimum: int,
    maximum: int,
) -> Optional[int]:
    return None if value is None else _integer(name, value, minimum, maximum)


def _fetch_request(
    url: str,
    method: str,
    headers: Optional[Mapping[str, str]],
    body: Optional[FileContents],
) -> _native.RouteRequest:
    if not isinstance(url, str):
        raise WasmerError(
            "`url` must be a string, as in 'http://localhost:8080/'", "INVALID_ARGUMENT"
        )
    if not isinstance(method, str):
        raise WasmerError("`method` must be a string, as in 'POST'", "INVALID_ARGUMENT")
    if headers is None:
        headers = {}
    if not isinstance(headers, Mapping) or not all(
        isinstance(part, str) for header in headers.items() for part in header
    ):
        raise WasmerError(
            "`headers` must map names to values, as in {'accept': 'text/plain'}",
            "INVALID_ARGUMENT",
        )
    if body is not None and not isinstance(body, (str, bytes, bytearray, memoryview)):
        raise WasmerError("`body` must be bytes or a string", "INVALID_ARGUMENT")
    sent = [_native.HttpHeader(name=name, value=value) for name, value in headers.items()]
    # A string is text, as it is in a `Response`.
    if isinstance(body, str) and not any(name.lower() == "content-type" for name in headers):
        sent.append(
            _native.HttpHeader(name="content-type", value="text/plain; charset=utf-8")
        )
    return _native.RouteRequest(
        method=method.upper(),
        url=url,
        headers=sent,
        body=b"" if body is None else _bytes(body),
    )


def _network_layer(kind: str, layer: tuple) -> _native.NetworkLayer:
    if kind == "policy":
        allow, deny, resolve, connect, timeout, sniff = layer
        protocols = {
            "tls": _native.SniffProtocol.TLS,
            "http": _native.SniffProtocol.HTTP,
        }
        return _native.NetworkLayer.POLICY(
            lists=_native.PolicyLists(
                allow=None if allow is None else list(allow), deny=list(deny)
            ),
            functions=_native.PolicyFunctions(
                resolve=None if resolve is None else _ResolveHandler(resolve),
                connect=None if connect is None else _ConnectHandler(connect),
                timeout_ms=None if timeout is None else max(1, round(timeout * 1000)),
                sniff=None
                if sniff is None
                else [
                    _native.SniffedPort(port=port, protocol=protocols[protocol])
                    for port, protocol in sniff
                ],
            ),
        )
    return _native.NetworkLayer.ROUTES(
        routes=[
            _native.Route(
                host=host,
                target=_native.RouteTarget.URL(url=target)
                if isinstance(target, str)
                else _native.RouteTarget.HANDLER(handler=_RouteHandler(host, target)),
            )
            for host, target in layer
        ]
    )


def _network_options(
    network: Union[Network, NetworkPolicy, str],
    publish: Optional[Publish],
    auto_publish: Union[AutoPublish, str],
) -> _native.NetworkOptions:
    if isinstance(network, Network):
        exit = {
            "host": _native.NetworkExit.HOST,
            "offline": _native.NetworkExit.OFFLINE,
        }[network._exit]
        layers = [_network_layer(kind, layer) for kind, layer in network._layers]
    else:
        try:
            mode = NetworkPolicy(network)
        except ValueError as error:
            raise WasmerError(
                "`network` must be a network of `wasmer_sdk.net`, 'disabled' or 'host'",
                "INVALID_ARGUMENT",
            ) from error
        exit = (
            _native.NetworkExit.HOST
            if mode is NetworkPolicy.HOST
            else _native.NetworkExit.DISABLED
        )
        layers = []
    try:
        mirrored = AutoPublish(auto_publish)
    except ValueError as error:
        raise WasmerError(
            "`auto_publish` must be 'off', 'same' or 'loopback'", "INVALID_ARGUMENT"
        ) from error
    return _native.NetworkOptions(
        exit=exit,
        layers=layers,
        publish=[
            _published_port(host, guest) for host, guest in (publish or {}).items()
        ],
        auto_publish={
            AutoPublish.OFF: _native.AutoPublishMode.OFF,
            AutoPublish.SAME: _native.AutoPublishMode.SAME,
            AutoPublish.LOOPBACK: _native.AutoPublishMode.LOOPBACK,
        }[mirrored],
    )


def _published_port(
    host: Union[str, int], guest: Union[int, str]
) -> _native.PublishedPort:
    if isinstance(host, int) and not isinstance(host, bool):
        host = f"127.0.0.1:{_integer('publish', host, 1, 65535)}"
    if not isinstance(host, str):
        raise WasmerError(
            "a `publish` key is a host address, as in '127.0.0.1:8080', or a port",
            "INVALID_ARGUMENT",
        )
    udp = False
    if isinstance(guest, str):
        port, slash, protocol = guest.partition("/")
        if not port.isascii() or not port.isdigit() or protocol not in ("tcp", "udp", ""):
            raise WasmerError(
                f"`publish`: `{guest}` is not a guest port, as in 80 or '53/udp'",
                "INVALID_ARGUMENT",
            )
        if slash and not protocol:
            raise WasmerError(
                f"`publish`: `{guest}` names no protocol after `/`", "INVALID_ARGUMENT"
            )
        guest, udp = int(port), protocol == "udp"
    return _native.PublishedPort(
        host=host,
        guest_port=_integer("publish", guest, 1, 65535),
        udp=udp,
    )


def _output(value: _native.ProcessOutput) -> Output:
    reasons = {
        _native.ProcessExitReason.EXITED: ExitReason.EXITED,
        _native.ProcessExitReason.TERMINATED: ExitReason.TERMINATED,
        _native.ProcessExitReason.TIMEOUT: ExitReason.TIMEOUT,
        _native.ProcessExitReason.UNKNOWN: ExitReason.UNKNOWN,
    }
    return Output(
        exit_code=value.exit_code,
        reason=reasons[value.reason],
        stdout=CapturedOutput(value.stdout, value.stdout_truncated),
        stderr=CapturedOutput(value.stderr, value.stderr_truncated),
    )


def _file_kind(value: _native.FileKind) -> str:
    return "directory" if value is _native.FileKind.DIRECTORY else "file"


def _describe_exit(output: Output) -> str:
    if output.reason is ExitReason.TERMINATED:
        base = "process was terminated before completing"
    elif output.reason is ExitReason.TIMEOUT:
        base = "process timed out"
    else:
        base = f"process exited unsuccessfully with status {output.exit_code}"
    excerpt = output.stderr.bytes[-512:].decode("utf-8", "replace").strip()
    return f"{base}\nstderr: {excerpt}" if excerpt else base
