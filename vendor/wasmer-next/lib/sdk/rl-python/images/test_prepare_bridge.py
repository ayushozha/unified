"""The native wheel mount is built only from checked archives, in a fresh directory."""

import hashlib
import io
import zipfile

import prepare_bridge
import pytest


def archive(tmp_path, monkeypatch, member):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as wheel:
        wheel.writestr(member, b"sample")
    wheel = tmp_path / "sample.whl"
    wheel.write_bytes(data.getvalue())
    entry = {"size": data.tell(), "sha256": hashlib.sha256(data.getvalue()).hexdigest()}
    monkeypatch.setattr(prepare_bridge, "assets", lambda name: {wheel.name: entry})
    return wheel


def test_single_install(tmp_path, monkeypatch):
    archive(tmp_path, monkeypatch, "app/data.txt")
    mount = prepare_bridge.install(tmp_path, tmp_path)
    assert (mount / "app/data.txt").read_bytes() == b"sample"
    with pytest.raises(FileExistsError):
        prepare_bridge.install(tmp_path, tmp_path)


@pytest.mark.parametrize("name", ["../invalid", "/outside", "a\\b"])
def test_discard_invalid(tmp_path, monkeypatch, name):
    archive(tmp_path, monkeypatch, name)
    with pytest.raises(ValueError, match="invalid wheel member"):
        prepare_bridge.install(tmp_path, tmp_path)
    assert not (tmp_path / "bridge-wheels").exists()
    assert not (tmp_path / "invalid").exists()


def test_reject_corrupt_wheel(tmp_path, monkeypatch):
    archive(tmp_path, monkeypatch, "sample").write_bytes(b"changed")
    with pytest.raises(ValueError, match="digest mismatch"):
        prepare_bridge.install(tmp_path, tmp_path)
    assert not (tmp_path / "bridge-wheels").exists()


def test_bundle_mounts_are_separate(tmp_path, monkeypatch):
    archive(tmp_path, monkeypatch, "model/stream.py")
    first = prepare_bridge.install(tmp_path, tmp_path)
    second = prepare_bridge.install(tmp_path, tmp_path, "chronolab")
    assert first != second
    assert (second / "model/stream.py").read_bytes() == b"sample"
    with pytest.raises(ValueError, match="bundle name"):
        prepare_bridge.install(tmp_path, tmp_path, "../elsewhere")
