"""Compare prefix replay and live forks with trainable CPU LoRA continuations."""

from group_training import CASES, run
from measure import save

if __name__ == "__main__":
    # Use fresh subprocesses so both runs start at identical weights.
    before, after = run("replay"), run("tree")
    group = len(after["groups"][0]["rewards"])
    expected = 0
    counts = True
    for a, b in zip(before["groups"], after["groups"], strict=True):
        expected += (group - 1) * b["prefix"]
        counts &= a["worker"]["turns"] - b["worker"]["turns"] == expected
    save(
        "RL-13a",
        __file__,
        before,
        after,
        [
            {
                "name": "Identical continuations",
                "passed": len(before["groups"]) == len(CASES)
                and before["sha256"] == after["sha256"]
                and before["base"] == after["base"],
                "detail": "Hash every policy token, public command response and private grade. Require the same frozen model.",
            },
            {
                "name": "Identical learning",
                "passed": before["adapter_before"] == after["adapter_before"]
                and before["adapter_after"] == after["adapter_after"]
                and all(
                    a["stats"] == b["stats"] for a, b in zip(before["groups"], after["groups"], strict=True)
                ),
                "detail": "Compare training statistics and adapter hashes after the same updates.",
            },
            {
                "name": "Saved work",
                "passed": bool(counts) and expected > 0,
                "detail": f"Live snapshots eliminated exactly {expected} redundant prefix calls over {len(CASES)} groups of {group}.",
            },
        ],
        "Two sequential processes using the same local worker and CPU learner. Each group samples one prefix and eight independent continuations. Replay executes the same prefix eight times from the opening. Sharing restores the guest once per continuation. Both restore interim states for batched generation. Each sample includes guest initialization, inference, terminal grades and the LoRA step. Only three warm groups. System page counters include other processes. Trainer and worker physical footprint and RSS are recorded separately.",
        capability="RL-13",
    )
