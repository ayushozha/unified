"""Executed only by the offline guest Python command."""

import contextlib
import sys

if sys.platform != "wasix":
    raise RuntimeError("WASIX guest required")

source = sys.argv.pop()
reader = sys.stdin.buffer
writer = sys.stdout.buffer


def send(data):
    writer.write(len(data).to_bytes(4, "little"))
    writer.write(data)
    writer.flush()


def external_lookup(name, data=b""):
    if not isinstance(name, str) or not name or "\0" in name or not isinstance(data, bytes):
        raise TypeError("expected a tool name and bytes")
    send(name.encode() + b"\0" + data)
    size = reader.read(4)
    if len(size) != 4:
        raise EOFError("missing tool reply")
    frame = reader.read(int.from_bytes(size, "little"))
    if frame[:1] == b"v":
        return frame[1:]
    if frame == b"m":
        raise NameError(name)
    raise RuntimeError("tool failed")


scope = {"__name__": "__main__", "external_lookup": external_lookup}
with contextlib.redirect_stdout(sys.stderr):
    exec(compile(source, "<guest>", "exec"), scope)  # noqa: S102 - guest interpreter only
output = scope["result"]
if not isinstance(output, bytes):
    raise TypeError("result must be bytes")
send(b"\0" + output)
