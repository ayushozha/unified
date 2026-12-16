"""Verify real offline Git transactions, object bytes and failure isolation."""

import hashlib

import pytest
from shell_image import shell_image


def invoke(guest, *args, stdin=b"", code=0):
    result = guest.exec(*args, stdin=stdin)
    assert result["reason"] == "exited" and result["code"] == code, result
    assert not result["stdout_truncated"] and not result["stderr_truncated"]
    if code == 0:
        assert not result["stderr"], result
    return result["stdout"]


def blob(payload):
    return (
        hashlib.sha1(f"blob {len(payload)}\0".encode() + payload, usedforsecurity=False).hexdigest().encode()
    )


@pytest.fixture(scope="module")
def guest(cache):
    with shell_image(cache, commands=("dash", "git"), timeout_ms=90_000) as session:
        yield session


def test_bytes_and_streams(guest):
    assert invoke(guest, "git", "--version") == b"git version 2.56.1\n"
    for data in (b"", b"hello\n", b"\0\xff\n" * 40000):
        expected = blob(data) + b"\n"
        assert invoke(guest, "git", "hash-object", "--stdin", stdin=data) == expected
        assert invoke(guest, "dash", "-ec", "cat | git hash-object --stdin", stdin=data) == expected


def test_worktree_index_and_history(guest):
    def git(*args, code=0):
        return invoke(guest, "git", *args, code=code)

    git("init", "--template=", "-q", "--initial-branch=main")
    git("config", "user.name", "Offline")
    git("config", "user.email", "offline@example.invalid")
    name = "-two words"
    data = b"first\n"
    invoke(guest, "dash", "-ec", 'cat > "$1"; printf hidden > .hidden', "test", name, stdin=data)
    git("add", "--", name, ".hidden")
    assert blob(data) in git("ls-files", "--stage", "--", name)
    assert b"+first\n" in git("diff", "--cached", "--", name)
    git("commit", "-qm", "initial")
    assert git("log", "-1", "--format=%s") == b"initial\n"
    assert git("show", "HEAD:.hidden") == b"hidden"
    assert git("show", "HEAD:" + name) == data
    git("switch", "-q", "-c", "topic")
    invoke(guest, "dash", "-ec", 'cat > "$1"', "test", name, stdin=b"later\n")
    assert git("status", "--porcelain", "-z") == b" M -two words\0"
    assert b"-first\n+later" in git("diff", "--exit-code", "--", name, code=1)
    git("restore", "--", name)
    assert invoke(guest, "cat", "--", name) == data
    git("add", "--", "does-not-exist", code=128)
    assert git("status", "--porcelain") == b""
    assert git("branch", "--show-current") == b"topic\n"
    assert git("fsck", "--full") == b""


def test_private_repositories_and_archive_integrity(cache, tmp_path):
    with shell_image(cache, commands=("git",), timeout_ms=90_000) as other:
        assert other.exec("git", "rev-parse", "--git-dir")["code"] == 128
    for p in cache.glob("*.webc"):
        if p.name != "git.webc":
            (tmp_path / p.name).symlink_to(p)
    (tmp_path / "git.webc").write_bytes(b"untrusted")
    with pytest.raises(ValueError, match="digest"):
        shell_image(tmp_path, commands=("git",))
