"""End-to-end in-guest requests, plus host-side package resolution failures."""

import json
from pathlib import Path

import pytest
import wheels
from wasix_image import python_image


@pytest.fixture(scope="module")
def responses(fixtures, cache):
    library = Path(__file__).with_name("guest_web.py").read_text().split('if __name__ == "__main__":')[0]
    check = """
import fastapi, starlette, pydantic_core

async def check(app):
    valid = {"label":"λ🌱","values":[2,-3,8]}
    async with client(app) as session:
        results = []
        for payload in (valid, {"label":"x","values":[True]}, {**valid,"extra":0}, {"label":"x","values":[]}):
            r = await session.post("/total", json=payload)
            results.append([r.status_code, r.json()])
        broken = await session.post("/total", content=b"{", headers={"content-type":"application/json"})
        results.append([broken.status_code, broken.json()])
        results.append((await session.get("/total")).status_code)
        results.append((await session.get("/missing")).status_code)
        last = await session.post("/total", json={"label":"fresh","values":[-8]})
        results.append([last.status_code, last.json(), last.headers["content-type"]])
        return results

async def verify():
    print(json.dumps([[fastapi.__version__, starlette.__version__, pydantic_core.__version__],
                      await check(fast), await check(star)]))

asyncio.run(verify())
"""
    with python_image("web", fixtures, cache) as run:
        return json.loads(run(library + check))


def test_versions(responses):
    assert responses[0] == ["0.168.1", "1.10.0", "2.46.4"]


@pytest.mark.parametrize("index", [1, 2], ids=["fastapi", "starlette"])
def test_asgi(responses, index):
    invalid = [422, {"error": "invalid batch"}]
    assert responses[index] == [
        [200, {"label": "λ🌱", "total": 7}],
        invalid,
        invalid,
        invalid,
        invalid,
        405,
        404,
        [200, {"label": "fresh", "total": -8}, "application/json"],
    ]


def test_bad_parent(monkeypatch):
    monkeypatch.setattr(wheels, "manifest", lambda k: {"runtime": "b" if k == "a" else "a"})
    with pytest.raises(ValueError, match="cyclic bundle"):
        wheels.assets("a")


def test_conflicting_versions(monkeypatch):
    monkeypatch.setattr(
        wheels,
        "manifest",
        lambda k: {"runtime": "b", "x-1-py3-none-any.whl": {}} if k == "a" else {"x-2-py3-none-any.whl": {}},
    )
    with pytest.raises(ValueError, match="duplicate package x"):
        wheels.assets("a")
