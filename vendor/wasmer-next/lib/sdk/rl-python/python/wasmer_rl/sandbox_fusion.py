"""Run SandboxFusion Python requests in fresh offline WASIX sandboxes."""

import base64
import hashlib
import json
import math
from pathlib import PurePosixPath
from time import monotonic

from sandbox_fusion import RunCodeRequest, RunCodeResponse
from sandbox_fusion.models import CommandRunResult

from .config import WorldConfig

MAX_TIMEOUT = 60
MAX_SOURCE = 64 * 1024
MAX_OUTPUT = 1024 * 1024
MAX_FILES = 32
MAX_FILE_BYTES = MAX_OUTPUT // 2

# Both helpers run in isolated guest interpreters. Never open a user's file on the host.
_UPLOAD = """
import base64, json, sys
from pathlib import Path
for name, content in json.load(sys.stdin).items():
    path = Path(name)
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("xb") as out:
        out.write(base64.b64decode(content, validate=True))
"""
_DOWNLOAD = """
import base64, json, sys
from pathlib import Path
names, available = json.load(sys.stdin)
root = Path.cwd().resolve()
files = {}
for name in names:
    path = Path(name).resolve(strict=True)
    if not path.is_relative_to(root) or not path.is_file():
        raise ValueError("invalid output")
    with path.open("rb") as stream:
        data = stream.read(available + 1)
    available -= len(data)
    if available < 0:
        raise ValueError("file output limit")
    files[name] = base64.b64encode(data).decode("ascii")
print(json.dumps(files))
"""


def _validate(request: RunCodeRequest) -> int:
    if request.language != "python":
        raise ValueError("only Python is available")
    if not 0 < request.run_timeout <= MAX_TIMEOUT:
        raise ValueError("invalid run_timeout")
    if not math.isfinite(request.compile_timeout) or request.compile_timeout <= 0:
        raise ValueError("invalid compile_timeout")
    if "\0" in request.code or len(request.code.encode()) > MAX_SOURCE:
        raise ValueError("invalid source")
    if len((request.stdin or "").encode()) > MAX_OUTPUT:
        raise ValueError("input limit exceeded")
    names = [*request.files, *request.fetch_files]
    if len(names) > MAX_FILES or len(set(request.fetch_files)) != len(request.fetch_files):
        raise ValueError("invalid file count")
    for name in names:
        path = PurePosixPath(name)
        if (
            not path.parts
            or str(path) != name
            or path.is_absolute()
            or ".." in path.parts
            or "\\" in name
            or "\0" in name
            or len(name.encode()) > 255
        ):
            raise ValueError("expected a relative workspace path")
        if any(str(parent) in request.files for parent in path.parents):
            raise ValueError("a file cannot also be a directory")
    remaining = MAX_FILE_BYTES
    for data in request.files.values():
        if data is None or len(data) > 4 * ((remaining + 2) // 3):
            raise ValueError("invalid upload or file limit exceeded")
        remaining -= len(base64.b64decode(data, validate=True))
        if remaining < 0:
            raise ValueError("file limit exceeded")
    return math.ceil(request.run_timeout * 1000)


def _transfer(guest, script, payload):
    result = guest.exec("python", "-I", "-B", "-c", script, stdin=json.dumps(payload).encode())
    if (
        result["code"]
        or result["reason"] != "exited"
        or result["stdout_truncated"]
        or result["stderr_truncated"]
    ):
        raise RuntimeError("file transfer failed")
    return result["stdout"]


class PythonRunner:
    """Use an operator-pinned WebC. A caller cannot change the runtime or its permissions."""

    def __init__(self, package: bytes, sha256: str):
        if not isinstance(package, bytes) or not package or hashlib.sha256(package).hexdigest() != sha256:
            raise ValueError("unexpected Python package digest")
        self._package = package
        grants = {"package_sha256": [sha256], "commands": ["python"], "stdin": True, "workspace": True}
        self._config = WorldConfig(
            timeout_ms=MAX_TIMEOUT * 1000, output_bytes=MAX_OUTPUT, manifest=json.dumps(grants)
        )

    def run(self, request: RunCodeRequest) -> RunCodeResponse:
        timeout_ms = _validate(request)
        files = {}
        try:
            with self._config.sandbox([self._package]) as guest:
                if request.files:
                    _transfer(guest, _UPLOAD, request.files)
                start = monotonic()
                output = guest.exec(
                    "python",
                    "-B",
                    "-c",
                    request.code,
                    stdin=(request.stdin or "").encode(),
                    timeout_ms=timeout_ms,
                )
                elapsed = monotonic() - start
                if request.fetch_files and output["reason"] == "exited" and output["code"] == 0:
                    files = json.loads(_transfer(guest, _DOWNLOAD, [request.fetch_files, MAX_FILE_BYTES]))
        except (RuntimeError, OSError, ValueError):
            return RunCodeResponse(status="SandboxError", message="sandbox or file operation failed")

        status, message = "Finished", ""
        if output["reason"] == "timeout":
            status, message = "TimeLimitExceeded", "command deadline exceeded"
        elif output["stdout_truncated"] or output["stderr_truncated"]:
            status, message = "Error", "command output limit exceeded"
        elif output["reason"] != "exited":
            status, message = "Error", "command did not exit normally"
        result = CommandRunResult(
            status=status,
            execution_time=elapsed,
            return_code=output["code"],
            stdout=output["stdout"].decode(errors="replace"),
            stderr=output["stderr"].decode(errors="replace"),
        )
        success = status == "Finished" and result.return_code == 0
        return RunCodeResponse(
            status="Success" if success else "Failed", message=message, run_result=result, files=files
        )
