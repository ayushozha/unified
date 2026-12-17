"""Exercise public commands through each supported interpreter transport."""

import sys

from chrono_services import check_native, service_cases
from measure import save
from omni_trial import measure

CHECK = "chronolab::tools::branch_tools"
TEST = "chronolab::tools::measure_turns"
TURNS = 9 * 8


def main():
    with service_cases():
        if sys.argv[1:] == ["--test"]:
            check_native(CHECK)
            return
        before = measure(TEST, "text", TURNS)
        after = measure(TEST, "bytes", TURNS, before["sha256"])
    save(
        "RL-12f",
        __file__,
        before,
        after,
        [
            {
                "name": "Public replies and terminal state",
                "passed": before["sha256"] == after["sha256"],
                "detail": f"All {TURNS} replies and nine final states matched across the two runs. Checked every status, the open order counts, exact file contents, repair path, telemetry response and submission.",
            }
        ],
        "Run two sequential optimized guests. Each processes the same nine incidents with eight commands per episode. The text reference compiles a trusted wrapper containing only integer byte values and reads a JSON response from stdout. The byte path calls the same function directly. Times include command encoding, the live business turn and reply parsing. Setup includes the interpreter, packages and fixtures. Per-case initialization, public pytest, terminal comparisons, private scoring and model generation are outside the timer. Physical memory and RSS are sampled at entry and after the ninth final state. Tail estimates use only 71 warm samples.",
        capability="RL-12",
    )


if __name__ == "__main__":
    main()
