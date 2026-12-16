"""Exercise the cross-compiled dash shell in a real WASIX workspace."""

import shutil

import pytest
from shell_image import shell_image


@pytest.fixture(scope="module")
def guest(cache):
    with shell_image(cache, commands=("dash",)) as session:
        yield session


def test_positional_arguments_and_workspace(guest):
    literal = 'a b; $(echo surprise) "quotes"'
    command = """printf '%s' "$1" > "two words"
value=$(cat "two words")
printf '%s' "$value"
"""
    result = guest.exec("dash", "-ec", command, "test", literal)
    assert (result["reason"], result["code"], result["stderr"]) == ("exited", 0, b"")
    assert result["stdout"] == literal.encode()
    assert guest.exec("cat", "two words")["stdout"] == literal.encode()


def test_multiple_processes_and_exit_codes(guest):
    # ripgrep cannot infer WASIX pipe input and can otherwise search workspace files.
    assert guest.exec("dash", "-ec", "echo 'a 999' > decoy")["code"] == 0
    script = """set -o pipefail
cat <<'DATA' | rg '^a ' - | sed 's/^a //' | awk '{s+=$1} END {print s}' | jq '. + 2'
a 13
z 1000
a 27
DATA
"""
    result = guest.exec("dash", "-ec", script)
    assert result["code"] == 0 and result["stdout"] == b"42\n", result
    failed = guest.exec("dash", "-ec", "set -o pipefail; false | cat")
    assert failed["code"] == 1 and failed["reason"] == "exited"
    missing = guest.exec("dash", "-ec", "missing_program_name")
    assert missing["code"] == 127 and missing["stderr"]
    result = guest.exec("dash", "-ec", "echo failure >&2; exit 19")
    assert (result["code"], result["stdout"], result["stderr"]) == (19, b"", b"failure\n")
    assert guest.exec("dash", "-ec", "printf ok")["stdout"] == b"ok"


def test_opt_in_and_content_pin(cache, tmp_path):
    with shell_image(cache) as default, pytest.raises(PermissionError):
        default.exec("dash")
    for options in (("dash", "dash"), ("unknown",), ("../dash",)):
        with pytest.raises(ValueError, match="supported"):
            shell_image(cache, commands=options)
    for f in cache.glob("*.webc"):
        if f.name != "dash.webc":
            (tmp_path / f.name).symlink_to(f)
    path = tmp_path / "dash.webc"
    shutil.copyfile(cache / path.name, path)
    altered = bytearray(path.read_bytes())
    altered[-1] ^= 1
    path.write_bytes(altered)
    with pytest.raises(ValueError, match="digest"):
        shell_image(tmp_path, commands=("dash",))
