"""Private Python AST grading. Model calls are JSON data and never invoked."""

import json
import sys


def grade(checker, category, functions, answers, calls):
    if answers is None:
        return bool(calls) == (category == "live_relevance")
    try:
        return checker.ast_checker(functions, calls, answers, checker.Language.PYTHON, category, "native")[
            "valid"
        ]
    except (KeyError, ValueError, TypeError, AttributeError, IndexError, RecursionError):
        # Preserve scorer failures separately from wrong or missing calls.
        return None


if __name__ == "__main__":
    sys.path.insert(0, "/workspace")
    import checker

    print(json.dumps([grade(checker, *job) for job in json.load(sys.stdin)]))
