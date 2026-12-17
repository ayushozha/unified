"""Offline export, canonical input validation and restored WASIX execution."""

import hashlib
import tarfile
from pathlib import Path

import pytest

import mirror
import wheels


def pin(data):
    return {"sha256": hashlib.sha256(data).hexdigest(), "size": len(data)}


@pytest.fixture
def local(monkeypatch, tmp_path):
    payload = {"agent.webc": b"runtime", "math.whl": b"wheel", "not-listed": b"outside"}
    for name, data in payload.items():
        (tmp_path / name).write_bytes(data)
    layers = {
        "base": {"agent.webc": pin(payload["agent.webc"])},
        "extra": {"runtime": "base", "math.whl": pin(payload["math.whl"])},
    }
    monkeypatch.setattr(wheels, "manifest", lambda name: dict(layers[name]))
    monkeypatch.setattr(wheels, "urlopen", lambda *args, **kwargs: pytest.fail("network access"))
    monkeypatch.setattr(mirror, "CHUNK", 2)
    output = tmp_path / "bundle.tar"
    mirror.pack(["extra", "base"], tmp_path, tmp_path, output)
    return output


def test_reproducible_across_order_and_source_metadata(local, tmp_path):
    duplicate = tmp_path / "other.tar"
    (tmp_path / "agent.webc").chmod(0o700)
    mirror.pack(["base", "extra", "base"], tmp_path, tmp_path, duplicate)
    assert duplicate.read_bytes() == local.read_bytes()
    with tarfile.open(local) as archive:
        assert archive.getnames() == ["wheels/agent.webc", "wheels/math.whl"]
        assert all(f.isreg() and f.mode == 0o600 and f.mtime == 0 for f in archive.getmembers())
        assert archive.extractfile("wheels/math.whl").read() == b"wheel"
    mirror.read_archive(["extra"], local)
    root = tmp_path / "restored"
    mirror.install(["extra"], local, root)
    assert sorted(p.name for p in (root / "wheels").iterdir()) == ["agent.webc", "math.whl"]
    assert (root / "wheels/math.whl").read_bytes() == b"wheel"
    assert root.stat().st_mode & 0o077 == 0


@pytest.mark.parametrize("location", [0, 156, 512, 519, 1024, 1536, 2048, -1])
def test_altered_header_data_padding_and_trailer_leave_no_output(local, tmp_path, location):
    data = bytearray(local.read_bytes())
    data[location] ^= 1
    local.write_bytes(data)
    before = set(tmp_path.iterdir())
    with pytest.raises(ValueError):
        mirror.install(["extra"], local, tmp_path / "cache")
    assert set(tmp_path.iterdir()) == before


@pytest.mark.parametrize(
    "transform",
    [lambda data: data[:515], lambda data: data[:-1], lambda data: data + bytes(1), lambda data: data + data],
)
def test_partial_and_trailing_inputs(local, tmp_path, transform):
    local.write_bytes(transform(local.read_bytes()))
    with pytest.raises(ValueError):
        mirror.install(["extra"], local, tmp_path / "cache")
    assert not (tmp_path / "cache").exists()


@pytest.mark.parametrize("kind", [tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.DIRTYPE])
def test_require_regular_members(local, kind):
    entry = tarfile.TarInfo("wheels/agent.webc")
    entry.type = kind
    entry.linkname = "wheels/math.whl"
    local.write_bytes(entry.tobuf() + local.read_bytes()[512:])
    with pytest.raises(ValueError, match="header"):
        mirror.read_archive(["extra"], local)


def test_wrong_selection_and_conflicting_pins(local, monkeypatch):
    with pytest.raises(ValueError):
        mirror.read_archive(["base"], local)
    with pytest.raises(ValueError):
        mirror.inventory([])
    monkeypatch.setattr(mirror, "assets", lambda name: {"a.webc": pin(name.encode())})
    with pytest.raises(ValueError, match="conflicting"):
        mirror.inventory(["one", "two"])


@pytest.mark.parametrize(
    "name", ["../f.webc", "/f.webc", "a/b.webc", r"a\b.webc", "./f.webc", "file:part.webc"]
)
def test_unusable_manifest_name(name, monkeypatch):
    monkeypatch.setattr(mirror, "assets", lambda _: {name: pin(b"x")})
    with pytest.raises(ValueError, match="manifest path"):
        mirror.inventory(["x"])


def test_do_not_publish_partial_files_or_replace_existing_paths(local, tmp_path):
    prior = local.read_bytes()
    with pytest.raises(FileExistsError):
        mirror.pack(["base"], tmp_path, tmp_path, local)
    assert local.read_bytes() == prior
    target = tmp_path / "installed"
    target.mkdir()
    with pytest.raises(FileExistsError):
        mirror.install(["extra"], local, target)
    dangling = tmp_path / "elsewhere"
    dangling.symlink_to(tmp_path / "absent")
    with pytest.raises(FileExistsError):
        mirror.install(["extra"], local, dangling)
    member = tmp_path / "math.whl"
    member.write_bytes(b"wrong")
    before = set(tmp_path.iterdir())
    with pytest.raises(ValueError, match="digest"):
        mirror.pack(["extra"], tmp_path, tmp_path, tmp_path / "absent")
    assert set(tmp_path.iterdir()) == before
    member.unlink()
    member.symlink_to(tmp_path / "not-listed")
    with pytest.raises(ValueError, match="regular"):
        mirror.pack(["extra"], tmp_path, tmp_path, tmp_path / "absent")


def test_real_restored_guests(tmp_path, cache, fixtures, monkeypatch):
    from shell_image import shell_image
    from wasix_image import python_image

    monkeypatch.setattr(wheels, "urlopen", lambda *args, **kwargs: pytest.fail("network access"))
    bundles = [f.stem for f in Path(mirror.__file__).parent.glob("*.json")]
    archive = tmp_path / "offline.tar"
    target = tmp_path / "new"
    mirror.pack(bundles, cache, fixtures, archive)
    mirror.install(bundles, archive, target)
    with python_image("math", target / "fixtures", target / "wheels") as run:
        assert run("import sympy; print(sympy.factorial(7))") == b"5040\n"
    with python_image("chronolab", target / "fixtures", target / "wheels") as run:
        assert run("import pandas as pd; print(pd.Series([1,2,3]).sum())") == b"6\n"
    with shell_image(target / "wheels", commands=("git", "dash")) as guest:
        response = guest.exec("dash", "-c", "printf restored")
        assert response["code"] == 0 and response["stdout"] == b"restored"
