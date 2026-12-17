"""Private batch grader. Only import PRM800K and its dependencies inside the guest."""

import json
import re
import sys


def admissible(expr):
    # Check *after* LaTeX conversion and unit substitutions. Only arithmetic,
    # decimal numbers and a small set of symbols can reach SymPy's parser.
    if len(expr) > 160 or "**" in expr or expr.count("^") > 2:
        return False
    if re.search(r"\^(?![0-9](?![0-9.]))|\d{33}|[0-9][eE]", expr):
        return False
    words = re.findall("[a-zA-Z]+", expr)
    return (
        all(len(word) == 1 or word in ("sqrt", "pi", "inf") for word in words)
        and re.fullmatch(r"(?:[.][0-9]+|[0-9a-zA-Z ()+*/^-])+", expr) is not None
    )


def grade(grader, pairs):
    original = grader._sympy_parse

    def bounded(expr):
        nonlocal refused
        if not admissible(expr):
            refused = True
            raise ValueError("unsupported symbolic expression")
        return original(expr)

    grader._sympy_parse = bounded
    try:
        results = []
        for submitted, reference in pairs:
            refused = False
            try:
                success = bool(submitted.strip()) and grader.grade_answer(submitted, reference)
            except (ValueError, IndexError, OverflowError, RecursionError, AssertionError):
                refused = True
            results.append(None if refused else success)
        return results
    finally:
        grader._sympy_parse = original


if __name__ == "__main__":
    sys.path.insert(0, "/workspace/grader.zip")
    from grading.math_normalize import normalize_answer

    # Exact answers finish in the first PRM800K stage. Avoid importing SymPy
    # at all when every nonempty submission passes that comparison.
    rows = json.load(sys.stdin)
    pending = []
    output = []
    for idx, (guess, target) in enumerate(rows):
        match = bool(guess.strip()) and normalize_answer(guess) == normalize_answer(target)
        output.append(match)
        if guess.strip() and not match:
            pending.append(idx)
    if pending:
        from grading import grader

        rest = grade(grader, [rows[i] for i in pending])
        for idx, result in zip(pending, rest, strict=True):
            output[idx] = result
    print(json.dumps(output))
