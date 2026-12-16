# Verify HTTPS from a WASIX guest to a single host port

Prepare the [client image](clients.md). Set `WASMER_RL_CLI` to the absolute
path of the Wasmer 8 CLI built from this checkout. Run this check on an
isolated development machine that allows a temporary loopback listener.

```sh
python -I -B -m pytest -p no:cacheprovider test_egress_image.py
```

The check starts a private TLS echo server and a second listener on a
different, excluded port. The client must receive a permission error on
the excluded port. Each successful transfer is checked against the original
bytes at both ends.

```python
from host_egress import exercise

data = [b"hello", b"binary\0value"]
for name in ("httpx", "aiohttp"):
    times, answers = exercise(name, data)
    assert answers == [value.hex() for value in data]
    assert len(times) == len(data)
```

Package resolution uses `--offline` and a temporary local registry.
The separate `--net-allow` rule permits a single TCP endpoint on the host.
The server certificate covers the gateway address as seen by the guest.
The SDK checks policy after translating it to the host loopback address.
Only the public certificate goes to the guest. This controlled test does
not grant the standard Python sandbox any new network access.

Run `python3 benchmarks/wlk/wasix_egress.py` at the repository root for
HTTPX and aiohttp measurements. They cover the path to this local test
server. Public DNS, the Internet and account-based services are outside
this check.
