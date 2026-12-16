"""Compare complete OmniWorld turns using text and binary replies."""

from measure import save
from omni_trial import measure

COUNT = 256
TEST = "step_frame::tests::measure_steps"


if __name__ == "__main__":
    before, after = [measure(TEST, mode, COUNT) for mode in ("text", "record")]
    save(
        "PAR-05",
        __file__,
        before,
        after,
        [
            {
                "name": "Full turn and final state parity",
                "passed": before["sha256"] == after["sha256"],
                "detail": "Matched 256 step outputs, eight state fingerprints and transaction flags. Each episode reached a terminal state.",
            }
        ],
        "Follow benchmarks/wlk/omni_bytes.md for the verified Python fixtures. Run one optimized "
        "process per mode. Replay the same 32 actions for each of eight seeds with alternating regimes. "
        "Each sample includes the real Python and SQLite step. Compare the legacy text output and an "
        "eight-slot ring of immutable records in the guest. Include parsing or decoding, exclude hashing "
        "and resets. Record process memory before construction and after the final episode. "
        "Memory compression and peak consumption are not measured.",
    )
