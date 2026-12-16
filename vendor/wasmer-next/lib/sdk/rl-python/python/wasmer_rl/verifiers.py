"""Private Wasmer state for Prime Verifiers' classic tool API."""

import asyncio
import inspect
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from time import monotonic

from verifiers import legacy as vf

from ._native import RpcCancellation
from .monty import MessageLimitError, Monty, _check_timeout

_WORLD_KEY = "_wasmer_world"


def _tool_error(_error):
    return "Tool failed"


class WasmerStatefulToolEnv(vf.StatefulToolEnv):
    """Inject the current rollout's private Wasmer world into trusted tools."""

    def __init__(self, world, tools, *, error_formatter=_tool_error, **kwargs):
        self._template = world.fork()
        super().__init__(tools=[], error_formatter=error_formatter, **kwargs)
        for tool in tools:
            self.add_tool(tool)

    def add_tool(self, tool, args_to_skip=()):
        """Reserve the world argument for the host, including tools added later."""
        name = getattr(tool, "__name__", None)
        if not name or name in self.tool_map:
            raise ValueError("expected a unique tool name")
        parameter = inspect.signature(tool).parameters.get("world")
        if parameter is None or parameter.kind not in (
            parameter.KEYWORD_ONLY,
            parameter.POSITIONAL_OR_KEYWORD,
        ):
            raise ValueError("tool needs a world keyword argument")
        super().add_tool(tool, args_to_skip=[*args_to_skip, "world"])

    async def setup_state(self, state, **kwargs):
        if _WORLD_KEY in state:
            raise RuntimeError("rollout already active")
        state[_WORLD_KEY] = self._template.fork()
        return state

    def update_tool_args(self, tool_name, tool_args, messages, state, **kwargs):
        if tool_name not in self.tool_map:
            return {}
        return {**tool_args, "world": state[_WORLD_KEY]}

    @vf.cleanup(priority=101)
    async def release_world(self, state):
        state.pop(_WORLD_KEY, None)


class _Notebook:
    """Keep checkout and all feeds on one owner thread per rollout."""

    def __init__(self, package, timeout):
        self.package = package
        self.timeout = timeout
        self.cancel = RpcCancellation()
        self.stack = ExitStack()
        self.executor = ThreadPoolExecutor(max_workers=1)
        self.session = None
        self.ready_wait_time = 0.0

    def run(self, code):
        if self.cancel.cancelled:
            raise RuntimeError("notebook closed")
        if self.session is None:
            start = monotonic()
            pool = self.stack.enter_context(Monty(package=self.package, request_timeout=self.timeout))
            self.session = self.stack.enter_context(pool.checkout(cancel=self.cancel))
            self.ready_wait_time = monotonic() - start
        return self.session.feed_cell(code)

    def close(self):
        self.cancel.cancel()
        try:
            self.executor.submit(self.stack.close).result()
        finally:
            self.executor.shutdown()


class WasmerPythonEnv(vf.StatefulToolEnv):
    """Persistent WASIX Python cells with one guest per Prime rollout."""

    def __init__(
        self, *, package=None, request_timeout=300, stop_errors=None, error_formatter=_tool_error, **kwargs
    ):
        self._package = package
        self._timeout = _check_timeout(request_timeout)
        super().__init__(
            tools=[],
            stop_errors=[vf.SandboxError, *(stop_errors or [])],
            error_formatter=error_formatter,
            **kwargs,
        )
        self.add_tool(self.python, args_to_skip=["worker", "python_state"])

    async def setup_state(self, state, **kwargs):
        if "_wasmer_python" in state:
            raise RuntimeError("rollout already active")
        state["_wasmer_python"] = _Notebook(self._package, self._timeout)
        state["python_state"] = {"execution_count": 0, "ready": False, "ready_wait_time": 0.0}
        return state

    def update_tool_args(self, tool_name, tool_args, messages, state, **kwargs):
        if tool_name != "python":
            return {}
        return {**tool_args, "worker": state["_wasmer_python"], "python_state": state["python_state"]}

    async def python(self, code: str, worker, python_state) -> str:
        """Execute a cell of Python. Variables persist for this rollout."""
        if not isinstance(code, str):
            raise TypeError("expected Python source")
        try:
            error, result, events = await asyncio.get_running_loop().run_in_executor(
                worker.executor, worker.run, code
            )
        except asyncio.CancelledError:
            worker.cancel.cancel()
            raise
        except MessageLimitError:
            # The rejected request did not advance the guest.
            raise
        except Exception as exc:
            raise vf.SandboxError("Wasmer Python session failed") from exc

        python_state["ready"] = True
        python_state["ready_wait_time"] = worker.ready_wait_time
        python_state["execution_count"] += 1
        parts = []
        for stream in ("stdout", "stderr"):
            text = "".join(s for k, s in events if k == stream).rstrip()
            if text:
                parts.append(text if stream == "stdout" else "stderr:\n" + text)
        if error:
            parts.append(f"{error}: {result}")
        elif result is not None:
            parts.append(f"Out[{python_state['execution_count']}]: {result}")
        return "\n".join(parts) or "(no output)"

    async def env_response(self, messages, state, **kwargs):
        # Keep runtime failures distinct from a bad model action in Prime's rollout loop.
        try:
            return await super().env_response(messages, state, **kwargs)
        except vf.ToolCallError as exc:
            if isinstance(exc.__cause__, vf.SandboxError):
                raise exc.__cause__ from None
            raise

    @vf.cleanup(priority=101)
    async def release_python(self, state):
        worker = state.pop("_wasmer_python", None)
        if worker is not None:
            state["python_state"]["ready"] = False
            await asyncio.to_thread(worker.close)
