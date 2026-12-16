"""Exact, univariate polynomial equivalence in the guest, over the rationals."""

import ast
import json
import sys

import sympy as sp

MAX_TEXT = 256
MAX_BATCH = 128
MAX_INPUT_BYTES = 128 * 1024
MAX_NODES = 64
MAX_DEGREE = 32
MAX_BITS = 1024
X = sp.Symbol("x")


def polynomial(text):
    if (
        not isinstance(text, str)
        or not text
        or len(text) > MAX_TEXT
        or not set(text) <= set("0123456789x+-*/() ")
    ):
        raise ValueError("expected a bounded polynomial in x")
    tree = ast.parse(text.strip(), mode="eval")
    if sum(1 for _ in ast.walk(tree)) > MAX_NODES:
        raise ValueError("expression too large")

    def visit(node):
        if isinstance(node, ast.Constant) and type(node.value) is int:
            result = sp.Poly(node.value, X, domain=sp.QQ)
        elif isinstance(node, ast.Name) and node.id == "x":
            result = sp.Poly(X, X, domain=sp.QQ)
        elif isinstance(node, ast.UnaryOp) and isinstance(node.op, (ast.USub, ast.UAdd)):
            result = visit(node.operand)
            if isinstance(node.op, ast.USub):
                result = -result
        elif isinstance(node, ast.BinOp):
            a, b = visit(node.left), visit(node.right)
            if isinstance(node.op, ast.Add):
                result = a + b
            elif isinstance(node.op, ast.Sub):
                result = a - b
            elif isinstance(node.op, ast.Mult) and a.degree() + b.degree() <= MAX_DEGREE:
                result = a * b
            elif isinstance(node.op, ast.Div) and b.degree() == 0:
                result = a.exquo_ground(b.LC())
            elif (
                isinstance(node.op, ast.Pow)
                and b.degree() <= 0
                and b.LC().is_Integer
                and 0 <= b.LC() <= MAX_DEGREE
                and not (a.is_zero and b.is_zero)
                and a.degree() <= MAX_DEGREE // max(int(b.LC()), 1)
            ):
                result = a ** int(b.LC())
            else:
                raise ValueError("unsupported operation or degree")
        else:
            raise ValueError("unsupported term")
        for coefficient in result.all_coeffs():
            if any(int(v).bit_length() > MAX_BITS for v in coefficient.as_numer_denom()):
                raise ValueError("coefficient too large")
        return result

    return visit(tree.body)


def grade(reference, answer):
    try:
        expected = polynomial(reference)
    except (SyntaxError, ValueError):
        return {"status": "invalid_reference", "reward": None}
    try:
        submitted = polynomial(answer)
    except (SyntaxError, ValueError):
        return {"status": "invalid_answer", "reward": 0}
    return {"status": "graded", "reward": int(expected == submitted)}


def grade_batch(rows):
    if not isinstance(rows, list) or not 1 <= len(rows) <= MAX_BATCH:
        raise ValueError("expected a nonempty bounded batch")
    if not all(isinstance(row, dict) and set(row) == {"reference", "answer"} for row in rows):
        raise ValueError("a grade needs one reference and one answer")
    return [grade(row["reference"], row["answer"]) for row in rows]


if __name__ == "__main__":
    payload = sys.stdin.buffer.read(MAX_INPUT_BYTES + 1)
    if len(payload) > MAX_INPUT_BYTES:
        raise ValueError("batch too large")
    print(json.dumps(grade_batch(json.loads(payload)), allow_nan=False))
