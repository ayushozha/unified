"""
Test 2: Real Python Libraries, 50 MB Financial Data & Live Web+Database Apps
Why it matters: Fast lightweight sandboxes look great on `1 + 1`, then break or stall when AI writes
real production Python using C extensions (`numpy`, `scikit-learn`, `sqlite3`), big 50 MB CSV files,
or local web APIs over sockets.

Tests 4 real-world tasks head-to-head across:
  1. Pydantic Monty 1.7.0 (real PyPI release)
  2. Server-Side Pyodide (Node.js Wasm Python)
  3. Wasmer 8 WASIX Python 3.13.15 + prebuilt native WASIX C-extension wheels (`numpy 2.5.1`, `scikit-learn 1.8.0`, `sqlite3`, `Flask` sockets)
  4. Unsandboxed Local Native Python 3.12 (speed reference — unsafe for untrusted AI code!)
"""
import json
import os
import pathlib
import subprocess
import time

import numpy as np
import pydantic_monty as pm

BASE = pathlib.Path(__file__).resolve().parent
SCRATCH = pathlib.Path("/Users/ayush/.gemini/antigravity/brain/aa5fd7cb-e0b1-455c-b599-727da5438575/scratch")
WASMER8_BIN = SCRATCH / "cargo-target" / "release" / "wasmer"
WASIX_PKGS = pathlib.Path("/Users/ayush/Desktop/01 Wasmer/examples/11-20-2026-sklearn-classifier/python-sklearn-classifier/pkgs")


def generate_50mb_financial_csv(csv_path: pathlib.Path):
    """Generates a deterministic ~50.1 MiB financial trade ledger CSV (1,900,000 rows)."""
    if csv_path.exists() and csv_path.stat().st_size >= 50_000_000:
        return csv_path.stat().st_size
    rng = np.random.default_rng(20261215)
    n_rows = 1_900_000
    syms = np.array(["NVDA", "AAPL", "MSFT", "GOOG", "AMZN", "META", "TSLA", "AVGO"])
    col_sym = syms[rng.integers(0, len(syms), size=n_rows)]
    prices = np.round(rng.uniform(45.0, 980.0, size=n_rows), 2)
    qtys = rng.integers(1, 500, size=n_rows)
    fees = np.round(rng.uniform(0.01, 2.50, size=n_rows), 2)
    with csv_path.open("w", buffering=4 * 1024 * 1024) as f:
        f.write("trade_id,symbol,price,qty,fee_usd\n")
        chunk = 40_000
        for start in range(0, n_rows, chunk):
            end = min(n_rows, start + chunk)
            lines = [
                f"{i},{col_sym[i]},{prices[i]:.2f},{qtys[i]},{fees[i]:.2f}\n"
                for i in range(start, end)
            ]
            f.writelines(lines)
    return csv_path.stat().st_size


CODE_TIER_A_MATH = """
s = 0
for i in range(1, 20000):
    s += (i * i) % 997
s
""".strip()

CODE_TIER_B_CSV_NUMPY_SQLITE = """
import sqlite3, numpy as np
mat = np.loadtxt(CSV_PATH, delimiter=',', skiprows=1, usecols=(2, 3), dtype=np.float64)
arr = mat[:, 0] * mat[:, 1]
con = sqlite3.connect(':memory:')
con.execute('CREATE TABLE summary (n INT, total REAL, p95 REAL)')
total = float(arr.sum())
p95 = float(np.percentile(arr, 95))
con.execute('INSERT INTO summary VALUES (?, ?, ?)', (int(arr.shape[0]), total, p95))
out = con.execute('SELECT n, round(total, 2), round(p95, 2) FROM summary').fetchone()
print('RESULT:', list(out))
""".strip()

CODE_TIER_B_PURE_PYTHON_FALLBACK = """
# Pure-Python fallback when native C extensions (numpy/sqlite3) are missing
from pathlib import Path
text = Path('/mnt/trades.csv').read_text()
vals = []
first = True
for line in text.splitlines():
    if first:
        first = False
        continue
    parts = line.split(',')
    vals.append(float(parts[2]) * float(parts[3]))
vals.sort()
n = len(vals)
total = round(sum(vals), 2)
p95 = round(vals[int(0.95 * (n - 1))], 2)
[n, total, p95]
""".strip()

CODE_TIER_C_SKLEARN = """
import numpy as np
from sklearn.linear_model import LogisticRegression
rng = np.random.default_rng(42)
X = rng.normal(size=(600, 8))
y = (X[:, 0] + 0.8 * X[:, 1] - 0.5 * X[:, 2] > 0).astype(int)
clf = LogisticRegression().fit(X[:450], y[:450])
print('RESULT:', round(float(clf.score(X[450:], y[450:])), 4))
""".strip()

CODE_TIER_D_SOCKET_WEBAPP = """
import json, sqlite3, threading, urllib.request
from http.server import BaseHTTPRequestHandler, HTTPServer

con = sqlite3.connect(':memory:', check_same_thread=False)
con.execute('CREATE TABLE bookings (id INT PRIMARY KEY, owner TEXT, room TEXT)')
con.execute("INSERT INTO bookings VALUES (1, 'Ayush', 'Boardroom-A')")

class App(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        row = con.execute('SELECT owner, room FROM bookings WHERE id=1').fetchone()
        body = json.dumps({'owner': row[0], 'room': row[1]}).encode()
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

srv = HTTPServer(('127.0.0.1', 0), App)
port = srv.server_address[1]
t = threading.Thread(target=srv.handle_request, daemon=True)
t.start()
with urllib.request.urlopen(f'http://127.0.0.1:{port}/booking', timeout=3) as resp:
    data = json.loads(resp.read().decode())
srv.server_close()
print('RESULT:', data)
""".strip()


def test_monty(csv_path: pathlib.Path) -> dict:
    out = {"runner": "Pydantic Monty 1.7.0", "tiers": {}}
    with pm.Monty(min_processes=1, max_processes=2, pre_warm=1) as monty:
        # Tier A
        with monty.checkout() as s:
            t0 = time.perf_counter()
            res = s.feed_run(CODE_TIER_A_MATH, skip_type_check=True)
            out["tiers"]["pure_math"] = {"ok": True, "ms": round((time.perf_counter() - t0) * 1000.0, 2), "result": res}

        # Tier B1: Real numpy + sqlite3 on 50 MB CSV
        with monty.checkout() as s:
            t0 = time.perf_counter()
            try:
                mount = [pm.MountDir(virtual_path="/mnt", host_path=str(csv_path.parent), mode="read-only", memory_usage_limit=256 * 1024 * 1024)]
                code = "CSV_PATH = '/mnt/trades.csv'\n" + CODE_TIER_B_CSV_NUMPY_SQLITE
                res = s.feed_run(code, mount=mount, skip_type_check=True)
                out["tiers"]["csv_50mb_numpy_sqlite"] = {"ok": True, "ms": round((time.perf_counter() - t0) * 1000.0, 2), "result": res}
            except Exception as e:
                out["tiers"]["csv_50mb_numpy_sqlite"] = {
                    "ok": False,
                    "ms": round((time.perf_counter() - t0) * 1000.0, 2),
                    "error": f"{type(e).__name__}: {str(e)[:140]}",
                }

        # Tier B2: Pure Python fallback on 50 MB CSV (Syrus's exact test: what if you rewrite without C extensions in Monty?)
        with monty.checkout() as s:
            t0 = time.perf_counter()
            try:
                mount = [pm.MountDir(virtual_path="/mnt", host_path=str(csv_path.parent), mode="read-only", memory_usage_limit=256 * 1024 * 1024)]
                res = s.feed_run(CODE_TIER_B_PURE_PYTHON_FALLBACK, mount=mount, skip_type_check=True)
                out["tiers"]["csv_50mb_pure_python_fallback"] = {
                    "ok": True,
                    "ms": round((time.perf_counter() - t0) * 1000.0, 2),
                    "result": res,
                }
            except Exception as e:
                out["tiers"]["csv_50mb_pure_python_fallback"] = {
                    "ok": False,
                    "ms": round((time.perf_counter() - t0) * 1000.0, 2),
                    "error": f"{type(e).__name__}: {str(e)[:140]}",
                }

        # Tier C: scikit-learn ML grader
        with monty.checkout() as s:
            t0 = time.perf_counter()
            try:
                res = s.feed_run(CODE_TIER_C_SKLEARN, skip_type_check=True)
                out["tiers"]["sklearn_ml_grader"] = {"ok": True, "ms": round((time.perf_counter() - t0) * 1000.0, 2), "result": res}
            except Exception as e:
                out["tiers"]["sklearn_ml_grader"] = {
                    "ok": False,
                    "ms": round((time.perf_counter() - t0) * 1000.0, 2),
                    "error": f"{type(e).__name__}: {str(e)[:140]}",
                }

        # Tier D: Live Socket + HTTP + SQLite app
        with monty.checkout() as s:
            t0 = time.perf_counter()
            try:
                res = s.feed_run(CODE_TIER_D_SOCKET_WEBAPP, skip_type_check=True)
                out["tiers"]["live_socket_webapp"] = {"ok": True, "ms": round((time.perf_counter() - t0) * 1000.0, 2), "result": res}
            except Exception as e:
                out["tiers"]["live_socket_webapp"] = {
                    "ok": False,
                    "ms": round((time.perf_counter() - t0) * 1000.0, 2),
                    "error": f"{type(e).__name__}: {str(e)[:140]}",
                }
    return out


def test_pyodide(csv_path: pathlib.Path) -> dict:
    cp = subprocess.run(
        ["node", str(BASE / "pyodide_helper.cjs"), "cliff", str(csv_path)],
        capture_output=True, text=True, check=True, timeout=60
    )
    d = json.loads(cp.stdout.strip().splitlines()[-1])
    d["runner"] = "Server Pyodide (Node.js Wasm)"
    return d


def test_unsandboxed_native_python(csv_path: pathlib.Path) -> dict:
    """Runs the exact same 4 tasks in raw unsandboxed host Python 3.12 (0% security reference)."""
    import sys as _sys

    def _run_local(code: str) -> dict:
        t0 = time.perf_counter()
        cp = subprocess.run([_sys.executable, "-c", code], capture_output=True, text=True, timeout=30)
        ms = round((time.perf_counter() - t0) * 1000.0, 2)
        if cp.returncode == 0:
            res_line = [ln for ln in cp.stdout.splitlines() if "RESULT:" in ln]
            return {"ok": True, "ms": ms, "result": res_line[-1].split("RESULT:", 1)[1].strip() if res_line else cp.stdout.strip()}
        return {"ok": False, "ms": ms, "error": (cp.stderr or cp.stdout).strip()[:160]}

    return {
        "runner": "Unsandboxed Local Python 3.12 (Speed Reference — Unsafe for AI Code)",
        "tiers": {
            "pure_math": _run_local("s=0\nfor i in range(1,20000): s+=(i*i)%997\nprint('RESULT:', s)"),
            "csv_50mb_numpy_sqlite": _run_local(f"CSV_PATH={str(csv_path)!r}\n" + CODE_TIER_B_CSV_NUMPY_SQLITE),
            "sklearn_ml_grader": _run_local(CODE_TIER_C_SKLEARN),
            "live_socket_webapp": _run_local(CODE_TIER_D_SOCKET_WEBAPP),
        },
    }


def run_wasmer8_python(code: str, csv_dir: pathlib.Path, net: bool = False) -> dict:
    wrapped = (
        "import time as _t\n"
        "_t0 = _t.perf_counter()\n"
        + code
        + "\nprint('INNER_MS:', round((_t.perf_counter() - _t0) * 1000.0, 2))\n"
    )
    cmd = [
        str(WASMER8_BIN), "run", "--cranelift",
        "--env", "PYTHONPATH=/pkgs",
        "--volume", f"{WASIX_PKGS}:/pkgs",
        "--volume", f"{csv_dir}:/mnt",
    ]
    if net:
        cmd.append("--net")
    cmd += ["python/python", "--", "-c", wrapped]
    t0 = time.perf_counter()
    cp = subprocess.run(cmd, capture_output=True, text=True, timeout=60)
    total_ms = round((time.perf_counter() - t0) * 1000.0, 2)
    if cp.returncode == 0:
        res_line = [ln for ln in cp.stdout.splitlines() if "RESULT:" in ln]
        in_line = [ln for ln in cp.stdout.splitlines() if "INNER_MS:" in ln]
        inner_ms = float(in_line[-1].split("INNER_MS:", 1)[1].strip()) if in_line else total_ms
        return {
            "ok": True,
            "warm_exec_ms": inner_ms,
            "cold_total_ms": total_ms,
            "result": res_line[-1].split("RESULT:", 1)[1].strip() if res_line else cp.stdout.strip(),
        }
    return {"ok": False, "warm_exec_ms": total_ms, "cold_total_ms": total_ms, "error": (cp.stderr or cp.stdout).strip()[:160]}


def test_wasmer8_wasix(csv_path: pathlib.Path) -> dict:
    ver = subprocess.run([str(WASMER8_BIN), "--version"], capture_output=True, text=True, check=True).stdout.strip()
    return {
        "runner": "Wasmer 8 (wasmer-engine 8.0.0-alpha.4 + Cranelift) WASIX Python 3.13 + Native C-Ext Wheels",
        "wasmer_cli_version": f"{ver} (linked to wasmer-engine 8.0.0-alpha.4)",
        "tiers": {
            "pure_math": run_wasmer8_python(f"s=0\nfor i in range(1,20000): s+=(i*i)%997\nprint('RESULT:', s)", csv_path.parent),
            "csv_50mb_numpy_sqlite": run_wasmer8_python("CSV_PATH='/mnt/trades.csv'\n" + CODE_TIER_B_CSV_NUMPY_SQLITE, csv_path.parent),
            "sklearn_ml_grader": run_wasmer8_python(CODE_TIER_C_SKLEARN, csv_path.parent),
            "live_socket_webapp": run_wasmer8_python(CODE_TIER_D_SOCKET_WEBAPP, csv_path.parent, net=True),
        },
    }


def main():
    data_dir = SCRATCH / "bench-data"
    data_dir.mkdir(exist_ok=True)
    csv_path = data_dir / "trades.csv"
    sz = generate_50mb_financial_csv(csv_path)
    print(f"Generated financial CSV: {csv_path} ({sz / (1024*1024):.2f} MiB)")

    results = {
        "benchmark": "Test 2 (Wasmer 8) — Real Python Libraries, 50 MB CSV & Live Web+Database Apps",
        "csv_size_mib": round(sz / (1024 * 1024), 2),
        "csv_rows": 1_900_000,
        "runs": [
            test_wasmer8_wasix(csv_path),
            test_monty(csv_path),
            test_pyodide(csv_path),
            test_unsandboxed_native_python(csv_path),
        ],
    }
    out = BASE / "results" / "bench2_real_python_cliff.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(results, indent=2))
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
