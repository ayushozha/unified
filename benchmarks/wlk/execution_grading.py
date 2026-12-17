"""Compare the same Execution v2 split under two grading batch sizes."""

from board_grading import compare


def select(row, take):
    return (row["output"] if take else "", row["input"], row["output"])


if __name__ == "__main__":
    import livecodebench

    compare(
        "RL-28b",
        __file__,
        livecodebench,
        livecodebench.BUNDLE,
        select,
        "Reference or blank literals. Includes guest-side Python parsing.",
    )
