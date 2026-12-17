"""Public service files for a live WASIX guest. No grading data is loaded here."""

import ast
import sys
from pathlib import Path
from types import CodeType, FunctionType

import numpy as np
from chronolab_contract import APP, MARGIN_CENTS, MAX_UNIT_DEMAND, SERVICE_PATHS
from chronolab_env import ChronoLab
from chronolab_ledger import LOT_COSTS

MAX_SOURCE_BYTES = 1024
MAX_NODES = 32
MAX_FACTOR = 10_000
MAX_PRICE = MAX_FACTOR
MONEY_LIMIT = 1_000_000

PUBLIC_TESTS = b"""
from chronolab_services import load_service

def test_invoice():
    assert load_service("/app/checkout.py")(125, 2) == 250

def test_price():
    assert load_service("/app/pricing.py")(150, 75) == 225

def test_gate():
    allow = load_service("/app/risk.py")
    assert allow(0.4, 0.5)
    assert not allow(0.6, 0.5)
"""


def _money_bounds(node, bounds):
    """Check every possible lot price and shipment size before installing the edit."""
    if isinstance(node, ast.Constant):
        return node.value, node.value
    if isinstance(node, ast.Name):
        return bounds[node.id]
    if not isinstance(node, ast.BinOp):
        raise TypeError("amounts require integer arithmetic")
    a, b = _money_bounds(node.left, bounds)
    c, d = _money_bounds(node.right, bounds)
    if isinstance(node.op, ast.Add):
        return a + c, b + d
    if isinstance(node.op, ast.Sub):
        return a - d, b - c
    if isinstance(node.op, ast.Mult):
        values = (a * c, a * d, b * c, b * d)
        return min(values), max(values)
    if isinstance(node.op, ast.FloorDiv) and c == d and c > 0:
        return a // c, b // c
    raise ValueError("unsupported price operation")


def _check_amount(name, expr):
    if name == "quote":
        bounds = {"cost_cents": (LOT_COSTS[0], LOT_COSTS[-1]), "margin_cents": (MARGIN_CENTS, MARGIN_CENTS)}
        limit = MAX_PRICE
    else:
        bounds = {"unit_cents": (0, MAX_PRICE), "units": (1, MAX_UNIT_DEMAND)}
        limit = MONEY_LIMIT
    low, high = _money_bounds(expr, bounds)
    if not 0 <= low <= high <= limit:
        raise ValueError("amount may be out of range")


def validate_source(path, source):
    if type(path) is not str or path not in SERVICE_PATHS:
        raise ValueError("unknown service file")
    if type(source) is not str or len(source.encode()) > MAX_SOURCE_BYTES:
        raise ValueError("invalid service source size")
    try:
        tree = ast.parse(source)
    except (SyntaxError, ValueError, RecursionError) as err:
        raise ValueError("invalid service syntax") from err
    if len(tree.body) != 1 or not isinstance(tree.body[0], ast.FunctionDef):
        raise ValueError("expected one function")
    fn = tree.body[0]
    signature = SERVICE_PATHS[path]
    if (
        fn.decorator_list
        or fn.returns
        or getattr(fn, "type_params", None)
        or f"{fn.name}({ast.unparse(fn.args)})" != signature
        or len(fn.body) != 1
        or not isinstance(fn.body[0], ast.Return)
        or not fn.body[0].value
    ):
        raise ValueError("expected one return in " + signature)
    expr = fn.body[0].value
    names = {param.arg for param in fn.args.args}
    nodes = list(ast.walk(expr))
    if len(nodes) > MAX_NODES:
        raise ValueError("expression too large")
    for node in nodes:
        if isinstance(node, ast.Constant):
            if type(node.value) is not int or not 0 <= node.value <= MAX_FACTOR:
                raise ValueError("expected a small nonnegative integer")
        elif isinstance(node, ast.Name):
            if node.id not in names:
                raise ValueError("unknown argument")
        elif isinstance(node, ast.BinOp):
            if isinstance(node.op, ast.FloorDiv) and (
                not isinstance(node.right, ast.Constant) or not node.right.value
            ):
                raise ValueError("division requires a positive constant")
        elif not isinstance(
            node,
            (
                ast.Mult,
                ast.Add,
                ast.Sub,
                ast.FloorDiv,
                ast.Load,
                ast.Compare,
                ast.Lt,
                ast.Gt,
                ast.LtE,
                ast.GtE,
            ),
        ):
            raise TypeError("unsupported service operation")
    if fn.name == "allow":
        if (
            not isinstance(expr, ast.Compare)
            or len(expr.ops) != 1
            or any(isinstance(n, ast.Compare) and n is not expr for n in nodes)
        ):
            raise ValueError("risk requires a single comparison")
    else:
        _check_amount(fn.name, expr)
    return tree, fn.name


def _validate(path, source):
    tree, name = validate_source(path, source)
    if sys.platform not in ("wasi", "wasix"):
        raise RuntimeError("service code runs in the WASIX guest only")
    # Build only the validated function. Do not execute a module body or
    # consult sys.modules, which may still contain a previous revision.
    module = compile(tree, path, "exec")
    (code,) = (item for item in module.co_consts if isinstance(item, CodeType))
    func = FunctionType(code, {"__builtins__": {}}, name)
    if name == "allow":
        decisions = func(np.array([0.0, 0.5, 1.0]), 0.5)
        if not isinstance(decisions, np.ndarray) or decisions.shape != (3,) or decisions.dtype != np.bool_:
            raise ValueError("risk must return one decision per score")
    return name, func


def load_service(path):
    if type(path) is not str or path not in SERVICE_PATHS:
        raise ValueError("unknown service file")
    return _validate(path, Path(path).read_text(encoding="utf-8"))[1]


class Services(ChronoLab):
    def __init__(self, settings, files):
        if sys.platform not in ("wasi", "wasix"):
            raise RuntimeError("service files live in the WASIX guest only")
        if set(files) != SERVICE_PATHS.keys():
            raise ValueError("incomplete service set")
        Path(APP).mkdir(exist_ok=True)
        self.functions = {}
        for path, source in files.items():
            self.patch(path, source)
        super().__init__(**settings)

    def patch(self, path, source):
        name, func = _validate(path, source)
        target = Path(path)
        temp = target.with_suffix(".new")
        try:
            temp.write_text(source, encoding="utf-8")
            temp.replace(target)
        finally:
            temp.unlink(missing_ok=True)
        self.functions[name] = func

    def files(self):
        return {path: Path(path).read_text(encoding="utf-8") for path in SERVICE_PATHS}

    def _accept(self, scores):
        return self.functions["allow"](scores, self.threshold)

    def _sale(self, cost, units):
        price = self.functions["quote"](cost, MARGIN_CENTS)
        return self.functions["invoice"](price, units)

    def run_pytest(self):
        from guest_pytest import run_suite

        return run_suite(PUBLIC_TESTS, workspace="/tmp")
