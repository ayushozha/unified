"""Strict named grants for live Python callbacks and replayed replies."""

import json
import os
from pathlib import Path

import pytest
from wasmer_rl import WorldConfig
from wasmer_rl.monty import DIGEST, PACKAGE

ROOT = Path(os.environ.get("WASMER_TEST_FILES", Path(__file__).resolve().parents[4] / "wasmer-test-files"))
CALL = "result=external_lookup('ledger.read',b'customer')"


def restricted(*grants):
    manifest = {"package_sha256": [DIGEST], "commands": ["python"], "stdin": True}
    if grants:
        manifest["host_tools"] = grants
    return WorldConfig(timeout_ms=45000, manifest=json.dumps(manifest)).sandbox(
        [(ROOT / PACKAGE).read_bytes()]
    )


@pytest.mark.parametrize("grants", [(), ("ledger",), ("ledger.read.more",), ("LEDGER.read",), ("*",)])
def test_missing_or_similar_grant(grants):
    seen = []
    with restricted(*grants) as guest, pytest.raises(PermissionError, match="tool not permitted"):
        guest.exec_rpc(CALL, tools={"ledger.read": seen.append})
    assert not seen


def test_validate_entire_map_before_any_effect():
    log = []
    with restricted("ledger.read") as guest, pytest.raises(PermissionError):
        guest.exec_rpc(CALL, tools={"ledger.read": log.append, "other": bytes})
    assert not log


def test_permitted_name_missing_handler_and_recovery():
    with restricted("ledger.read") as guest:
        denied = guest.exec_rpc(CALL.replace("ledger.read", "ledger.write"))
        assert denied["reason"] == "tool denied" and denied["result"] is None
        missing = guest.exec_rpc(CALL)
        assert missing["result"] is None and b"NameError" in missing["stderr"]
        live = guest.exec_rpc(CALL, tools={"ledger.read": bytes})
        assert live["reason"] == "exited" and live["result"] == b"customer"
        assert guest.exec_rpc(CALL, replay=live["tape"]) == live


def test_replay_does_not_restore_a_revoked_capability():
    with restricted("ledger.read") as first:
        live = first.exec_rpc(CALL, tools={"ledger.read": lambda _: b"private reply"})
        assert live["result"] == b"private reply"
    with restricted() as second:
        report = second.exec_rpc(CALL + "\nprint(result)", replay=live["tape"])
        assert report["reason"] == "tool denied" and report["result"] is None
        assert b"private reply" not in report["stderr"]


def test_permission_checked_again_after_an_allowed_reply():
    calls = []

    def first(data):
        calls.append(data)
        return b"ledger.write"

    with restricted("ledger.read") as guest:
        result = guest.exec_rpc(
            CALL + "\nresult=external_lookup(result.decode())", tools={"ledger.read": first}
        )
        assert result["reason"] == "tool denied" and result["result"] is None
        assert guest.exec_rpc(CALL, replay=result["tape"])["result"] == b"ledger.write"
    assert calls == [b"customer"]


def test_unicode_grants_are_byte_exact():
    with restricted("é") as guest:
        kwargs = {"tools": {"é": bytes}}
        assert guest.exec_rpc("result=external_lookup('é',b'x')", **kwargs)["result"] == b"x"
        assert guest.exec_rpc("result=external_lookup('e\\u0301',b'x')", **kwargs)["reason"] == "tool denied"
