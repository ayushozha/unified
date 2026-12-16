# Check an ASGI application inside WASIX

Use the [installed SDK and fixtures](README.md) and run the following commands
in this directory. Only the preparation command may download packages.

```sh
python wheels.py web "$WASMER_RL_WHEELS"
python -I -B -m pytest -p no:cacheprovider test_web_image.py
```

[guest_web.py](guest_web.py) exposes the same calculation through FastAPI and
Starlette. The example accepts one JSON object, then returns an HTTP status
and response body. A batch has a nonempty text label and one to 256 integers.
Validation failures return a generic error without reflecting the request.

```python
import json
import os
from pathlib import Path
from wasix_image import python_image

source = Path("guest_web.py").read_text()
with python_image("web", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
    result = run(source, b'{"label":"batch","values":[5,-2]}')
    assert json.loads(result) == [200, {"label":"batch","total":3}]
```

The guest uses [HTTPX ASGITransport](https://www.python-httpx.org/advanced/transports/)
to call the application in its own interpreter. The client does not open a
port or use proxy settings. Neither app requires a lifespan hook. Applications
with startup or shutdown handlers must run those separately.

The [web manifest](web.json) inherits the verified [Pydantic packages](validation.json)
and their interpreter. Keep one version per package along the parent chain.
Run `python3 benchmarks/wlk/wasix_web.py` from the repository root to compare
framework request times. Host transport, TCP and TLS are outside that test.
