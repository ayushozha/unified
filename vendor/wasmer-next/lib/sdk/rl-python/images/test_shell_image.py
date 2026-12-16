"""Real offline file, filtering, patching and archival flows."""

import pytest
from shell_image import TOOLS, shell_image


def ok(guest, *argv, **options):
    result = guest.exec(*argv, **options)
    assert result["code"] == 0 and result["reason"] == "exited", result
    assert not result["stdout_truncated"] and not result["stderr_truncated"]
    return result["stdout"]


@pytest.fixture(scope="module")
def guest(cache):
    with shell_image(cache) as image:
        yield image


def test_composed_pipeline_and_quoting(guest):
    assert ok(guest, "pwd") == b"/workspace\n"
    ok(guest, "bash", "-ec", 'cat > "$1"', "script", "two words", stdin=b"x 4\ny 7\nx 6\n")
    assert ok(guest, "rg", "^x", "two words") == b"x 4\nx 6\n"
    assert ok(guest, "sed", "s/y/z/", "two words") == b"x 4\nz 7\nx 6\n"
    assert ok(guest, "awk", "{s+=$2} END {print s}", "two words") == b"17\n"
    pipeline = """set -o pipefail
rg '^x' "two words" | sed 's/^x/q/' | awk '{s+=$2} END {print s}' | jq '. * 2'
"""
    assert ok(guest, "bash", "-ec", pipeline) == b"20\n"
    assert guest.exec("rg", "^nothing", "two words")["code"] == 1
    assert guest.exec("jq", ".", stdin=b"[")["code"] != 0
    assert ok(guest, "jq", "-r", ".name", stdin=b'{"name":"ok"}') == b"ok\n"


def test_patch_and_archive_round_trip(guest):
    ok(guest, "sh", "-ec", "echo before > actual; echo after > desired")
    change = guest.exec("diff", "-u", "actual", "desired")
    assert change["code"] == 1 and b"-before\n+after" in change["stdout"]
    ok(guest, "patch", "actual", stdin=change["stdout"])
    assert ok(guest, "diff", "actual", "desired") == b""
    ok(guest, "tar", "-cf", "a.tar", "actual", "desired")
    assert ok(guest, "tar", "-tf", "a.tar") == b"actual\ndesired\n"
    # WASIX allows file creation but denies restoring archived timestamps.
    ok(guest, "bash", "-ec", "rm actual desired; tar -mxf a.tar")
    assert ok(guest, "cat", "desired") == b"after\n"
    assert ok(guest, "cat", "actual") == b"after\n"


def test_fresh_workspace_and_manifest(guest, cache):
    ok(guest, "bash", "-ec", "echo one > private")
    with shell_image(cache) as second:
        assert second.exec("cat", "private")["code"] != 0
        with pytest.raises(PermissionError):
            second.exec("/bin/bash")
    assert ok(guest, "cat", "private") == b"one\n"


def test_bad_repack_is_not_loaded(tmp_path):
    (tmp_path / TOOLS).write_bytes(b"changed")
    with pytest.raises(ValueError, match="digest|bundle"):
        shell_image(tmp_path)
