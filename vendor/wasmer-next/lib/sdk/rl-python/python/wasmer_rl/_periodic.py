"""Reduce additive integer loops when congruence proves an exact period.

Only a single leaf statement is eligible, so sequential and nested loops can
reuse these temporaries. All guards and arithmetic execute inside Wasm.
"""

import ast
from functools import reduce

LIMIT = 1 << 31
LOCALS = "(local $until i64) (local $prefix i64) (local $total i64)"


class _Skip(Exception):
    """Use the checked loop already emitted by the caller."""


def _polynomial(lower, node, index, acc, guards):
    """Emit arithmetic only when every intermediate fits a signed i64."""
    if isinstance(node, ast.Name):
        if node.id == acc:
            raise _Skip
        value = f"(local.get {lower.slot(node.id)})"
        if node.id == index:
            return value, 0, LIMIT - 1
        guards[node.id] = f"(i64.lt_u (i64.add {value} (i64.const {LIMIT})) (i64.const {2 * LIMIT}))"
        return value, -LIMIT, LIMIT - 1
    if isinstance(node, ast.Constant):
        # The regular lowering already validated the integer literal.
        return f"(i64.const {node.value})", node.value, node.value
    if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
        y, c, d = _polynomial(lower, node.operand, index, acc, guards)
        code, lo, hi = f"(i64.sub (i64.const 0) {y})", -d, -c
    elif isinstance(node, ast.BinOp) and isinstance(node.op, (ast.Add, ast.Sub, ast.Mult)):
        x, a, b = _polynomial(lower, node.left, index, acc, guards)
        y, c, d = _polynomial(lower, node.right, index, acc, guards)
        if isinstance(node.op, ast.Add):
            code, lo, hi = f"(i64.add {x} {y})", a + c, b + d
        elif isinstance(node.op, ast.Sub):
            code, lo, hi = f"(i64.sub {x} {y})", a - d, b - c
        else:
            products = (a * c, a * d, b * c, b * d)
            code, lo, hi = f"(i64.mul {x} {y})", min(products), max(products)
    else:
        raise _Skip
    if lo < -(1 << 63) or hi >= 1 << 63:
        raise _Skip
    return code, lo, hi


def reduction(lower, node, i, end, step):
    """Return a guarded fast path, or None to keep the checked loop alone."""
    if len(node.body) != 1 or not isinstance(stmt := node.body[0], ast.AugAssign):
        return None
    index, acc = node.target.id, stmt.target.id
    expr = stmt.value
    if (
        index == acc
        or not isinstance(stmt.op, (ast.Add, ast.Sub))
        or not isinstance(expr, ast.BinOp)
        or not isinstance(expr.op, ast.Mod)
    ):
        return None
    if isinstance(expr.right, ast.Name):
        if expr.right.id in (index, acc):
            return None
    elif not isinstance(expr.right, ast.Constant) or not 0 < expr.right.value < LIMIT:
        return None
    d = lower.expr(expr.right)
    guards = {}
    try:
        poly, minimum, _ = _polynomial(lower, expr.left, index, acc, guards)
    except _Skip:
        return None

    # The unsigned start/stop comparison also excludes negative starts.
    # After these guards the trip count, period and residues are below
    # 2**31. Even the sum of *all* residues is below 2**62.
    start, stop, q = (f"(local.get {v})" for v in (i, end, step))
    length = f"(i64.sub {stop} {start})"
    checks = [
        f"(i64.eq {q} (i64.const 1))",
        f"(i64.lt_u {stop} (i64.const {LIMIT}))",
        f"(i64.lt_u {start} {stop})",
        f"(i64.lt_u (i64.sub {d} (i64.const 1)) (i64.const {LIMIT - 1}))",
        f"(i64.ge_u {length} (i64.mul {d} (i64.const 2)))",
        *guards.values(),
    ]
    guard = reduce(lambda a, b: f"(i32.and {a} {b})", checks)
    value = lower.binary(ast.Mod, poly, d) if minimum < 0 else f"(i64.rem_u {poly} {d})"
    update = lower.binary(type(stmt.op), lower.read(acc), "(local.get $total)")
    target = lower.slot(index)
    # Reuse the private step slot as the quotient. Terms before the
    # prefix boundary occur once more than terms in the rest of a period.
    return f"""(if {guard} (then
        (local.set {step} (i64.div_u {length} {d}))
        (local.set $until (i64.add {start} {d}))
        (local.set $prefix (i64.sub {stop} (i64.mul {q} {d})))
        (local.set $total (i64.const 0))
        (loop
            (local.set {target} {start})
            (local.set $total (i64.add (local.get $total)
                (i64.mul {value} (i64.add {q}
                    (i64.extend_i32_u (i64.lt_u {start} (local.get $prefix)))))))
            (local.set {i} (i64.add {start} (i64.const 1)))
            (br_if 0 (i64.lt_u {start} (local.get $until))))
        (local.set {lower.slot(acc)} {update})
        (local.set {target} (i64.sub {stop} (i64.const 1)))) (else"""
