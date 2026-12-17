"""Public ChronoLab turns. Private labels and evaluation code live elsewhere."""

import ast
import json
import re
import sqlite3

from chronolab import FEATURES
from chronolab_contract import SERVICE_PATHS
from chronolab_env import ACTIONS
from chronolab_ledger import TABLES

MAX_INPUT = 4096
MAX_OUTPUT = 8192
MAX_QUERY = 1024
MAX_ROWS = 8
QUERY_STEPS = 20_000
MIN_TURNS = 4
PUBLIC_TABLES = (*TABLES, "model_registry")
AGGREGATES = ("avg", "count", "max", "min", "sum", "abs", "round")
LIMITS = {
    sqlite3.SQLITE_LIMIT_LENGTH: MAX_OUTPUT,
    sqlite3.SQLITE_LIMIT_COLUMN: 16,
    sqlite3.SQLITE_LIMIT_VARIABLE_NUMBER: 0,
    sqlite3.SQLITE_LIMIT_EXPR_DEPTH: 32,
    sqlite3.SQLITE_LIMIT_COMPOUND_SELECT: 4,
}
QUERY_FAILURES = (
    sqlite3.SQLITE_ERROR,
    sqlite3.SQLITE_AUTH,
    sqlite3.SQLITE_INTERRUPT,
    sqlite3.SQLITE_TOOBIG,
    sqlite3.SQLITE_MISMATCH,
)


class ToolError(ValueError):
    """A rejected command. Operational failures must propagate separately."""


def _read_only(op, table, name, schema, trigger):
    if op == sqlite3.SQLITE_SELECT:
        return sqlite3.SQLITE_OK
    if op == sqlite3.SQLITE_READ and table in PUBLIC_TABLES and schema in ("main", None) and trigger is None:
        return sqlite3.SQLITE_OK
    if op == sqlite3.SQLITE_FUNCTION and name in AGGREGATES:
        return sqlite3.SQLITE_OK
    return sqlite3.SQLITE_DENY


def query(db, sql):
    """Use the episode's own connection, which has no other callbacks."""
    if len(sql.encode()) > MAX_QUERY or not re.match(r"(?i)select\b", sql.strip()):
        raise ToolError("expected a short SELECT")
    original = {}
    cursor = db.cursor()
    try:
        for kind, limit in LIMITS.items():
            original[kind] = db.getlimit(kind)
            db.setlimit(kind, min(original[kind], limit))
        db.set_authorizer(_read_only)
        db.set_progress_handler(lambda: 1, QUERY_STEPS)
        cursor.execute(sql)
        rows = cursor.fetchmany(MAX_ROWS + 1)
        result = {
            "columns": [item[0] for item in cursor.description],
            "rows": rows[:MAX_ROWS],
            "more": len(rows) > MAX_ROWS,
        }
        if len(json.dumps(result, allow_nan=False)) > MAX_OUTPUT // 2:
            raise ToolError("result too large")
        return result
    except sqlite3.DatabaseError as exc:
        if getattr(exc, "sqlite_errorcode", None) not in QUERY_FAILURES and not isinstance(
            exc, sqlite3.ProgrammingError
        ):
            raise
        raise ToolError("invalid or over-budget query") from exc
    except (ValueError, TypeError) as exc:
        raise ToolError("invalid query result") from exc
    finally:
        cursor.close()
        db.set_progress_handler(None, 0)
        db.set_authorizer(None)
        for kind, value in original.items():
            db.setlimit(kind, value)


def python_call(text):
    try:
        expr = ast.parse(text.strip(), mode="eval").body
    except (SyntaxError, RecursionError, ValueError) as exc:
        raise ToolError("invalid Python expression") from exc
    if not isinstance(expr, ast.Call) or not isinstance(expr.func, ast.Name) or expr.keywords:
        raise ToolError("expected one call")
    name = expr.func.id
    if name in ACTIONS and not expr.args:
        return ("action", name)
    if len(expr.args) == 1 and isinstance(expr.args[0], ast.Constant):
        arg = expr.args[0].value
        if type(arg) is str and (
            (name == "mean" and arg in FEATURES) or (name == "read" and arg in SERVICE_PATHS)
        ):
            return name, arg
    raise ToolError("unsupported call or argument")


def unpack(data):
    if type(data) is not bytes or len(data) > MAX_INPUT:
        raise ToolError("invalid envelope")
    try:
        text = json.loads(data.decode("utf-8"))
        if type(text) is not str:
            raise ValueError
        text = text.strip()
        text.encode("utf-8")
    except (ValueError, RecursionError) as exc:
        raise ToolError("expected a JSON string") from exc
    if text in ("<submit/>", "<pytest/>"):
        return text[1:-2], None
    match = re.fullmatch(r"<(sql|python)>(.+)</\1>", text, re.DOTALL)
    if match:
        kind, body = match.groups()
        return python_call(body) if kind == "python" else ("sql", body)
    match = re.fullmatch(r'<patch file="([^"]+)">(.+)</patch>', text, re.DOTALL)
    if match and match[1] in SERVICE_PATHS:
        return "patch", (match[1], match[2].strip())
    raise ToolError("unknown command")


class Session:
    """Exactly one tagged call per attempt, including rejected requests."""

    def __init__(self, app):
        self.app = app
        self.attempts = 0
        self.errors = 0
        self.submitted = False

    def _tool(self, kind, arg):
        app = self.app
        if kind == "sql":
            return query(app.book.db, arg)
        if kind == "read":
            return app.files()[arg]
        if kind == "mean":
            return float(app.stream.frame[arg].mean())
        if kind == "patch":
            try:
                app.patch(*arg)
            except (ValueError, TypeError) as exc:
                raise ToolError("invalid repair") from exc
            return arg[0]
        if kind == "pytest":
            report = app.run_pytest()
            if (
                report["errors"]
                or report["skipped"]
                or not report["collected"]
                or report["exit"] not in (0, 1)
            ):
                raise RuntimeError("public test runner failed")
            return {key: report[key] for key in ("passed", "failed", "complete")}
        if kind == "submit":
            if self.attempts < MIN_TURNS:
                raise ToolError("submit after at least four calls")
            self.submitted = True
        return None

    def respond(self, data):
        if self.app.done:
            raise RuntimeError("episode already ended")
        self.attempts += 1
        error = None
        result = None
        action = "observe"
        try:
            kind, arg = unpack(data)
            if kind == "action":
                action = arg
            else:
                result = self._tool(kind, arg)
        except ToolError as exc:
            error = str(exc)
        _, _, _, _, info = self.app.step(ACTIONS.index(action))
        if not info["applied"]:
            error = "action could not be applied"
        while self.submitted and not self.app.done:
            self.app.step(ACTIONS.index("observe"))
        self.errors += int(error is not None)
        response = {
            "ok": error is None,
            "error": error,
            "turn": self.app.ticks,
            "result": result,
            "equity_cents": self.app.equity,
            "done": self.app.done,
            "submitted": self.submitted,
        }
        output = json.dumps(response, allow_nan=False, separators=(",", ":")).encode()
        if len(output) > MAX_OUTPUT:
            raise RuntimeError("oversized tool response")
        return output
