"""Private Wasmer state for Prime Verifiers' classic tool API."""

import inspect

from verifiers import legacy as vf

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
