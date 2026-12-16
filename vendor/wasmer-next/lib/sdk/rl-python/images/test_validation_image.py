"""Pydantic must validate and serialize in the guest with the compiled core loaded."""

import json

import pytest
from wasix_image import python_image
from wheels import NATIVE_SUFFIX, assets, wheel_source


@pytest.fixture(scope="module")
def validate(fixtures, cache):
    with python_image("validation", fixtures, cache) as run:
        yield run


def test_pydantic_uses_wasix_extension(validate):
    result = validate("""
import json, pydantic, pydantic_core
from pydantic_core import _pydantic_core as core
with open(core.__file__, 'rb') as f:
    magic = f.read(4)
print(json.dumps([pydantic.__version__, pydantic_core.__version__, core.__file__, magic.hex()]))
""")
    package, version, path, magic = json.loads(result)
    assert (package, version) == ("2.13.4", "2.46.4")
    assert path.endswith("wasm32-wasi.so") and magic == "0061736d"


def test_strict_model_and_invalid_json(validate):
    rows = [
        {"text": "λ", "counts": [0, 255]},
        {"text": "wrong", "counts": ["1", False, -1, 256], "extra": True},
        {"counts": []},
    ]
    output = validate(
        """
import json, sys
from typing import Annotated
from pydantic import BaseModel, ConfigDict, Field, TypeAdapter, ValidationError
class Row(BaseModel):
    model_config = ConfigDict(extra="forbid", strict=True)
    text: str
    counts: list[Annotated[int, Field(ge=0, le=255)]] = Field(min_length=1)

adapter = TypeAdapter(Row)
out = []
lines = sys.stdin.buffer.read().splitlines()
for line in lines + lines[:1]:
    try:
        out.append(adapter.validate_json(line).model_dump(mode="json"))
    except ValidationError as exc:
        out.append(sorted([e["loc"], e["type"]] for e in exc.errors(include_input=False, include_url=False)))
print(json.dumps(out))
""",
        b"\n".join(json.dumps(r).encode() for r in rows) + b"\n{\n",
    )
    assert json.loads(output) == [
        rows[0],
        [
            [["counts", 0], "int_type"],
            [["counts", 1], "int_type"],
            [["counts", 2], "greater_than_equal"],
            [["counts", 3], "less_than_equal"],
            [["extra"], "extra_forbidden"],
        ],
        [[["counts"], "too_short"], [["text"], "missing"]],
        [[[], "json_invalid"]],
        rows[0],
    ]


def test_native_source_is_exact():
    name, record = next((n, r) for n, r in assets("validation").items() if n.endswith(NATIVE_SUFFIX))
    assert wheel_source(name, record["url"])
    assert not wheel_source(name, record["url"].replace("wasmer.app", "invalid.example"))
    assert not wheel_source(name, record["url"] + "?another")
    other = name.replace("cp313", "cp314")
    assert not wheel_source(other, record["url"].replace("cp313", "cp314"))
