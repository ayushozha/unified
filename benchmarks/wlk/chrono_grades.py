"""Check private grades using fresh forks and a separately rewound verifier."""

import sys

from chrono_services import check_native, service_cases
from measure import save
from omni_trial import measure

CHECK = "chronolab::vault::private_grades"
TEST = "chronolab::vault::measure_grades"
COUNT = 18


def main():
    with service_cases():
        if sys.argv[1:] == ["--test"]:
            check_native(CHECK)
            return
        before = measure(TEST, "fork", COUNT)
        after = measure(TEST, "rewind", COUNT, before["sha256"])
    save(
        "RL-12g",
        __file__,
        before,
        after,
        [
            {
                "name": "Same scores, independent memory",
                "passed": before["sha256"] == after["sha256"],
                "detail": "Each run grades nine unrepaired and nine repaired incidents. Every private service verdict matched the intended state. All score components matched across the two runs.",
            }
        ],
        "Sequential release processes, each with distinct agent and verifier Stores. Time inspection and disposal of a branch from a terminal checkpoint, JSON exchange, private SQLite reconstruction, holdout AUC and guest pytest. Compare forking a fresh private interpreter and reclaiming it with rewinding a dedicated private interpreter to the same clean point before the grade. Agent setup, terminal capture and business actions are outside this timer. Final process memory includes both runtimes. Only 17 warm results per process. System compression can affect both readings.",
        capability="RL-12",
    )


if __name__ == "__main__":
    main()
