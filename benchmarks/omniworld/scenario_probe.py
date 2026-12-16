"""Guest-side execution check shared by the live suite and host tests."""

import hashlib
import json
from contextlib import closing

from chronolab_env import ACTIONS, ChronoLab

POLICY = ("reconcile", "settle", "filter", "retrain", "hedge", "observe", "filter", "observe")


def run_scenario(data):
    config = json.loads(data)
    with closing(ChronoLab(**config)) as env:
        trace = []
        for turn in range(env.horizon):
            step = env.step(ACTIONS.index(POLICY[turn]))
            if step[2] or step[3] != (turn + 1 == env.horizon) or not step[4]["applied"]:
                raise RuntimeError("inactive episode")
            trace.append(step)
        book = env.book.snapshot()
        if (
            not env.book.db.in_transaction
            or env.stream.turn != env.horizon + 1
            or sum(env.book.balances().values()) != 0
            or any(row[-1] != 2 for row in book["orders"])
            or any(row[-1] != 2 for row in book["incidents"])
        ):
            raise RuntimeError("stale model or ledger")
        values = [env.book.columns, trace, book, list(env.pending), env.stream.fingerprint()]
        encoded = json.dumps(values, sort_keys=True, allow_nan=False).encode()
        return hashlib.sha256(encoded).digest()
