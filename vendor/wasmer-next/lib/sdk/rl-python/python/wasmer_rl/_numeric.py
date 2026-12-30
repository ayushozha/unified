"""Lower small integer programs to metered, import-free Wasm.

Only generated identifiers and bounded integer literals enter the module.
A rejected plan or a trap is side-effect free. The caller can run the original
source in WASIX until the first external call, never after invoking a tool.
"""

import ast
import io
import struct
import tokenize
from dataclasses import dataclass

from . import _periodic
from ._native import Program

MAX_SOURCE = 2048
MAX_NODES = 192
MAX_VARS = 32
MAX_ARGS = 64
# One count and a full set of scalar inputs must fit beside the saved rows.
MAX_ITEMS = MAX_ARGS - MAX_VARS - 1
MAX_EXCHANGES = 4096
PAGE = 65536
TEXT_CODEC = "utf-32-le"
CHAR_BYTES = 4
MAX_CHARS = PAGE // CHAR_BYTES
LIST_PAGES = 32
MAX_FIELDS = 4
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
_COMPARE = {
    ast.Eq: "eq",
    ast.NotEq: "ne",
    ast.Lt: "lt_s",
    ast.LtE: "le_s",
    ast.Gt: "gt_s",
    ast.GtE: "ge_s",
}


# A UTF-32 literal occupies the start of the page. The guest copies each
# additional code point. The pinned WASIX interpreter has a 32-bit ssize_t.
_TEXT = f"""(func $repeat (param $unit i64) (param $times i64) (result i64)
    (local $size i64) (local $pos i64)
    (if (i32.or (i64.lt_s (local.get $times) (i64.const -2147483648))
                (i64.gt_s (local.get $times) (i64.const 2147483647))) (then unreachable))
    (if (i64.le_s (local.get $times) (i64.const 0)) (then (return (i64.const 0))))
    (local.set $size (i64.mul (local.get $unit) (local.get $times)))
    (if (i64.gt_u (local.get $size) (i64.const {MAX_CHARS})) (then unreachable))
    (local.set $pos (local.get $unit))
    (block (loop
        (br_if 1 (i64.ge_u (local.get $pos) (local.get $size)))
        (i32.store (i32.mul (i32.wrap_i64 (local.get $pos)) (i32.const {CHAR_BYTES}))
            (i32.load (i32.mul (i32.wrap_i64 (i64.rem_u (local.get $pos) (local.get $unit)))
                               (i32.const {CHAR_BYTES}))))
        (local.set $pos (i64.add (local.get $pos) (i64.const 1)))
        (br 0)))
    (local.get $size))
(func $codepoint (param $size i64) (param $index i64) (result i64)
    (if (i64.lt_s (local.get $index) (i64.const 0))
        (then (local.set $index (i64.add (local.get $index) (local.get $size)))))
    (if (i64.ge_u (local.get $index) (local.get $size)) (then unreachable))
    (i64.load32_u (i32.mul (i32.wrap_i64 (local.get $index)) (i32.const {CHAR_BYTES}))))"""


def text_literal(node):
    if isinstance(node, ast.Constant) and type(node.value) is str:
        return node.value, None
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Mult):
        for text, times in ((node.left, node.right), (node.right, node.left)):
            if isinstance(text, ast.Constant) and type(text.value) is str:
                return text.value, times
    return None


_COMPREHENSIONS = (ast.ListComp, ast.DictComp)


def reducer_call(node):
    if not isinstance(node, ast.Call) or len(node.args) != 1:
        return False
    return isinstance(node.args[0], _COMPREHENSIONS) or (
        isinstance(node.func, ast.Name)
        and (
            (node.func.id in ("sum", "len") and isinstance(node.args[0], ast.Name))
            or (node.func.id == "ord" and isinstance(node.args[0], ast.Subscript))
        )
    )


def dictionary_put():
    # After the count, each slot stores occupancy, the full key and its value.
    # Choose the largest power of two that fits the same budget as list rows.
    stride = 24
    slots = (LIST_PAGES * PAGE - 8) // stride
    mask = (1 << (slots.bit_length() - 1)) - 1
    return f"""(func $put (param $key i64) (param $value i64) (result i64)
        (local $first i32) (local $index i32) (local $cell i32) (local $used i64)
        (local.set $first (i32.and (i32.wrap_i64 (local.get $key)) (i32.const {mask})))
        (local.set $index (local.get $first))
        (block (loop
            (local.set $cell (i32.mul (local.get $index) (i32.const {stride})))
            (local.set $used (i64.load offset=8 (local.get $cell)))
            (br_if 1 (i64.eqz (local.get $used)))
            (br_if 1 (i64.eq (i64.load offset=16 (local.get $cell)) (local.get $key)))
            (local.set $index (i32.and (i32.add (local.get $index) (i32.const 1)) (i32.const {mask})))
            (br_if 0 (i32.ne (local.get $index) (local.get $first)))
            unreachable))
        (i64.store offset=8 (local.get $cell) (i64.const 1))
        (i64.store offset=16 (local.get $cell) (local.get $key))
        (i64.store offset=24 (local.get $cell) (local.get $value))
        (i64.sub (i64.const 1) (local.get $used)))"""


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
    reducers: tuple[str, ...] = ()
    array: str | None = None
    initialize: bool = False
    returns_array: bool = False
    text: bool = False
    returns_char: bool = False

    def run(self, scope, bindings):
        if self.uses_range and ("range" in scope or "range" in bindings):
            raise Unsupported
        if self.reducers and any(key in scope or key in bindings for key in self.reducers):
            raise Unsupported
        if self.tool and (self.tool in scope or not callable(bindings.get(self.tool))):
            raise Unsupported
        args = [scope.get(key) for key in self.reads]
        if not all(map(integer, args)):
            raise Unsupported
        if self.array and not self.initialize:
            prior = scope.get(self.array)
            if type(prior) is not list or len(prior) > MAX_ITEMS or not all(map(integer, prior)):
                raise Unsupported
            if any(value is prior and key != self.array for key, value in scope.items()):
                raise Unsupported
            args.extend((len(prior), *prior))
            args.extend([0] * (MAX_ITEMS - len(prior)))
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
        updates = dict(zip(self.writes, values[:n], strict=True))
        if self.array:
            size = updates[self.array]
            if not 0 <= size <= (MAX_CHARS if self.text else MAX_ITEMS):
                raise Unsupported
            with memoryview(world.snapshot()) as view:
                if self.text:
                    items = view[: size * CHAR_BYTES].tobytes().decode(TEXT_CODEC)
                else:
                    items = list(struct.unpack_from(f"<{size}q", view, 8))
            updates[self.array] = items
            if self.returns_array:
                return updates, (items if self.text else items.copy(),)
            if self.returns_char:
                return updates, (struct.pack("<I", values[n]).decode(TEXT_CODEC),)
        return updates, values[n:]


class Lower:
    def __init__(self):
        self.slots = {}
        self.reads = {}
        self.writes = {}
        self.helpers = {}
        self.loops = 0
        self.reducers = set()
        self.private = {}
        self.array = None
        self.text_data = None
        self.text_stores = 0
        self.initialize = False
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
        if key == self.array:
            raise Unsupported
        if key in self.private:
            return self.private[key]
        if key not in self.writes:
            self.reads[key] = self.slot(key)
        return f"(local.get {self.slot(key)})"

    def write(self, key, value):
        if key == self.array:
            raise Unsupported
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
        if reducer_call(node) and not isinstance(node.args[0], _COMPREHENSIONS):
            if node.keywords:
                raise Unsupported
            reducer = name(node.func)
            self.reducers.add(reducer)
            if reducer == "ord":
                return self.codepoint(node.args[0])
            key = name(node.args[0])
            if self.text_data is not None:
                if reducer != "len" or key != self.array:
                    raise Unsupported
                return f"(local.get {self.slot(key)})"
            count = self.sequence(key)
            size = f"(local.get {count})"
            return size if reducer == "len" else self.sum_rows(size, self.slot(object()))
        if isinstance(node, ast.Name):
            return self.read(name(node))
        if isinstance(node, ast.Constant) and integer(node.value):
            return f"(i64.const {node.value})"
        if isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub):
            return self.binary(ast.Sub, "(i64.const 0)", self.expr(node.operand))
        if isinstance(node, ast.BinOp):
            return self.binary(type(node.op), self.expr(node.left), self.expr(node.right))
        raise Unsupported

    def comparison(self, test):
        if not isinstance(test, ast.Compare) or len(test.ops) != 1 or type(test.ops[0]) not in _COMPARE:
            raise Unsupported
        left, right = self.value(test.left), self.value(test.comparators[0])
        return f"(i64.{_COMPARE[type(test.ops[0])]} {left} {right})"

    def statement(self, node):
        if isinstance(node, ast.Assign) and len(node.targets) == 1:
            target = name(node.targets[0])
            literal = text_literal(node.value)
            if literal is not None:
                self.text(target, *literal)
            elif (
                target == self.array
                and isinstance(node.value, ast.BinOp)
                and isinstance(node.value.op, ast.Add)
                and name(node.value.left) == target
            ):
                self.extend_text(node.value.right)
            elif isinstance(node.value, ast.List):
                if len(node.value.elts) > MAX_ITEMS:
                    raise Unsupported
                values = [self.expr(item) for item in node.value.elts]
                count = self.sequence(target, initialize=True)
                self.body.append(f"(local.set {count} (i64.const 0))")
                for value in values:
                    self.push(count, value)
            else:
                self.write(target, self.value(node.value))
        elif isinstance(node, ast.AugAssign):
            key = name(node.target)
            if key == self.array and isinstance(node.op, ast.Add):
                self.extend_text(node.value)
            else:
                self.write(key, self.binary(type(node.op), self.read(key), self.value(node.value)))
        elif isinstance(node, ast.If) and self.text_data is not None:
            self.body.append(f"(if {self.comparison(node.test)}")
            # A skipped arm must never publish an uninitialized local.
            assigned = len(self.writes)
            for label, arm in (("then", node.body), ("else", node.orelse)):
                if arm:
                    self.body.append(f"({label}")
                    for sub in arm:
                        self.statement(sub)
                    if len(self.writes) != assigned:
                        raise Unsupported
                    self.body.append(")")
            self.body.append(")")
        elif isinstance(node, ast.Assert) and node.msg is None:
            check = self.comparison(node.test)
            if not self.reducers:
                raise Unsupported
            self.body.append(f"(if (i32.eqz {check}) (then unreachable))")
        elif isinstance(node, ast.Expr) and self.stream is not None:
            self.record(node.value)
        elif isinstance(node, ast.Expr) and isinstance(node.value, ast.Call):
            self.append(node.value)
        elif isinstance(node, ast.For) and not node.orelse:
            self.for_range(node)
        else:
            raise Unsupported

    def range_setup(self, call):
        if (
            not isinstance(call, ast.Call)
            or name(call.func) != "range"
            or call.keywords
            or not 1 <= len(call.args) <= 3
            or "range" in self.writes
        ):
            raise Unsupported
        # A write to the loop variable cannot change the traversal.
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
        return i, step, test

    def advance(self, i, step, test):
        advance = self.binary(ast.Add, f"(local.get {i})", f"(local.get {step})")
        self.body.append(f"(local.set {i} {advance}) (br_if 0 {test}))")

    def for_range(self, node):
        i, step, test = self.range_setup(node.iter)
        end = self.slot((self.loops, 1))
        checked = len(self.body)
        # A zero-trip statement loop could leave names unbound.
        self.body.append(
            f"(if (i32.or (i64.eqz (local.get {step})) (i32.eqz {test})) (then unreachable)) (loop"
        )
        self.write(name(node.target), f"(local.get {i})")
        for sub in node.body:
            self.statement(sub)
        self.advance(i, step, test)

        # Build the original loop first. This also validates all names,
        # expressions and data dependencies for the optional rewrite.
        if fast := _periodic.reduction(self, node, i, end, step):
            self.scratch = _periodic.LOCALS
            self.body.insert(checked, fast)
            self.body.append("))")

    def value(self, node):
        """Consume a private comprehension before its storage can be reused."""
        if not reducer_call(node) or not isinstance(node.args[0], _COMPREHENSIONS):
            return self.expr(node)
        if self.text_data is not None or "put" in self.helpers:
            raise Unsupported
        reducer, comp = name(node.func), node.args[0]
        if reducer not in ("len", "sum") or node.keywords or len(comp.generators) != 1:
            raise Unsupported
        gen = comp.generators[0]
        if gen.is_async or gen.ifs:
            raise Unsupported
        dictionary = isinstance(comp, ast.DictComp)
        if dictionary:
            # The table requires a fresh zeroed world. Never reuse it inside
            # an enclosing loop or alias any other guest data.
            if reducer != "len" or self.loops or self.array or self.stream is not None:
                raise Unsupported
            fields = [comp.key, comp.value]
        elif isinstance(comp.elt, ast.Tuple):
            if reducer != "len" or len(comp.elt.elts) > MAX_FIELDS:
                raise Unsupported
            fields = comp.elt.elts
        else:
            fields = [comp.elt]

        # Evaluate range arguments in the enclosing scope. Only the element
        # sees the private induction variable, even if it shadows a global.
        self.reducers.add(reducer)
        i, step, test = self.range_setup(gen.iter)
        self.private[name(gen.target)] = f"(local.get {i})"
        values = [self.expr(field) for field in fields]
        self.private.clear()

        # Empty tuples share one zero-arity value, initialized once per list.
        if not values:
            self.body.append("(i64.store (i32.const 8) (i64.const 0))")
        count = self.slot((self.loops, "count"))
        size = f"(local.get {count})"
        self.body.append(f"""(local.set {count} (i64.const 0))
            (if (i64.eqz (local.get {step})) (then unreachable))
            (block (br_if 0 (i32.eqz {test})) (loop""")
        if dictionary:
            self.helpers["put"] = dictionary_put()
            # Wasm evaluates both arguments left-to-right even on replacement.
            increment = f"(call $put {values[0]} {values[1]})"
        else:
            self.store_row(size, values)
            increment = "(i64.const 1)"
        self.body.append(f"(local.set {count} (i64.add {size} {increment}))")
        self.advance(i, step, test)
        self.body.append(f") (i64.store (i32.const 0) {size})")
        if reducer == "len":
            return size

        return self.sum_rows(size, i)

    def store_row(self, size, values):
        base = 8
        if not values:
            values = ["(i64.const 8)"]
            base = 16
        stride = 8 * len(values)
        capacity = (LIST_PAGES * PAGE - base) // stride
        self.body.append(f"(if (i64.ge_u {size} (i64.const {capacity})) (then unreachable))")
        address = f"(i32.mul (i32.wrap_i64 {size}) (i32.const {stride}))"
        for col, value in enumerate(values):
            self.body.append(f"(i64.store offset={base + 8 * col} {address} {value})")

    def sum_rows(self, size, i):
        # Both kinds of integer lists have a length followed by packed i64s.
        total = self.slot(object())
        pos = f"(local.get {i})"
        element = f"(i64.load offset=8 (i32.mul (i32.wrap_i64 {pos}) (i32.const 8)))"
        add = self.binary(ast.Add, f"(local.get {total})", element)
        self.body.append(f"""(local.set {total} (i64.const 0)) (local.set {i} (i64.const 0))
            (block (br_if 0 (i64.eqz {size})) (loop
            (local.set {total} {add})
            (local.set {i} (i64.add {pos} (i64.const 1)))
            (br_if 0 (i64.lt_u {pos} {size}))))""")
        return f"(local.get {total})"

    def text(self, key, literal, times):
        repeats = "(i64.const 1)" if times is None else self.expr(times)
        if self.array or self.loops or self.stream is not None or key in self.slots:
            raise Unsupported
        data = "".join(f"\\{byte:02x}" for byte in literal.encode(TEXT_CODEC))
        self.text_data = f'(data (i32.const 0) "{data}")'
        self.helpers["text"] = _TEXT
        self.write(key, f"(call $repeat (i64.const {len(literal)}) {repeats})")
        self.array = key
        self.initialize = True

    def extend_text(self, node):
        # Only this local can reference the live prefix. Read any indexed
        # character using the old length and publish the new length last.
        if self.text_data is None:
            raise Unsupported
        if isinstance(node, ast.Subscript):
            chars = [f"(i32.wrap_i64 {self.codepoint(node)})"]
        elif isinstance(node, ast.Constant) and type(node.value) is str:
            data = node.value.encode(TEXT_CODEC)
            chars = [f"(i32.const {cp})" for (cp,) in struct.iter_unpack("<I", data)]
        else:
            raise Unsupported
        self.text_stores += len(chars)
        if self.text_stores > MAX_NODES:
            raise Unsupported
        count = self.slot(self.array)
        size = f"(local.get {count})"
        self.body.append(f"(if (i64.gt_u {size} (i64.const {MAX_CHARS - len(chars)})) (then unreachable))")
        address = f"(i32.mul (i32.wrap_i64 {size}) (i32.const {CHAR_BYTES}))"
        for pos, char in enumerate(chars):
            self.body.append(f"(i32.store offset={pos * CHAR_BYTES} {address} {char})")
        self.body.append(f"(local.set {count} (i64.add {size} (i64.const {len(chars)})))")

    def codepoint(self, node):
        if self.text_data is None or name(node.value) != self.array:
            raise Unsupported
        return f"(call $codepoint (local.get {self.slot(self.array)}) {self.expr(node.slice)})"

    def sequence(self, key, *, initialize=False):
        # The list owns its local (a live count) and the whole memory page.
        # Never let a scalar read or assignment use that local as an integer.
        if self.text_data is not None or self.loops or self.stream is not None:
            raise Unsupported
        if self.array is None:
            if key in self.slots:
                raise Unsupported
            self.array = key
            self.initialize = initialize
            self.writes[key] = self.slot(key)
        elif self.array != key or initialize:
            raise Unsupported
        return self.writes[key]

    def push(self, count, value):
        size = f"(local.get {count})"
        self.body.append(f"""(if (i64.ge_u {size} (i64.const {MAX_ITEMS})) (then unreachable))
            (i64.store offset=8 (i32.mul (i32.wrap_i64 {size}) (i32.const 8)) {value})
            (local.set {count} (i64.add {size} (i64.const 1)))""")

    def append(self, call):
        if (
            not isinstance(call.func, ast.Attribute)
            or call.func.attr != "append"
            or len(call.args) != 1
            or call.keywords
        ):
            raise Unsupported
        self.push(self.sequence(name(call.func.value)), self.expr(call.args[0]))

    def restore_rows(self, count):
        # Restore the complete active prefix. Never evaluate user expressions
        # on padding, or let the count select an address outside this region.
        rows = [
            f"""(br_if 0 (i64.eq (local.get $n) (i64.const {i})))
            (i64.store (i32.const {8 * (i + 1)}) (local.get $x{i}))"""
            for i in range(MAX_ITEMS)
        ]
        self.body.insert(
            0,
            f"""(if (i64.gt_u (local.get $n) (i64.const {MAX_ITEMS})) (then unreachable))
            (local.set {count} (local.get $n)) (block {" ".join(rows)})""",
        )
        return " (param $n i64)" + "".join(f" (param $x{i} i64)" for i in range(MAX_ITEMS))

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
            and not reducer_call(body[-1].value)
            and len(body[-1].targets) == 1
        ):
            target = name(body[-1].targets[0])
            if last is not None and name(last) != target:
                raise Unsupported
            last = body.pop().value
        for node in body:
            self.statement(node)
        returns_array = isinstance(last, ast.Name) and last.id == self.array
        returns_char = isinstance(last, ast.Subscript)
        if self.stream is not None:
            tool, keys = self.call
            extra = ["(i64.extend_i32_u (local.get $count))"]
        elif isinstance(last, ast.Call) and isinstance(last.func, ast.Attribute):
            if target is not None:
                # Assigning the result of append must bind Python None.
                raise Unsupported
            self.append(last)
            returns = False
            extra = []
        elif returns_array:
            extra = []
        elif returns_char:
            extra = [self.codepoint(last)]
        elif isinstance(last, ast.Call) and not reducer_call(last):
            tool, keys, extra = self.call_args(last)
        elif last is not None:
            extra = [self.value(last)]
        else:
            extra = []
        params = " ".join(f"(param {v} i64)" for v in self.reads.values())
        local = " ".join(f"(local {v} i64)" for k, v in self.slots.items() if k not in self.reads)
        out = [f"(local.get {v})" for v in self.writes.values()] + extra
        if (self.loops and "range" in self.writes) or len(out) > MAX_VARS:
            raise Unsupported
        if self.reducers:
            if tool or self.reducers.intersection(self.writes):
                raise Unsupported
        elif not (out or tool):
            raise Unsupported
        pages = LIST_PAGES if self.reducers else 0
        if self.text_data is not None:
            if tool or self.stream is not None:
                raise Unsupported
            pages = 1
        elif self.array:
            if tool or self.loops or self.stream is not None:
                raise Unsupported
            pages = 1
            count = self.writes[self.array]
            if not self.initialize:
                params += self.restore_rows(count)
            self.body.append(f"(i64.store (i32.const 0) (local.get {count}))")
        if self.stream is not None:
            pages = (MAX_EXCHANGES * self.row.size + PAGE - 1) // PAGE
            local += " (local $count i32) (local $offset i32)"
        wat = f"""(module (memory (export "memory") {pages} {pages})
            {self.text_data or ""}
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
            tuple(sorted(self.reducers)),
            self.array,
            self.initialize,
            returns_array,
            self.text_data is not None,
            returns_char,
        )


def lower(source, alternate=None):
    # The host never executes or compiles source to Python bytecode. Bound
    # work before parsing, including deep unary, bracket and operator chains.
    if len(source) > MAX_SOURCE or sum(not c.isalnum() and not c.isspace() for c in source) > MAX_NODES:
        return None
    try:
        # Keep the same byte limit. Unicode identifiers and comments still
        # defer to WASIX. Named escapes depend on the host Unicode version.
        if "\\N{" in source or len(source.encode()) > MAX_SOURCE:
            return None
        if not source.isascii():
            tokens = tokenize.generate_tokens(io.StringIO(source).readline)
            if any(t.type != tokenize.STRING and not t.string.isascii() for t in tokens):
                return None
        tree = ast.parse(source, feature_version=(3, 11))
        if sum(1 for _ in ast.walk(tree)) > MAX_NODES:
            return None
        try:
            return Lower().emit(tree.body.copy())
        except Unsupported:
            return alternate(tree.body) if alternate is not None else None
    except (Unsupported, ValueError, OverflowError, RecursionError, SyntaxError, tokenize.TokenError):
        return None
