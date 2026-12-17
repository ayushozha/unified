"""Compare literal Python outputs. No problem code, model code or calls run here."""

import ast
import json
import sys

MAX_TEXT = 1024
ALLOWED = (ast.Expression, ast.List, ast.Tuple, ast.Constant, ast.UnaryOp, ast.Load, ast.UAdd, ast.USub)


def literal(text):
    if not text or len(text) > MAX_TEXT:
        raise ValueError("expected a bounded Python literal")
    tree = ast.parse(text, mode="eval")
    for idx, node in enumerate(ast.walk(tree)):
        if idx >= 128 or not isinstance(node, ALLOWED):
            raise ValueError("expected a literal without calls or expressions")
    return ast.literal_eval(tree)


def grade(submitted, call, target):
    reference = literal(target)
    result = submitted.strip()
    if result.startswith("[ANSWER]") and result.endswith("[/ANSWER]"):
        result = result.removeprefix("[ANSWER]").removesuffix("[/ANSWER]").strip()
    prefix = "assert " + call
    if result.startswith(prefix):
        rest = result[len(prefix) :].lstrip()
        if not rest.startswith("=="):
            return False
        result = rest[2:].strip()
    if call in result:
        return False
    try:
        return literal(result) == reference
    except (SyntaxError, ValueError, TypeError, RecursionError):
        return False


if __name__ == "__main__":
    print(json.dumps([grade(*r) for r in json.load(sys.stdin)]))
