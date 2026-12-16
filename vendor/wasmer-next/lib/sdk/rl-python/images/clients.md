# Private TLS and WebSocket clients

Prepare the [SDK and fixtures](README.md) and put the OpenSSL command
on the host PATH. Use a private test workspace. This image inherits
[the web stack](web.md) and adds requests, urllib3, aiohttp and websockets.

```sh
python wheels.py clients "$WASMER_RL_WHEELS"
python -I -B -m pytest -p no:cacheprovider test_clients_image.py
```

The runner defaults to no sockets. With `loopback=True`, the interpreter has
a private network inside its own sandbox. The server chooses an unused
loopback port. No host listener or public network is required. The fixture
generates a one-day test certificate and a disposable test key for this
server. Never use a real server credential here.

```python
import json
import os
from pathlib import Path
from tls_fixture import payload
from wasix_image import python_image

value = b"binary\0data".hex()
with python_image("clients", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"],
                  loopback=True) as run:
    output = run(Path("guest_clients.py").read_text(), payload(data=value))
    assert json.loads(output) == [value] * 5
```

The four HTTPS clients and one secure WebSocket client trust the generated
certificate for this server only. The test also attempts untrusted connections
and a handshake for the wrong hostname. It checks that retrying with the
correct trust settings returns the original bytes.

Use `python3 benchmarks/wlk/wasix_clients.py` in the repository root to
compare opening a TLS connection for each request and reusing one connection.
The driver counts the actual TLS objects and verifies each response.
