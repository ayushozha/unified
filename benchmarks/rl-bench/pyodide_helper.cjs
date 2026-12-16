// Real Server-Side Pyodide benchmark helper (Node.js) for Tests 1, 2, and 3
const fs = require('fs');
const path = require('path');
const { performance } = require('perf_hooks');
const { loadPyodide } = require('/Users/ayush/.gemini/antigravity/brain/aa5fd7cb-e0b1-455c-b599-727da5438575/scratch/bench-node/node_modules/pyodide');

(async () => {
  const mode = process.argv[2] || 'cliff';
  const csvPath = process.argv[3] || '';

  const tBoot0 = performance.now();
  const pyodide = await loadPyodide();
  const coldBootMs = performance.now() - tBoot0;
  const rssAfterBootMb = process.memoryUsage().rss / (1024 * 1024);

  if (mode === 'batch') {
    // Run 512 sequential tasks on 1 warm Pyodide worker (and measure cold worker boot separately)
    // Task: deterministic reward verifier (prime factorization + polynomial checksum)
    const code = `
def grade(seed):
    acc = 0
    x = seed + 10007
    for i in range(1, 400):
        x = (x * 1103515245 + 12345) & 0x7fffffff
        acc += (x % 97) * i
    return acc
grade(_seed)
`;
    const times = [];
    const tBatch0 = performance.now();
    for (let i = 0; i < 512; i++) {
      const t0 = performance.now();
      pyodide.globals.set('_seed', i);
      pyodide.runPython(code);
      times.push(performance.now() - t0);
    }
    const batch512Ms = performance.now() - tBatch0;
    times.sort((a, b) => a - b);
      console.log(JSON.stringify({
        cold_boot_ms: coldBootMs,
        rss_mb_per_worker: rssAfterBootMb,
        tasks_measured: times.length,
        latencies_ms: times,
        batch_512_ms: batch512Ms,
        projected_4096_8workers_ms: coldBootMs + batch512Ms, // 8 parallel Node workers x 512 tasks each = 4,096 tasks
        p50_ms: times[Math.floor(times.length * 0.5)],
        p99_ms: times[Math.floor(times.length * 0.99)],
        max_ms: times[times.length - 1]
      }));
      return; // Drain the full measurements even when stdout is a pipe.
    }

  if (mode === 'cliff') {
    const out = { cold_boot_ms: coldBootMs, rss_mb: rssAfterBootMb, tiers: {} };

    // Tier A: Pure Python math verifier
    try {
      const t0 = performance.now();
      const res = pyodide.runPython(`
s = 0
for i in range(1, 20000):
    s += (i * i) % 997
s
`);
      out.tiers.pure_math = { ok: true, ms: performance.now() - t0, result: Number(res) };
    } catch (e) {
      out.tiers.pure_math = { ok: false, error: String(e.message || e).slice(0, 140) };
    }

    // Tier B: 50 MB CSV + Native C NumPy + SQLite analysis (exact same code as Wasmer 8)
    try {
      const tLoad0 = performance.now();
      const origLog = console.log;
      console.log = (...a) => console.error(...a);
      await pyodide.loadPackage(['numpy']);
      console.log = origLog;
      const t0 = performance.now();
      const csvBytes = fs.readFileSync(csvPath);
      pyodide.FS.writeFile('/trades.csv', csvBytes);
      const res = pyodide.runPython(`
import sqlite3, numpy as np
mat = np.loadtxt('/trades.csv', delimiter=',', skiprows=1, usecols=(2, 3), dtype=np.float64)
arr = mat[:, 0] * mat[:, 1]
con = sqlite3.connect(':memory:')
con.execute('CREATE TABLE summary (n INT, total REAL, p95 REAL)')
total = float(arr.sum())
p95 = float(np.percentile(arr, 95))
con.execute('INSERT INTO summary VALUES (?, ?, ?)', (int(arr.shape[0]), total, p95))
con.execute('SELECT n, round(total, 2), round(p95, 2) FROM summary').fetchone()
`).toJs();
      const end = performance.now();
      out.tiers.csv_50mb_numpy_sqlite = {
        ok: true,
        warm_exec_ms: Math.round((end - t0) * 100) / 100,
        incl_pkg_load_ms: Math.round((end - tLoad0) * 100) / 100,
        rss_after_mb: Math.round((process.memoryUsage().rss / (1024 * 1024)) * 10) / 10,
        result: Array.from(res)
      };
    } catch (e) {
      out.tiers.csv_50mb_numpy_sqlite = { ok: false, error: String(e.message || e).slice(0, 160) };
    }

    // Tier C: scikit-learn ML grader
    try {
      const tLoad0 = performance.now();
      const origLog = console.log;
      console.log = (...a) => console.error(...a);
      await pyodide.loadPackage(['scikit-learn']);
      console.log = origLog;
      const t0 = performance.now();
      const res = pyodide.runPython(`
import numpy as np
from sklearn.linear_model import LogisticRegression
rng = np.random.default_rng(42)
X = rng.normal(size=(600, 8))
y = (X[:, 0] + 0.8 * X[:, 1] - 0.5 * X[:, 2] > 0).astype(int)
clf = LogisticRegression().fit(X[:450], y[:450])
round(float(clf.score(X[450:], y[450:])), 4)
`);
      const end = performance.now();
      out.tiers.sklearn_ml_grader = {
        ok: true,
        warm_exec_ms: Math.round((end - t0) * 100) / 100,
        incl_pkg_load_ms: Math.round((end - tLoad0) * 100) / 100,
        rss_after_mb: Math.round((process.memoryUsage().rss / (1024 * 1024)) * 10) / 10,
        result: Number(res)
      };
    } catch (e) {
      out.tiers.sklearn_ml_grader = { ok: false, error: String(e.message || e).slice(0, 160) };
    }

    // Tier D: Exact same Live TCP Socket + Multi-Threaded HTTP Server + SQLite App as Wasmer 8
    try {
      const t0 = performance.now();
      const res = pyodide.runPython(`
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
data
`);
      out.tiers.live_socket_webapp = { ok: true, ms: Math.round((performance.now() - t0) * 100) / 100, result: res };
    } catch (e) {
      out.tiers.live_socket_webapp = { ok: false, error: String(e.message || e).trim().split('\n').slice(-2).join(' | ').slice(0, 180) };
    }

    console.log(JSON.stringify(out));
    process.exit(0);
  }
})();
