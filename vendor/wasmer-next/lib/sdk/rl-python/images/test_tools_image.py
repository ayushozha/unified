"""Exercise four tools against one private workspace and a real SQLite transaction."""

import json
from pathlib import Path

import pytest
from wasix_image import agent_image

APP = Path(__file__).with_name("guest_web.py").read_bytes()
PROCESS = Path(__file__).with_name("guest_tools.py").read_text()
READ = """
import json, sqlite3
with sqlite3.connect("totals.db") as db:
    print(json.dumps(db.execute("SELECT label, total FROM results ORDER BY rowid").fetchall()))
"""


def write(guest, path, data):
    result = guest.exec("dash", "-ec", 'cat > "$1"', "write", path, stdin=data)
    assert (result["reason"], result["code"], result["stderr"]) == ("exited", 0, b""), result


@pytest.fixture(scope="module")
def tools(fixtures, cache):
    with pytest.MonkeyPatch.context() as env:
        env.setenv("HOME_HOST_TEST", "host-only")
        with agent_image(fixtures, cache) as (guest, run):
            write(guest, "guest_web.py", APP)
            yield guest, run


def test_shell_api_sql_transaction_and_rollback(tools):
    guest, run = tools
    name = "x' ; $(echo text) 🌱"
    first = {"label": name, "values": [3, -5]}
    second = {"label": "new", "values": [42]}
    write(guest, "jobs.json", json.dumps([first]).encode())
    assert run(PROCESS) == b"1\n"
    assert json.loads(run(READ)) == [[name, -2]]
    for bad, error in [([True], "422"), ([2**63 - 1, 1], "OverflowError")]:
        write(guest, "jobs.json", json.dumps([second, {"label": "bad", "values": bad}]).encode())
        with pytest.raises(RuntimeError, match=error):
            run(PROCESS)
        assert json.loads(run(READ)) == [[name, -2]]
    write(guest, "jobs.json", json.dumps([second]).encode())
    assert run(PROCESS) == b"2\n"
    assert json.loads(run(READ)) == [[name, -2], ["new", 42]]


def test_commands_and_boundaries(tools):
    guest, run = tools
    with pytest.raises(PermissionError):
        guest.exec("git", "--version")
    assert guest.exec("dash", "-ec", "exit 29")["code"] == 29
    assert run("open('value.json','w').write('[5, 3]')") == b""
    assert guest.exec("jq", "add", "value.json")["stdout"] == b"8\n"
    assert run("import os;print(os.getenv('HOME_HOST_TEST'))") == b"None\n"


def test_new_workspace_is_empty(tools, fixtures, cache):
    write(tools[0], "marker", b"private")
    with agent_image(fixtures, cache) as (guest, run):
        assert guest.exec("dash", "-ec", "test ! -e marker && test ! -e guest_web.py")["code"] == 0
        assert run("import os; print(os.path.exists('totals.db'))") == b"False\n"
