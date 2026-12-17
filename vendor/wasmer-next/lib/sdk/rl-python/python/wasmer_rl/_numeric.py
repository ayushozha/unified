"""Lower small integer programs to metered, import-free Wasm.

Only generated identifiers and bounded integer literals enter the module.
A rejected plan or a trap is side-effect free. The caller can run the original
source in WASIX until the first external call, never after invoking a tool.
"""

import ast
import struct
from dataclasses import dataclass

from . import _periodic
from ._native import Program

MAX_SOURCE = 2048
MAX_NODES = 192
MAX_VARS = 32
MAX_EXCHANGES = 4096
PAGE = 65536
FUEL = 8_000_000
I64_MIN = -(1 << 63)
I64_MAX = (1 << 63) - 1


class Unsupported(Exception):
    """Delegate to Python before invoking any host function."""


class TooManyCalls(Exception):
    """Refuse to dispatch a partially materialized stream."""


def integer(value):
    return type(value) is int and I64_MIN <= value <= I64_MAX


def name(node):
    if not isinstance(node, ast.Name) or node.id.startswith("__"):
        raise Unsupported
    return node.id


# Trap on signed overflow instead of returning wrapping Wasm arithmetic.
# x*y also traps on MIN/-1 in the quotient check, where Python must widen.
_CHECKS = {
    ast.Add: ("add", "(i64.and (i64.xor (local.get 0) (local.get 2)) (i64.xor (local.get 1) (local.get 2)))"),
    ast.Sub: ("sub", "(i64.and (i64.xor (local.get 0) (local.get 1)) (i64.xor (local.get 0) (local.get 2)))"),
}
_HELPERS = {
    op: f"""(func ${kind} (param i64 i64) (result i64) (local i64)
        (local.set 2 (i64.{kind} (local.get 0) (local.get 1)))
        (if (i64.lt_s {overflow} (i64.const 0)) (then unreachable))
        (local.get 2))"""
    for op, (kind, overflow) in _CHECKS.items()
}
_HELPERS[ast.Mult] = """(func $mul (param i64 i64) (result i64) (local i64)
    (local.set 2 (i64.mul (local.get 0) (local.get 1)))
    (if (i64.ne (local.get 0) (i64.const 0))
        (then (if (i64.ne (i64.div_s (local.get 2) (local.get 0)) (local.get 1))
            (then unreachable))))
    (local.get 2))"""

# Signed Wasm division truncates toward zero. Python rounds down and takes
# the sign of the divisor for a nonzero remainder.
for _op, _kind, _value in (
    (ast.Mod, "mod", "(local.get 2)"),
    (ast.FloorDiv, "div", "(i64.div_s (local.get 0) (local.get 1))"),
):
    _adjusted = (
        "(i64.add (local.get 2) (local.get 1))" if _op is ast.Mod else f"(i64.sub {_value} (i64.const 1))"
    )
    _HELPERS[_op] = f"""(func ${_kind} (param i64 i64) (result i64) (local i64)
        (local.set 2 (i64.rem_s (local.get 0) (local.get 1)))
        (if (result i64) (i32.and (i64.ne (local.get 2) (i64.const 0))
            (i64.lt_s (i64.xor (local.get 2) (local.get 1)) (i64.const 0)))
            (then {_adjusted}) (else {_value})))"""

_PLAIN = {ast.BitAnd: "i64.and", ast.BitOr: "i64.or", ast.BitXor: "i64.xor"}


@dataclass(frozen=True, slots=True)
class Plan:
    program: Program
    reads: tuple[str, ...]
    writes: tuple[str, ...]
    uses_range: bool
    tool: str | None
    keywords: tuple[str, ...]
    target: str | None
    returns: bool
    row: struct.Struct | None = None

    def run(self, scope, bindings):
        if self.uses_range and ("range" in scope or "range" in bindings):
            raise Unsupported
        if self.tool and (self.tool in scope or not callable(bindings.get(self.tool))):
            raise Unsupported
        args = [scope.get(key) for key in self.reads]
        if not all(map(integer, args)):
            raise Unsupported
        try:
            world = self.program.create()
            result = world.call("run", *args)
        except (RuntimeError, TimeoutError) as exc:
            # No imports or effects. CPython can handle a wider integer,
            # a longer loop or the exact exception and partial assignments.
            raise Unsupported from exc
        values = result if isinstance(result, tuple) else (() if result is None else (result,))
        if self.row:
            count = values[-1]
            if not 0 <= count <= MAX_EXCHANGES:
                raise TooManyCalls
            view = memoryview(world.snapshot())[: count * self.row.size]
            if len(view) != count * self.row.size:
                raise TooManyCalls
            return {}, view
        n = len(self.writes)
        return dict(zip(self.writes, values[:n], strict=True)), values[n:]


class Lower:
    def __init__(self):
        self.slots = {}
        self.reads = {}
        self.writes = {}
        self.helpers = {}
        self.loops = 0
        self.scratch = ""
        self.stream = None
        self.body = []

    def slot(self, key):
        if key not in self.slots:
            if len(self.slots) >= MAX_VARS:
                raise Unsupported
            self.slots[key] = f"$v{len(self.slots)}"
        return self.slots[key]

    def read(self, key):
        if key not in self.writes:
            self.reads[key] = self.slot(key)
        return f"(local.get {self.slot(key)})"

    def write(self, key, value):
        self.writes[key] = self.slot(key)
        self.body.append(f"(local.set {self.slot(key)} {value})")

    def binary(self, op, x, y):
        if op in _PLAIN:
            return f"({_PLAIN[op]} {x} {y})"
        if op not in _HELPERS:
            raise Unsupported
        helper = self.helpers[op] = _HELPERS[op]
        return f"(call {helper.split()[1]} {x} {y})"

    def expr(self, node):
        if isinstance(node, ast.Name):
            return self.read(name(node))
        if isinstance(node, ast.Constant) and integer(node.value):
            return f"(i64.const {node.value})"
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
            return self.binary(ast.Sub, "(i64.const 0)", self.expr(node.operand))
        if isinstance(node, ast.BinOp):
            return self.binary(type(node.op), self.expr(node.left), self.expr(node.right))
        raise Unsupported

    def statement(self, node):
        if isinstance(node, ast.Assign) and len(node.targets) == 1:
            self.write(name(node.targets[0]), self.expr(node.value))
        elif isinstance(node, ast.AugAssign):
            key = name(node.target)
            self.write(key, self.binary(type(node.op), self.read(key), self.expr(node.value)))
        elif isinstance(node, ast.Expr) and self.stream is not None:
            self.record(node.value)
        elif isinstance(node, ast.For) and not node.orelse:
            self.for_range(node)
        else:
            raise Unsupported

    def for_range(self, node):
        call = node.iter
        if (
            not isinstance(call, ast.Call)
            or name(call.func) != "range"
            or call.keywords
            or not 1 <= len(call.args) <= 3
            or "range" in self.writes
        ):
            raise Unsupported
        # Separate iterator locals keep a write to the loop variable from
        # changing the traversal. A zero-trip loop could leave names unbound.
        self.loops += 1
        i, end, step = [self.slot((self.loops, k)) for k in range(3)]
        args = [self.expr(a) for a in call.args]
        if len(args) == 1:
            args.insert(0, "(i64.const 0)")
        if len(args) == 2:
            args.append("(i64.const 1)")
        for slot, value in zip((i, end, step), args, strict=True):
            self.body.append(f"(local.set {slot} {value})")
        checked = len(self.body)
        test = f"""(select (i64.lt_s (local.get {i}) (local.get {end}))
            (i64.gt_s (local.get {i}) (local.get {end}))
            (i64.gt_s (local.get {step}) (i64.const 0)))"""
        self.body.append(
            f"(if (i32.or (i64.eqz (local.get {step})) (i32.eqz {test})) (then unreachable)) (loop"
        )
        self.write(name(node.target), f"(local.get {i})")
        for sub in node.body:
            self.statement(sub)
        advance = self.binary(ast.Add, f"(local.get {i})", f"(local.get {step})")
        self.body.append(f"(local.set {i} {advance}) (br_if 0 {test}))")

        # Build the original loop first. This also validates all names,
        # expressions and data dependencies for the optional rewrite.
        if fast := _periodic.reduction(self, node, i, end, step):
            self.scratch = _periodic.LOCALS
            self.body.insert(checked, fast)
            self.body.append("))")

    def call_args(self, call):
        tool = name(call.func)
        if tool in self.writes or any(k.arg is None for k in call.keywords):
            raise Unsupported
        keys = tuple(k.arg for k in call.keywords)
        if len(set(keys)) != len(keys):
            raise Unsupported
        extra = [self.expr(a) for a in call.args] + [self.expr(k.value) for k in call.keywords]
        return tool, keys, extra

    def record(self, call):
        # Store the induction variable alongside the arguments. Callers can
        # observe its exact value after an exception or cancellation.
        tool, keys, arguments = self.call_args(call)
        values = [self.read(self.stream), *arguments]
        if len(values) > MAX_VARS:
            raise Unsupported
        self.row = struct.Struct("<" + "q" * len(values))
        self.call = tool, keys
        self.body.append(f"""(if (i32.ge_u (local.get $count) (i32.const {MAX_EXCHANGES}))
            (then (return {values[0]} (i64.const -1))))
            (local.set $offset (i32.mul (local.get $count) (i32.const {self.row.size})))""")
        for i, arg in enumerate(values):
            self.body.append(f"(i64.store offset={8 * i} (local.get $offset) {arg})")
        self.body.append("(local.set $count (i32.add (local.get $count) (i32.const 1)))")

    def emit(self, body):
        # Materialize only a single call whose arguments cannot depend on a
        # preceding reply. Every other effectful loop goes through Python.
        if (
            len(body) == 1
            and isinstance(body[0], ast.For)
            and not body[0].orelse
            and len(body[0].body) == 1
            and isinstance(body[0].body[0], ast.Expr)
            and isinstance(body[0].body[0].value, ast.Call)
        ):
            self.stream = name(body[0].target)

        # A trailing lookup may consume numeric results. It always happens
        # outside the speculative region, once, on the checkout thread.
        last = body.pop().value if body and isinstance(body[-1], ast.Expr) else None
        returns = last is not None
        target = tool = None
        keys = ()
        if (
            body
            and isinstance(body[-1], ast.Assign)
            and isinstance(body[-1].value, ast.Call)
            and len(body[-1].targets) == 1
        ):
            target = name(body[-1].targets[0])
            if last is not None and name(last) != target:
                raise Unsupported
            last = body.pop().value
        for node in body:
            self.statement(node)
        if self.stream is not None:
            tool, keys = self.call
            extra = ["(i64.extend_i32_u (local.get $count))"]
        elif isinstance(last, ast.Call):
            tool, keys, extra = self.call_args(last)
        elif last is not None:
            extra = [self.expr(last)]
        else:
            extra = []
        params = " ".join(f"(param {v} i64)" for v in self.reads.values())
        local = " ".join(f"(local {v} i64)" for k, v in self.slots.items() if k not in self.reads)
        out = [f"(local.get {v})" for v in self.writes.values()] + extra
        if (self.loops and "range" in self.writes) or len(out) > MAX_VARS or not (out or tool):
            raise Unsupported
        pages = 0
        if self.stream is not None:
            pages = (MAX_EXCHANGES * self.row.size + PAGE - 1) // PAGE
            local += " (local $count i32) (local $offset i32)"
        wat = f"""(module (memory (export "memory") {pages} {pages})
            {" ".join(self.helpers.values())}
            (func (export "run") {params} {"(result i64)" * len(out)}
            {local} {self.scratch} {" ".join(self.body)} {" ".join(out)}))"""
        return Plan(
            Program(wat, pages=max(pages, 1), fuel=FUEL),
            tuple(self.reads),
            tuple(self.writes),
            bool(self.loops),
            tool,
            keys,
            target,
            returns,
            self.row if self.stream else None,
        )


def lower(source, alternate=None):
    # The host never executes or compiles source to Python bytecode. Bound
    # work before parsing, including deep unary, bracket and operator chains.
    if (
        len(source) > MAX_SOURCE
        or not source.isascii()
        or sum(not c.isalnum() and not c.isspace() for c in source) > MAX_NODES
    ):
        return None
    try:
        tree = ast.parse(source, feature_version=(3, 11))
        if sum(1 for _ in ast.walk(tree)) > MAX_NODES:
            return None
        try:
            return Lower().emit(tree.body.copy())
        except Unsupported:
            return alternate(tree.body) if alternate is not None else None
    except (Unsupported, ValueError, OverflowError, RecursionError, SyntaxError):
        return None
