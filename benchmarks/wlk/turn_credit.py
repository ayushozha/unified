"""Compare credit rules from identical independent groups with real LoRA updates."""

from group_training import run
from measure import save

if __name__ == "__main__":
    before, after = run("suffix"), run("turn")
    a, b = before["groups"], after["groups"]
    counts = [sum(g["stats"]["decisions"] for g in rows) for rows in (a, b)]
    save(
        "RL-22",
        __file__,
        before,
        after,
        [
            {
                "name": "Same on-policy programs",
                "passed": before["sha256"] == after["sha256"]
                and before["base"] == after["base"]
                and before["adapter_before"] == after["adapter_before"],
                "detail": "Check all commands, responses, terminal grades and initial model digests.",
            },
            {
                "name": "Branch tokens only",
                "passed": counts[0] > counts[1]
                and all(g["stats"]["decisions"] >= len(g["rewards"]) for g in b),
                "detail": f"Credited {counts[0]} suffix token decisions or {counts[1]} branch token decisions.",
            },
            {
                "name": "Local learning signal",
                "passed": any(
                    g["stats"]["gradient"] > 0
                    and g["adapter_after"] != after["adapter_before"]
                    and not g["stats"]["zero_advantage"]
                    for g in b
                ),
                "detail": "Require a real adaptive step from variation in the value of the chosen command.",
            },
        ],
        "Each case starts at exactly the same base and initial adapter weights. Reset optimizer state too. Sample eight branches after one, two or three commands. Use all terminal grades. Compare all suffix tokens against the first independent command only with mean returns per action. Time from opening through one complete LoRA update per group. Four groups, three warm. Record physical footprint and RSS of each process separately and note system page pressure. Independent updates cannot measure convergence.",
        capability="RL-22",
    )
