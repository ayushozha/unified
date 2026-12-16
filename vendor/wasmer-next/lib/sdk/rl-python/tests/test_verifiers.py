"""Prime's real rollout, message, reward and cleanup logic with offline model responses."""

import asyncio
import json
from pathlib import Path
from unittest.mock import AsyncMock

import pytest

vf = pytest.importorskip("verifiers.legacy")
from datasets import Dataset
from verifiers.legacy.clients import Client
from verifiers.legacy.types import Response, ResponseMessage, ToolCall
from wasmer_rl import World
from wasmer_rl.verifiers import WasmerPythonEnv, WasmerStatefulToolEnv

SOURCE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/episode.wat"
ROW = {"prompt": [{"role": "user", "content": "Advance the counter."}], "answer": "7", "example_id": 0}


def advance(action: int, *, world) -> int:
    """Add an action to the counter."""
    return world.step(action)[0]


def call(name="advance", call_id="a", **args):
    return ToolCall(id=call_id, name=name, arguments=json.dumps(args))


def reply(calls=None, content=""):
    return Response(
        id="local",
        model="fixture",
        created=0,
        message=ResponseMessage(
            content=content,
            tool_calls=calls,
            finish_reason="tool_calls" if calls else "stop",
            is_truncated=False,
        ),
    )


def client(*responses):
    fixture = AsyncMock(spec=Client)
    fixture.get_response.side_effect = responses
    return fixture


def score(completion, answer):
    return float(completion[-2].content == answer == completion[-1].content)


@pytest.fixture
def world():
    t = World.create(SOURCE.read_bytes())
    t.reset(seed=5)
    return t


@pytest.fixture
def environment(world):
    return WasmerStatefulToolEnv(
        world, [advance], dataset=Dataset.from_list([ROW]), rubric=vf.Rubric(funcs=[score])
    )


def test_rollouts_and_rewards(environment, world):
    assert isinstance(environment, vf.StatefulToolEnv)
    assert list(environment.tool_defs[0].parameters["properties"]) == ["action"]
    world.reset(seed=20)

    async def run(action):
        model = client(
            reply([call(action=action, world="untrusted")]), reply([call(action=1)]), reply(content="7")
        )
        state = await environment.rollout(ROW, model, "local")
        assert state["error"] is None
        assert "_wasmer_world" not in state
        assert state["completion"][1].content == str(5 + action)
        assert state["completion"][3].content == str(6 + action)
        await environment.rubric.score_rollout(state)
        assert state["metrics"]["advance_calls"] == 2
        return state["reward"]

    async def both():
        return await asyncio.gather(run(1), run(0))

    assert asyncio.run(both()) == [1.0, 0.0]
    assert world.step(0)[0] == 20


def test_bad_input_trap_and_recovery(environment):
    async def run():
        state = await environment.setup_state(vf.State())
        with pytest.raises(RuntimeError):
            await environment.setup_state(state)
        invalid = ToolCall(id="malformed", name="advance", arguments="[]")
        calls = [
            invalid,
            call("missing", "unknown"),
            call(call_id="trap", action=-1),
            call(call_id="ok", action=1),
        ]
        response = await environment.env_response([vf.AssistantMessage(tool_calls=calls)], state)
        assert [r.tool_call_id for r in response] == [c.id for c in calls]
        assert [r.content for r in response] == ["Tool failed"] * 3 + ["6"]
        await environment.release_world(state)
        await environment.release_world(state)
        with pytest.raises(KeyError):
            environment.update_tool_args("advance", {"action": 1}, [], state)

    asyncio.run(run())


def test_register_and_remove(environment):
    def unsafe(action: int):
        return action

    async def observe(world) -> int:
        """Query the current counter."""
        return world.step(0)[0]

    with pytest.raises(ValueError, match="world"):
        environment.add_tool(unsafe)
    with pytest.raises(ValueError, match="unique"):
        environment.add_tool(advance)
    environment.add_tool(observe)
    assert "world" not in environment.tool_defs[-1].parameters["properties"]
    environment.remove_tool(observe)
    assert list(environment.tool_map) == ["advance"]


def test_client_cancellation_releases_world(environment):
    async def run():
        states = []
        event = asyncio.Event()

        async def receive(**kwargs):
            states.append(kwargs["state"])
            event.set()
            await asyncio.Future()

        model = client()
        model.get_response.side_effect = receive
        task = asyncio.create_task(environment.rollout(ROW, model, "local"))
        await asyncio.wait_for(event.wait(), 2)
        assert "_wasmer_world" in states[0]
        task.cancel()
        with pytest.raises(asyncio.CancelledError):
            await task
        assert "_wasmer_world" not in states[0]

    asyncio.run(run())


@pytest.fixture
def notebook():
    return WasmerPythonEnv(dataset=Dataset.from_list([ROW]))


def cells(*code):
    return [
        vf.AssistantMessage(
            tool_calls=[
                call("python", str(i), code=s, worker="foreign", python_state={}) for i, s in enumerate(code)
            ]
        )
    ]


def test_two_notebooks_use_different_namespaces(notebook):
    assert list(notebook.tool_defs[0].parameters["properties"]) == ["code"]

    async def run(n):
        model = client(
            reply([call("python", code=f"x={n}")]),
            reply([call("python", code="(x, x+1)")]),
            reply(content="done"),
        )
        state = await notebook.rollout(ROW, model, "local")
        assert state["error"] is None
        assert "_wasmer_python" not in state
        assert state["python_state"]["execution_count"] == 2
        assert not state["python_state"]["ready"]
        assert state["completion"][1].content == "(no output)"
        assert state["completion"][3].content == f"Out[2]: ({n}, {n + 1})"

    async def both():
        await asyncio.gather(run(3), run(10))

    asyncio.run(both())


def test_display_error_recovery_and_spoofed_arguments(notebook):
    async def run():
        state = await notebook.setup_state(vf.State())
        try:
            with pytest.raises(RuntimeError):
                await notebook.setup_state(state)
            response = await notebook.env_response(
                cells(
                    "x=6; print('ready'); x",
                    "x +",
                    "x / 0",
                    "import sys; print('warn', file=sys.stderr); {x}",
                    "x+=1; x",
                ),
                state,
            )
            contents = [r.content for r in response]
            assert contents[0] == "ready\nOut[1]: 6"
            assert "SyntaxError" in contents[1] and "ZeroDivisionError" in contents[2]
            assert contents[3] == "stderr:\nwarn\nOut[4]: {6}"
            assert contents[4] == "Out[5]: 7"
            refused = await notebook.env_response(cells("x=" + "9" * 65536), state)
            assert refused[0].content == "Tool failed"
            resumed = await notebook.env_response(cells("x"), state)
            assert resumed[0].content == "Out[6]: 7"
            assert state["python_state"]["execution_count"] == 6
            assert state["python_state"]["ready_wait_time"] > 0
            assert state["python_state"]["ready"]
        finally:
            await notebook.release_python(state)
            await notebook.release_python(state)
        assert "_wasmer_python" not in state

    asyncio.run(run())


def test_guest_start_failure_does_not_become_a_grade():
    notebook = WasmerPythonEnv(package=b"untrusted", dataset=Dataset.from_list([ROW]))

    async def run():
        state = await notebook.rollout(ROW, client(reply([call("python", code="1")])), "local")
        assert isinstance(state["error"], vf.SandboxError)
        assert state["reward"] is None and state["python_state"]["execution_count"] == 0
        assert "_wasmer_python" not in state

    asyncio.run(run())


def test_cancel_during_execution(notebook):
    async def run():
        state = await notebook.setup_state(vf.State())
        worker = state["_wasmer_python"]
        try:
            await notebook.env_response(cells("x=1"), state)
            task = asyncio.create_task(notebook.env_response(cells("import time; time.sleep(30)"), state))

            async def busy():
                while not worker.session._busy:
                    await asyncio.sleep(0.001)

            await asyncio.wait_for(busy(), 3)
            task.cancel()
            with pytest.raises(asyncio.CancelledError):
                await task
            assert worker.cancel.cancelled
        finally:
            await asyncio.wait_for(notebook.release_python(state), 6)
        assert not state["python_state"]["ready"]
        assert "_wasmer_python" not in state

    asyncio.run(run())
