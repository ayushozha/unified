"""Checksum-pinned local benchmark inputs. Only prepare() accesses the network."""

import hashlib
import json
import os
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from urllib.request import urlopen

IMAGES = Path(__file__).resolve().parents[2] / "vendor/wasmer-next/lib/sdk/rl-python/images"
sys.path.insert(0, str(IMAGES))


@dataclass(frozen=True)
class Asset:
    name: str
    url: str
    size: int
    sha256: str

    def _check(self, stream):
        data = stream.read(self.size + 1)
        if len(data) != self.size or hashlib.sha256(data).hexdigest() != self.sha256:
            raise ValueError(f"size or digest mismatch for {self.name}")
        return data

    def read(self, cache):
        with (cache / self.name).open("rb") as stream:
            return self._check(stream)

    def prepare(self, cache):
        if not self.url.startswith("https://") or Path(self.name).name != self.name:
            raise ValueError("invalid asset")
        cache.mkdir(parents=True, exist_ok=True)
        dest = cache / self.name
        if dest.exists():
            self.read(cache)
            return
        with urlopen(self.url, timeout=60) as response:
            data = self._check(response)
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
            try:
                tmp.write(data)
                tmp.close()
                os.replace(tmp.name, dest)
            finally:
                Path(tmp.name).unlink(missing_ok=True)


def unique_fields(pairs):
    fields = dict(pairs)
    if len(fields) != len(pairs):
        raise ValueError("duplicate JSON field")
    return fields


def read_predictions(stream, ids, *, limit, key="unique_id"):
    """Read a full split exactly once per ID. Preserve input-independent order."""
    expected = dict.fromkeys(ids)
    for _ in range(len(expected)):
        line = stream.readline(limit + 1)
        if not line or len(line) > limit:
            raise ValueError("missing or oversized prediction")
        row = json.loads(line.decode("utf-8"), object_pairs_hook=unique_fields)
        ident = row.get(key) if isinstance(row, dict) else None
        if not isinstance(ident, str) or ident not in expected or expected[ident] is not None:
            raise ValueError("unknown or duplicate prediction ID")
        expected[ident] = row
    if stream.read(1):
        raise ValueError("extra predictions")
    return list(expected.values())


def grade_batches(execute, guest, pairs, batch, *, maximum, allow_unscored=False):
    if not 1 <= batch <= maximum or not pairs:
        raise ValueError("empty or invalid batch")
    source = guest.read_text()
    results = []
    for pos in range(0, len(pairs), batch):
        chunk = pairs[pos : pos + batch]
        outputs = json.loads(execute(source, json.dumps(chunk, allow_nan=False).encode()))
        if (
            not isinstance(outputs, list)
            or len(outputs) != len(chunk)
            or not all(type(v) is bool or (allow_unscored and v is None) for v in outputs)
        ):
            raise RuntimeError("unexpected grader output")
        results.extend(outputs)
    return results
