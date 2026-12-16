# Call FastAPI or Flask in the Python sandbox

Prepare the [SDK and fixtures](README.md) and run these commands in this directory.
Only the first command may fetch packages.

```sh
python wheels.py bridge "$WASMER_RL_WHEELS"
python -I -B -m pytest -p no:cacheprovider test_bridge_image.py
```

Choose a literal ASCII path once. Each POST supplies up to 32,768 bytes.
The result starts with two big-endian status bytes followed by at most
32,766 body bytes. Read the status even when an application returns an
error page. The example binds two real applications to the same path.

```python
import os
from pathlib import Path
from wasix_image import python_image

source = Path("guest_bridge.py").read_text() + Path("bridge_apps.py").read_text()
source += """
import sys
post = asgi_post(fast, "/echo")
other = wsgi_post(flask, "/echo")
body = sys.stdin.buffer.read()
status_and_body = post(body)
assert status_and_body == other(body)
sys.stdout.buffer.write(status_and_body)
"""
with python_image("bridge", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
    reply = run(source, b"\x00\xff")
    assert int.from_bytes(reply[:2], "big") == 201 and reply[2:] == b"\x00\xff"
```

Both adapters set the content type to `application/octet-stream` and provide a
fresh request context. App globals still persist. Only status and body cross
the interface. There is no listener, header forwarding or query parsing.
The ASGI handler has to finish on this turn. It rejects suspension and
trailers. Initialize lifespan services separately. WSGI closes the response
iterable even on errors. A reply that exceeds the bound fails after the
handler ran, so retrying a state-changing request can repeat its effects.
