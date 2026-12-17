"""Compare the same MATH-500 split under two grading batch sizes."""

from board_grading import compare


def select(row, take):
    return (row["answer"] if take else "", row["answer"])


if __name__ == "__main__":
    import math500

    compare(
        "RL-28a",
        __file__,
        math500,
        "math",
        select,
        "Reference or blank answers. Includes PRM800K normalization. No symbolic fallback timed.",
        install=math500.install,
    )
