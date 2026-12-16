"""Compare checked byte exchange with text conversions on the same evolving model."""

from live_density import pressure
from measure import save, step_summary
from omni_trial import trial

TEST = "chronolab::actions::measure_actions"
COUNT = 24

if __name__ == "__main__":
    modes = ("json", "frame")
    rows = {mode: [] for mode in modes}
    expected = None
    for round_index in range(4):
        for mode in modes[:: 1 if round_index % 2 == 0 else -1]:
            start = pressure()
            sample, expected = trial(TEST, mode, COUNT, expected)
            end = pressure()
            sample["system_page_events"] = {key: end[key] - value for key, value in start.items()}
            rows[mode].append(sample)
            print(f"round {round_index + 1} {mode} verified", flush=True)
    before, after = (dict(step_summary(rows[mode]), sha256=expected, runs=rows[mode]) for mode in modes)
    save(
        "RL-12c",
        __file__,
        before,
        after,
        [
            {
                "name": "Every action result and final model and book agree",
                "passed": len(rows["json"]) == len(rows["frame"]) == 4 and bool(expected),
                "detail": f"Four processes per mode with {COUNT} transitions each. The final turn in each truncates the episode. All 32 inputs, flags, rewards, turn counters and equity values match in the transport format.",
            }
        ],
        "Four pairs of sequential optimized guest processes in alternating order run all twelve actions in order twice on the same seeded stream. Compare Python text commands and JSON output to a one-byte call with a checked 146-byte reply. Both include the model, ledger, observation and guest work. Hash each transition after conversion to cents for rewards and float32 for observations. Verify the complete final frame, model and accounting state outside the timed loop. Memory is sampled at process entry and after verification. Excludes model inference by an external policy. The 92 warm transitions per mode describe this workload only. System page events include other processes.",
        capability="RL-12",
    )
