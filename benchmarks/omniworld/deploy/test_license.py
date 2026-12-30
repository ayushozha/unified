"""Use an independently generated key, real signatures and the actual worker when available."""

import os
import stat
import subprocess
from pathlib import Path
from unittest.mock import patch

import issue_license
import pytest
import static_worker

NAME = "lab.west_1"
TARGET = "aarch64-unknown-linux-gnu"


def keys(base, algorithm="Ed25519"):
    private, public = base / "issuer.pem", base / "issuer.pub"
    subprocess.run(["openssl", "genpkey", "-algorithm", algorithm, "-out", private], check=True)
    subprocess.run(["openssl", "pkey", "-in", private, "-pubout", "-out", public], check=True)
    return private, public


@pytest.mark.parametrize("name", ["", "wrong\n", "not here", "?", "ö", "n" * 65])
def test_reject_deployment(name):
    with pytest.raises(ValueError, match="ASCII"):
        issue_license.check_deployment(name)


@pytest.mark.parametrize("start,end", [(-1, 1), (3, 3), (5, 4), (10, 2**64)])
def test_reject_interval(tmp_path, start, end):
    with pytest.raises(ValueError, match="UTC"):
        issue_license.issue(None, NAME, start, end, tmp_path / "output")


def test_issue_once_and_verify(tmp_path):
    private, public = keys(tmp_path)
    assert len(bytes.fromhex(issue_license.issuer_key(public))) == 32
    dest = tmp_path / "license"
    issue_license.issue(private, NAME, 1, 42, dest)
    assert stat.S_IMODE(dest.stat().st_mode) == 0o600
    with pytest.raises(FileExistsError):
        issue_license.issue(private, NAME, 1, 43, dest)
    data = dest.read_bytes()
    assert data[:-64] == b"unified-chronolab-v1\nlab.west_1\n1\n42\n"
    signature = tmp_path / "signature"
    signature.write_bytes(data[-64:])
    claims = tmp_path / "message"
    claims.write_bytes(data[:-64])
    subprocess.run(
        [
            "openssl",
            "pkeyutl",
            "-verify",
            "-pubin",
            "-inkey",
            public,
            "-rawin",
            "-sigfile",
            signature,
            "-in",
            claims,
        ],
        check=True,
    )


def test_reject_unrelated_key(tmp_path):
    _, public = keys(tmp_path, "X25519")
    with pytest.raises(ValueError, match="Ed25519"):
        issue_license.issuer_key(public)


def test_require_both_options(tmp_path):
    for key, deployment in [(tmp_path / "issuer", None), (None, NAME)]:
        with pytest.raises(ValueError, match="both"):
            static_worker.build(TARGET, key, deployment)


def test_explicit_build_only(tmp_path, monkeypatch):
    _, pub = keys(tmp_path)
    expected = issue_license.issuer_key(pub)
    for k in ["UNIFIED_BYOC_ISSUER", "UNIFIED_BYOC_DEPLOYMENT"]:
        monkeypatch.setenv(k, "unrelated")
    with (
        patch("issue_license.issuer_key", return_value=expected),
        patch("static_worker.subprocess.run") as invoke,
    ):
        invoke.return_value.stdout = '{"executable":"test","target":{"name":"wasmer8-omniworld"}}'
        static_worker.build(TARGET)
        assert "byoc" not in invoke.call_args.args[0]
        assert "UNIFIED_BYOC_ISSUER" not in invoke.call_args.kwargs["env"]
        assert "UNIFIED_BYOC_DEPLOYMENT" not in invoke.call_args.kwargs["env"]
        static_worker.build(TARGET, pub, NAME)
        assert "byoc" in invoke.call_args.args[0]
        assert invoke.call_args.kwargs["env"]["UNIFIED_BYOC_ISSUER"] == expected
        assert invoke.call_args.kwargs["env"]["UNIFIED_BYOC_DEPLOYMENT"] == NAME


def test_worker_rejects_before_start(tmp_path):
    if "UNIFIED_TEST_LICENSED_WORKER" not in os.environ:
        pytest.skip("provide an actual compiled licensed worker")
    binary = Path(os.environ["UNIFIED_TEST_LICENSED_WORKER"])
    license_path = Path(os.environ["UNIFIED_BYOC_LICENSE"])
    forged = tmp_path / "changed"
    data = bytearray(license_path.read_bytes())
    data[-1] ^= 1
    forged.write_bytes(data)
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    for path, mode in [(None, True), (tmp_path, True), (forged, True), (license_path, False)]:
        env = {"UNIFIED_OMNI_SCRATCH": str(scratch), "UNIFIED_OMNI_FIXTURES": str(tmp_path)}
        if path:
            env["UNIFIED_BYOC_LICENSE"] = str(path)
        result = subprocess.run(
            [binary, *(["--chronolab"] if mode else [])],
            env=env,
            input=b"",
            timeout=10,
            check=False,
            capture_output=True,
        )
        assert result.returncode == 1 and b"offline license" in result.stderr
        assert result.stdout == b"" and not list(scratch.iterdir())
