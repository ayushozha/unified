"""Run branchable, metered WebAssembly environments in Python."""

from ._native import (
    AgentBudget,
    CommandWorld,
    Pool,
    Program,
    RpcCancellation,
    Snapshot,
    World,
    WorldBuilder,
)
from .config import WorldConfig

try:  # Side-effect ledgers need a Unix host.
    from ._native import EffectLedger, EffectScope
except ImportError:
    EffectLedger = EffectScope = None

__all__ = [
    "AgentBudget",
    "CommandWorld",
    "EffectLedger",
    "EffectScope",
    "Pool",
    "Program",
    "RpcCancellation",
    "Snapshot",
    "World",
    "WorldBuilder",
    "WorldConfig",
    "trace",
]


def trace(world, actions):
    """Replay lazily on a private fork, stopping at the first failure or episode end."""
    branch = world.fork()

    def replay():
        for action in actions:
            before = branch.snapshot()
            try:
                result = branch.step(action)
            except (KeyError, OverflowError, RuntimeError, TimeoutError, TypeError, ValueError) as exc:
                failure = {"type": type(exc).__name__, "message": str(exc)}
                result = None
            else:
                failure = None
            yield {"action": action, "result": result, "error": failure, "diff": branch.diff(before)}
            if result is None or result[2] or result[3]:
                return

    return replay()
