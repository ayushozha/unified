"""Bounded integer folds over JSON records supplied by an authorized callback."""

import ast
import json
from dataclasses import dataclass

from ._native import Program
from ._numeric import FUEL, MAX_ARGS, Lower, Plan, Unsupported, integer, name

MAX_COLUMNS = 8


class Columns(Lower):
    """Only read literal keys from the current record, never arbitrary objects."""

    def __init__(self, item):
        super().__init__()
        self.item = item
        self.keys = {}

    def expr(self, node):
        if isinstance(node, ast.Subscript):
            if (
                name(node.value) != self.item
                or not isinstance(node.slice, ast.Constant)
                or type(node.slice.value) is not str
            ):
                raise Unsupported
            index = self.keys.setdefault(node.slice.value, len(self.keys))
            return f"(local.get {index + 1})"
        if isinstance(node, (ast.Name, ast.Call)):
            raise Unsupported
        return super().expr(node)

    def compile(self, step):
        update = self.binary(type(step.op), "(local.get 0)", self.expr(step.value))
        columns = len(self.keys)
        if not 1 <= columns <= MAX_COLUMNS:
            raise Unsupported
        # Count plus accumulator, then a fixed-size rectangular block. Never
        # execute operations on padding, including division by a padded zero.
        width = (MAX_ARGS - 2) // columns
        body = []
        for i in range(width):
            args = " ".join(f"(local.get {2 + i * columns + j})" for j in range(columns))
            body.append(f"""(if (i64.eq (local.get 1) (i64.const {i})) (then (return (local.get 0))))
                (local.set 0 (call $step (local.get 0) {args}))""")
        wat = f"""(module (memory (export "memory") 0 0)
             {" ".join(self.helpers.values())}
             (func $step (param {"i64 " * (columns + 1)}) (result i64) {update})
             (func (export "run") (param {"i64 " * (2 + width * columns)}) (result i64)
                 {" ".join(body)} (local.get 0)))"""
        return Program(wat, pages=1, fuel=FUEL), width


@dataclass(frozen=True, slots=True)
class Fold:
    calls: Plan
    total: str
    seed: int
    array: str
    item: str
    keys: tuple[str, ...]
    program: Program
    width: int

    def consume(self, scope, encoded):
        rows = json.loads(encoded)
        if not isinstance(rows, list):
            raise Unsupported
        acc = scope[self.total]
        world = self.program.create()
        for start in range(0, len(rows), self.width):
            block = rows[start : start + self.width]
            values = []
            for row in block:
                if not isinstance(row, dict):
                    raise Unsupported
                for key in self.keys:
                    value = row.get(key)
                    if not integer(value):
                        raise Unsupported
                    values.append(value)
            values.extend([0] * ((self.width - len(block)) * len(self.keys)))
            acc = world.call("run", acc, len(block), *values)
        scope[self.total] = acc
        scope[self.array] = rows
        if rows:
            scope[self.item] = rows[-1]


def assignment(stmt):
    if not isinstance(stmt, ast.Assign) or len(stmt.targets) != 1:
        raise Unsupported
    return name(stmt.targets[0]), stmt.value


def compile_records(body):
    if len(body) != 3:
        raise Unsupported
    initial, outer, final = body
    total, seed = assignment(initial)
    if not (
        isinstance(seed, ast.Constant)
        and integer(seed.value)
        and isinstance(outer, ast.For)
        and not outer.orelse
        and len(outer.body) == 2
        and isinstance(final, ast.Expr)
        and name(final.value) == total
    ):
        raise Unsupported
    array, call = assignment(outer.body[0])
    loop = outer.body[1]
    if not (
        isinstance(call, ast.Call)
        and isinstance(loop, ast.For)
        and not loop.orelse
        and name(loop.iter) == array
        and len(loop.body) == 1
        and isinstance(loop.body[0], ast.AugAssign)
        and name(loop.body[0].target) == total
    ):
        raise Unsupported
    item = name(loop.target)
    index = name(outer.target)
    if len({item, index, array, total, name(call.func), "range"}) != 6:
        raise Unsupported
    # Replies must not affect the next call's arguments or the iteration bounds.
    stream = ast.For(target=outer.target, iter=outer.iter, body=[ast.Expr(value=call)], orelse=[])
    calls = Lower().emit([stream])
    if {item, array, total}.intersection(calls.reads):
        raise Unsupported
    columns = Columns(item)
    program, width = columns.compile(loop.body[0])
    return Fold(calls, total, seed.value, array, item, tuple(columns.keys), program, width)
