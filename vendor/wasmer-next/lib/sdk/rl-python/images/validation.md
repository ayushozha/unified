# Strict data validation inside the sandbox

Use the [installed SDK and fixture directory](README.md). Prepare the
packages from this directory before disconnecting the runner.

```sh
python wheels.py validation "$WASMER_RL_WHEELS"
python -I -B -m pytest -p no:cacheprovider test_validation_image.py
```

The [package list](validation.json) pins Pydantic 2.13.4 and the compiled
pydantic-core 2.46.4 from the [WASIX index](https://python-registry.wasmer.app/all/simple/pydantic-core/).
CPython cannot load extension modules from a zip import. The loader checks
each length and digest on the host and extracts these wheels inside the
private guest. Never install the WASIX wheels into the host interpreter.

```python
import os
from wasix_image import python_image

source = """
import sys
from pydantic import BaseModel, ConfigDict, Field

class Record(BaseModel):
    model_config = ConfigDict(strict=True, extra="forbid")
    count: int = Field(ge=0)

print(Record.model_validate_json(sys.stdin.buffer.read()).model_dump_json())
"""
with python_image("validation", os.environ["WASMER_TEST_FILES"], os.environ["WASMER_RL_WHEELS"]) as run:
    assert run(source, b'{"count":3}') == b'{"count":3}\n'
```

Use [strict models](https://docs.pydantic.dev/latest/concepts/models/) for
typed input. Catch validation errors inside the guest to return field
locations and error codes. Exclude raw input from error reports when it can
contain private data. Reuse a [TypeAdapter](https://docs.pydantic.dev/latest/concepts/type_adapter/)
for repeated checks of the same schema within one interpreter. From the
repository root, run `python3 benchmarks/wlk/wasix_validation.py` to compare
the two paths with identical valid and invalid inputs.
