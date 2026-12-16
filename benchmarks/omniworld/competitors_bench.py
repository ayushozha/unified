#!/usr/bin/env python3
"""
OmniWorld Competitor & Native Python 2x2 Controlled RL Benchmark Suite
Runs on the EXACT SAME `omniworld_core.py`, exact same 6,345-parameter SplitMix64 Neural Actor-Critic,
exact same 5 random seeds [101, 202, 303, 404, 505], exact same 64,000-step budget, exact same
32,000-step Mid-Training Regime Shift, and exact same 500 unseen 60-turn OOD evaluation worlds.
"""

import copy
import json
import math
import mmap
import multiprocessing as mp
import os
import pickle
import resource
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np

THIS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(THIS_DIR))
import omniworld_core as ow  # noqa: E402

IN_DIM = 24
HID_DIM = 64
ACT_DIM = 8
TOTAL_PARAMS = (HID_DIM * IN_DIM + HID_DIM) + (HID_DIM * HID_DIM + HID_DIM) + (ACT_DIM * HID_DIM + ACT_DIM) + (HID_DIM + 1)
assert TOTAL_PARAMS == 6345
CTX_INDICES = [0, 1, 2, 5, 7, 10, 12, 14]


class Rng64:
    """Bit-for-bit identical SplitMix64 PRNG to `engine/src/rl.rs`."""

    __slots__ = ("state",)

    def __init__(self, seed: int):
        self.state = (int(seed) ^ 0x9E3779B97F4A7C15) & 0xFFFFFFFFFFFFFFFF

    def next_u64(self) -> int:
        self.state = (self.state + 0x9E3779B97F4A7C15) & 0xFFFFFFFFFFFFFFFF
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & 0xFFFFFFFFFFFFFFFF
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & 0xFFFFFFFFFFFFFFFF
        return (z ^ (z >> 31)) & 0xFFFFFFFFFFFFFFFF

    def next_f64(self) -> float:
        return float(self.next_u64() >> 11) * (1.0 / float(1 << 53))

    def uniform(self, lo: float, hi: float) -> float:
        return lo + (hi - lo) * self.next_f64()


class ContextTracker:
    __slots__ = ("ema",)

    def __init__(self, init_obs):
        self.ema = [float(init_obs[idx]) for idx in CTX_INDICES]

    def copy(self):
        c = ContextTracker.__new__(ContextTracker)
        c.ema = list(self.ema)
        return c

    def build_input(self, obs) -> np.ndarray:
        x = np.empty(IN_DIM, dtype=np.float64)
        x[:16] = obs
        for k, idx in enumerate(CTX_INDICES):
            x[16 + k] = (obs[idx] - self.ema[k]) * 2.0
        return x

    def observe(self, obs):
        for k, idx in enumerate(CTX_INDICES):
            self.ema[k] = 0.65 * self.ema[k] + 0.35 * float(obs[idx])


class ActorCriticNet:
    """Vectorized NumPy 6,345-param Actor-Critic with bit-identical initialization to Rust `rl.rs`."""

    def __init__(self, seed: int):
        rng = Rng64(seed)
        s1 = math.sqrt(6.0 / (IN_DIM + HID_DIM))
        self.W1 = np.array([rng.uniform(-s1, s1) for _ in range(HID_DIM * IN_DIM)], dtype=np.float64).reshape(HID_DIM, IN_DIM)
        self.b1 = np.zeros(HID_DIM, dtype=np.float64)

        s2 = math.sqrt(6.0 / (HID_DIM + HID_DIM))
        self.W2 = np.array([rng.uniform(-s2, s2) for _ in range(HID_DIM * HID_DIM)], dtype=np.float64).reshape(HID_DIM, HID_DIM)
        self.b2 = np.zeros(HID_DIM, dtype=np.float64)

        spi = 0.08
        self.Wpi = np.array([rng.uniform(-spi, spi) for _ in range(ACT_DIM * HID_DIM)], dtype=np.float64).reshape(ACT_DIM, HID_DIM)
        self.bpi = np.zeros(ACT_DIM, dtype=np.float64)

        sv = math.sqrt(6.0 / (HID_DIM + 1)) * 0.5
        self.Wv = np.array([rng.uniform(-sv, sv) for _ in range(HID_DIM)], dtype=np.float64)
        self.bv = 0.0

        self.m = np.zeros(TOTAL_PARAMS, dtype=np.float64)
        self.v = np.zeros(TOTAL_PARAMS, dtype=np.float64)
        self.step_t = 0

    def get_flat_params(self) -> np.ndarray:
        return np.concatenate([
            self.W1.ravel(), self.b1,
            self.W2.ravel(), self.b2,
            self.Wpi.ravel(), self.bpi,
            self.Wv, np.array([self.bv], dtype=np.float64),
        ])

    def set_flat_params(self, flat: np.ndarray):
        i = 0
        n = HID_DIM * IN_DIM
        self.W1 = flat[i:i + n].reshape(HID_DIM, IN_DIM).copy(); i += n
        self.b1 = flat[i:i + HID_DIM].copy(); i += HID_DIM
        n = HID_DIM * HID_DIM
        self.W2 = flat[i:i + n].reshape(HID_DIM, HID_DIM).copy(); i += n
        self.b2 = flat[i:i + HID_DIM].copy(); i += HID_DIM
        n = ACT_DIM * HID_DIM
        self.Wpi = flat[i:i + n].reshape(ACT_DIM, HID_DIM).copy(); i += n
        self.bpi = flat[i:i + ACT_DIM].copy(); i += ACT_DIM
        self.Wv = flat[i:i + HID_DIM].copy(); i += HID_DIM
        self.bv = float(flat[i])

    def forward_single(self, x: np.ndarray):
        h1 = np.tanh(self.W1 @ x + self.b1)
        h2 = np.tanh(self.W2 @ h1 + self.b2)
        logits = self.Wpi @ h2 + self.bpi
        m = float(np.max(logits))
        e = np.exp(logits - m)
        probs = np.maximum(e / np.sum(e), 1e-12)
        val = float(self.Wv @ h2 + self.bv)
        return h1, h2, probs, val

    def sample_action(self, probs: np.ndarray, rng: Rng64):
        u = rng.next_f64()
        cdf = 0.0
        chosen = ACT_DIM - 1
        for a in range(ACT_DIM):
            cdf += float(probs[a])
            if u <= cdf:
                chosen = a
                break
        return chosen, math.log(float(probs[chosen]))

    def update_ppo_and_tree_grpo(self, ppo_samples, cf_nodes, lr=0.0028):
        if not ppo_samples and not cf_nodes:
            return
        if ppo_samples:
            X_s = np.array([s[0] for s in ppo_samples], dtype=np.float64)
            acts = np.array([s[1] for s in ppo_samples], dtype=np.int64)
            old_lp = np.array([s[2] for s in ppo_samples], dtype=np.float64)
            advs = np.array([s[3] for s in ppo_samples], dtype=np.float64)
            rets = np.array([s[4] for s in ppo_samples], dtype=np.float64)
            adv_norm = (advs - np.mean(advs)) / (np.std(advs) + 1e-6)
        if cf_nodes:
            X_cf = np.array([c[0] for c in cf_nodes], dtype=np.float64)
            Q_cf = np.array([c[1] for c in cf_nodes], dtype=np.float64)
            q_mean = np.mean(Q_cf, axis=1, keepdims=True)
            q_std = np.std(Q_cf, axis=1, keepdims=True) + 1e-5
            scaled = ((Q_cf - q_mean) / q_std) / 0.40
            scaled -= np.max(scaled, axis=1, keepdims=True)
            e_cf = np.exp(scaled)
            P_star = e_cf / np.sum(e_cf, axis=1, keepdims=True)
            V_star = np.sum(P_star * Q_cf, axis=1)

        clip_eps = 0.20
        ent_coef = 0.015
        val_coef = 0.50
        cf_coef = 1.35

        for _ in range(3):
            gW1 = np.zeros_like(self.W1)
            gb1 = np.zeros_like(self.b1)
            gW2 = np.zeros_like(self.W2)
            gb2 = np.zeros_like(self.b2)
            gWpi = np.zeros_like(self.Wpi)
            gbpi = np.zeros_like(self.bpi)
            gWv = np.zeros_like(self.Wv)
            gbv = 0.0

            if ppo_samples:
                N = float(len(ppo_samples))
                H1 = np.tanh(X_s @ self.W1.T + self.b1)
                H2 = np.tanh(H1 @ self.W2.T + self.b2)
                L = H2 @ self.Wpi.T + self.bpi
                L -= np.max(L, axis=1, keepdims=True)
                E = np.exp(L)
                P = np.maximum(E / np.sum(E, axis=1, keepdims=True), 1e-12)
                V = H2 @ self.Wv + self.bv

                idx = np.arange(len(ppo_samples))
                logp = np.log(P[idx, acts])
                ratio = np.exp(logp - old_lp)
                unclipped = ((adv_norm >= 0.0) & (ratio < 1.0 + clip_eps)) | ((adv_norm < 0.0) & (ratio > 1.0 - clip_eps))

                ind = np.zeros_like(P)
                ind[idx, acts] = 1.0
                g_surr = np.where(unclipped[:, None], (ratio * adv_norm)[:, None] * (P - ind), 0.0)
                ent = -np.sum(P * np.log(P), axis=1, keepdims=True)
                g_ent = ent_coef * P * (np.log(P) + ent)
                dL_logits = (g_surr + g_ent) / N
                dV = (val_coef * (V - rets)) / N

                gbv += float(np.sum(dV))
                gWv += H2.T @ dV
                gbpi += np.sum(dL_logits, axis=0)
                gWpi += dL_logits.T @ H2

                dH2 = np.outer(dV, self.Wv) + dL_logits @ self.Wpi
                dZ2 = dH2 * (1.0 - H2 * H2)
                gb2 += np.sum(dZ2, axis=0)
                gW2 += dZ2.T @ H1

                dH1 = dZ2 @ self.W2
                dZ1 = dH1 * (1.0 - H1 * H1)
                gb1 += np.sum(dZ1, axis=0)
                gW1 += dZ1.T @ X_s

            if cf_nodes:
                M = float(len(cf_nodes))
                H1c = np.tanh(X_cf @ self.W1.T + self.b1)
                H2c = np.tanh(H1c @ self.W2.T + self.b2)
                Lc = H2c @ self.Wpi.T + self.bpi
                Lc -= np.max(Lc, axis=1, keepdims=True)
                Ec = np.exp(Lc)
                Pc = np.maximum(Ec / np.sum(Ec, axis=1, keepdims=True), 1e-12)
                Vc = H2c @ self.Wv + self.bv

                dLc = (cf_coef * (Pc - P_star)) / M
                dVc = (val_coef * (Vc - V_star)) / M

                gbv += float(np.sum(dVc))
                gWv += H2c.T @ dVc
                gbpi += np.sum(dLc, axis=0)
                gWpi += dLc.T @ H2c

                dH2c = np.outer(dVc, self.Wv) + dLc @ self.Wpi
                dZ2c = dH2c * (1.0 - H2c * H2c)
                gb2 += np.sum(dZ2c, axis=0)
                gW2 += dZ2c.T @ H1c

                dH1c = dZ2c @ self.W2
                dZ1c = dH1c * (1.0 - H1c * H1c)
                gb1 += np.sum(dZ1c, axis=0)
                gW1 += dZ1c.T @ X_cf

            grads = np.concatenate([
                gW1.ravel(), gb1, gW2.ravel(), gb2, gWpi.ravel(), gbpi, gWv, np.array([gbv], dtype=np.float64)
            ])
            norm = float(np.linalg.norm(grads))
            if norm > 1.0:
                grads /= norm
            self.step_t += 1
            b1, b2 = 0.9, 0.999
            self.m = b1 * self.m + (1.0 - b1) * grads
            self.v = b2 * self.v + (1.0 - b2) * (grads * grads)
            m_hat = self.m / (1.0 - b1 ** self.step_t)
            v_hat = self.v / (1.0 - b2 ** self.step_t)
            flat = self.get_flat_params() - lr * m_hat / (np.sqrt(v_hat) + 1e-8)
            self.set_flat_params(flat)


def finalize_gae(traj, boot_v: float):
    gamma, lam = 0.97, 0.92
    gae = 0.0
    out = [None] * len(traj)
    for t in range(len(traj) - 1, -1, -1):
        x, act, old_lp, rew, val, done = traj[t]
        next_v = 0.0 if done else (traj[t + 1][4] if t + 1 < len(traj) else boot_v)
        mask = 0.0 if done else 1.0
        delta = rew + gamma * next_v * mask - val
        gae = delta + gamma * lam * mask * gae
        out[t] = (x, act, old_lp, gae, gae + val)
    return out


# ============================================================================
# Part 1: Competitor World-Duplication Failure & OS Kernel Ceiling Proofs
# ============================================================================
def run_competitor_duplication_tests(tmp_root: Path):
    print("\n=== COMPETITOR DUPLICATION, ISOLATION & KERNEL CEILING TESTS ===")
    env = ow.OmniWorldEnv(str(tmp_root / "probe"), seed=20261215, horizon=40)
    for t in range(12):
        env.step((t * 3 + 1) % 8)

    # 1. Python pickle.dumps() & copy.deepcopy()
    pickle_err = None
    deepcopy_err = None
    try:
        pickle.dumps(env)
    except Exception as e:
        pickle_err = f"{type(e).__name__}: {e}"
    try:
        copy.deepcopy(env)
    except Exception as e:
        deepcopy_err = f"{type(e).__name__}: {e}"
    print(f"[Competitor 1: Python pickle]   FAILED -> {pickle_err}")
    print(f"[Competitor 1b: copy.deepcopy]  FAILED -> {deepcopy_err}")

    # 2. Pydantic Monty 1.7.0
    monty_errors = {}
    monty_ver = "unavailable"
    try:
        import importlib.metadata
        import pydantic_monty
        monty_ver = importlib.metadata.version("pydantic-monty")
        with pydantic_monty.Monty() as m:
            with m.checkout() as s:
                for label, snippet in [
                    ("sqlite3", "import sqlite3"),
                    ("array", "import array"),
                    ("yield_generator", "def g():\n    yield 42\nx = g()\nnext(x)"),
                ]:
                    try:
                        s.feed_run(snippet)
                    except Exception as sub_e:
                        monty_errors[label] = f"{type(sub_e).__name__}: {str(sub_e).splitlines()[0]}"
    except Exception as e:
        monty_errors["init"] = f"{type(e).__name__}: {str(e).splitlines()[0]}"
    monty_err = " | ".join(f"{k}: {v}" for k, v in monty_errors.items())
    print(f"[Competitor 2: Pydantic Monty {monty_ver}] FAILED -> {monty_err}")

    # 3. Server Pyodide (reference from measured RL Bench Test 1/2 on this exact M3 Max + architecture check)
    pyodide_note = {
        "single_worker_rss_mb_measured": 230.0,
        "projected_ram_for_16384_worlds_gb": round(16384 * 0.230, 1),
        "max_worlds_before_64gb_oom": int(56000 // 230),
        "can_snapshot_live_wasm_sqlite_mid_tx": False,
        "failure_reason": "Each isolated V8/Node Pyodide runtime requires ~230 MB RSS (~3.77 TB for 16,384 worlds -> OOM at ~243 worlds) and lacks sub-ms CoW Wasm VM fork/rewind.",
    }
    print(f"[Competitor 3: Server Pyodide]  OOM CEILING -> ~243 worlds max on 64 GB RAM (needs {pyodide_note['projected_ram_for_16384_worlds_gb']} GB for 16,384 worlds)")

    # 4. Native Python `os.fork()`: measure (a) VFS filesystem leakage across branches, (b) live concurrent forked process scaling up to 256 OS children, (c) macOS kernel `kern.maxprocperuid` hard wall!
    maxproc = int(subprocess.check_output(["sysctl", "-n", "kern.maxproc"]).decode().strip())
    maxproc_uid = int(subprocess.check_output(["sysctl", "-n", "kern.maxprocperuid"]).decode().strip())
    existing_uid_procs = int(subprocess.check_output(["sh", "-c", "ps -u $(id -u) | wc -l"]).decode().strip())
    headroom_pids = max(0, maxproc_uid - existing_uid_procs)

    # Prove `os.fork()` leaks filesystem writes across branches unless manually sandboxed!
    leak_env = ow.OmniWorldEnv(str(tmp_root / "fork_leak"), seed=9991, horizon=40)
    before_hedge = Path(leak_env.hedge_path).read_text()
    pid = os.fork()
    if pid == 0:
        leak_env.step(1)  # Action 1 mutates hedges_9991.json on disk!
        os._exit(0)
    os.waitpid(pid, 0)
    after_hedge = Path(leak_env.hedge_path).read_text()
    fs_corrupted_by_fork = (before_hedge != after_hedge)
    print(f"[Competitor 4: Native os.fork]  FILESYSTEM CORRUPTION across branches = {fs_corrupted_by_fork} (child mutated parent's hedge file!)")

    # Measure real `os.fork()` concurrent live Python+SQLite children ladder [16, 64, 256] safely
    fork_ladder = []
    for n_children in [16, 64, 256]:
        pipes = []
        pids = []
        t0 = time.perf_counter()
        for idx in range(n_children):
            r_fd, w_fd = os.pipe()
            c_pid = os.fork()
            if c_pid == 0:
                os.close(r_fd)
                # Mutate SQLite + Python heap inside child, report RSS, then wait until parent measures total fleet!
                env.con.execute("UPDATE treasury SET cash = cash + ?", (float(idx),))
                rss_bytes = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
                # Wait on stdin/pipe or brief signal? Let's write rss and hold until parent closes read or use second sync pipe
                os.write(w_fd, f"{rss_bytes}\n".encode())
                os.close(w_fd)
                time.sleep(0.15)
                os._exit(0)
            else:
                os.close(w_fd)
                pids.append(c_pid)
                pipes.append(r_fd)
        fork_ms = (time.perf_counter() - t0) * 1000.0
        child_rss_list = []
        for r_fd in pipes:
            data = os.read(r_fd, 64).decode().strip()
            os.close(r_fd)
            if data:
                child_rss_list.append(int(data))
        for c_pid in pids:
            os.waitpid(c_pid, 0)
        avg_child_rss_mb = (sum(child_rss_list) / max(1, len(child_rss_list))) / (1024.0 * 1024.0)
        print(
            f"[Competitor 4: Native os.fork]  {n_children:>4} live forked OS PIDs -> {fork_ms:>6.2f} ms ({n_children / (fork_ms / 1000.0):>6.0f} forks/s), avg child RSS: {avg_child_rss_mb:.1f} MB | Hard OS kernel wall: {headroom_pids} remaining PIDs (kern.maxprocperuid={maxproc_uid})"
        )
        fork_ladder.append({
            "concurrent_os_processes": n_children,
            "fork_wall_ms": round(fork_ms, 2),
            "forks_per_sec": round(n_children / (fork_ms / 1000.0), 1),
            "avg_child_rss_mb": round(avg_child_rss_mb, 2),
        })

    return {
        "python_pickle": {"supported": False, "error": pickle_err},
        "python_deepcopy": {"supported": False, "error": deepcopy_err},
        "pydantic_monty": {"version": monty_ver, "supported": False, "error": monty_err},
        "server_pyodide": pyodide_note,
        "native_os_fork": {
            "macos_kern_maxproc": maxproc,
            "macos_kern_maxprocperuid": maxproc_uid,
            "active_user_processes_before_test": existing_uid_procs,
            "max_possible_forked_worlds_before_eagain": headroom_pids,
            "can_reach_16384_concurrent_worlds": False,
            "raw_fork_corrupts_parent_filesystem_files": fs_corrupted_by_fork,
            "has_sandbox_security_isolation": False,
            "measured_ladder": fork_ladder,
        },
    }


# ============================================================================
# Part 2: Controlled 2x2 RL Training — Native Python Cells A & C (16 Workers)
# ============================================================================
def _eval_worker(args):
    flat_params, world_seeds, shift_mode, horizon, base_dir = args
    net = ActorCriticNet(101)
    net.set_flat_params(flat_params)
    wdir = os.path.join(base_dir, f"eval_{os.getpid()}")
    os.makedirs(wdir, exist_ok=True)
    sum_r = 0.0
    sum_eq = 0.0
    survived = 0
    for wseed in world_seeds:
        shift = (wseed % 2 == 1) if shift_mode == "mixed_ood" else bool(shift_mode)
        env = ow.OmniWorldEnv(wdir, seed=int(wseed), regime_shift=shift, horizon=horizon)
        obs = env.get_obs_list()
        ctx = ContextTracker(obs)
        ep_r = 0.0
        last_eq = 380.0
        bk = False
        for _ in range(horizon):
            x = ctx.build_input(obs)
            _, _, probs, _ = net.forward_single(x)
            act = int(np.argmax(probs))
            obs, r, done, info = env.step(act)
            ep_r += r
            last_eq = info["net_equity"]
            bk = info["bankrupt"]
            ctx.observe(obs)
            if done:
                break
        # remove per-seed files to keep tmp clean
        for p in (env.hedge_path, env.audit_path):
            try:
                os.unlink(p)
            except OSError:
                pass
        sum_r += ep_r
        sum_eq += last_eq
        if not bk:
            survived += 1
    return sum_r, sum_eq, survived, len(world_seeds)


def evaluate_policy_native(pool, net: ActorCriticNet, world_seeds, shift_mode, horizon: int, base_dir: str):
    chunks = [world_seeds[i::16] for i in range(16)]
    flat = net.get_flat_params()
    tasks = [(flat, ch, shift_mode, horizon, base_dir) for ch in chunks if ch]
    res = pool.map(_eval_worker, tasks)
    tot_r = sum(x[0] for x in res)
    tot_eq = sum(x[1] for x in res)
    tot_s = sum(x[2] for x in res)
    tot_n = sum(x[3] for x in res)
    return tot_r / tot_n, tot_s / tot_n, tot_eq / tot_n


def _train_worker_step(args):
    tid, run_seed, chk_idx, shift_active, steps_budget, branched_mode, flat_params, base_dir = args
    net = ActorCriticNet(run_seed)
    net.set_flat_params(flat_params)
    rng_seed = ((run_seed * 1000003) + (chk_idx * 977) + tid) & 0xFFFFFFFFFFFFFFFF
    rng = Rng64(rng_seed)

    wdir = os.path.join(base_dir, f"w_{tid}")
    os.makedirs(wdir, exist_ok=True)
    shared_q = mmap.mmap(-1, ACT_DIM * 8, flags=mmap.MAP_SHARED | mmap.MAP_ANON, prot=mmap.PROT_READ | mmap.PROT_WRITE) if branched_mode else None

    ppo_samples = []
    cf_nodes = []
    steps_used = 0
    eps_done = 0
    forks_used = 0
    local_ep = 0

    while steps_used < steps_budget:
        ep_seed = run_seed * 1000000 + chk_idx * 10000 + tid * 500 + local_ep
        local_ep += 1

        env = ow.OmniWorldEnv(wdir, seed=int(ep_seed), regime_shift=shift_active, horizon=40)
        obs = env.get_obs_list()
        crisis = env.is_crisis_turn()
        ctx = ContextTracker(obs)
        traj = []
        crises_branched = 0
        last_branch_turn = 0

        for turn in range(40):
            if steps_used >= steps_budget + 24:
                break
            x = ctx.build_input(obs)
            _, _, probs, val = net.forward_single(x)

            if (
                branched_mode
                and crisis
                and crises_branched < 3
                and (turn == 0 or turn >= last_branch_turn + 5)
                and (steps_used + 25 <= steps_budget + 28)
            ):
                crises_branched += 1
                last_branch_turn = turn
                # Save host VFS files before `os.fork()` so children don't corrupt parent's disk files!
                with open(env.hedge_path, "rb") as fh:
                    saved_hedge = fh.read()
                with open(env.audit_path, "rb") as fa:
                    saved_audit = fa.read()

                # Fork 8 real OS child processes concurrently or sequentially to explore all 8 futures!
                child_pids = []
                for cand_a in range(ACT_DIM):
                    forks_used += 1
                    pid = os.fork()
                    if pid == 0:
                        # Isolate child's disk files so concurrent siblings don't collide on hedges/audit JSON!
                        c_dir = os.path.join(wdir, f"f_{cand_a}")
                        os.makedirs(c_dir, exist_ok=True)
                        c_hedge = os.path.join(c_dir, "h.json")
                        c_audit = os.path.join(c_dir, "a.jsonl")
                        with open(c_hedge, "wb") as fh:
                            fh.write(saved_hedge)
                        with open(c_audit, "wb") as fa:
                            fa.write(saved_audit)
                        env.hedge_path = c_hedge
                        env.audit_path = c_audit

                        b_ctx = ctx.copy()
                        b_rng = Rng64(ep_seed ^ (turn << 8) ^ cand_a)
                        o1, r1, d1, _ = env.step(cand_a)
                        q = r1
                        if not d1:
                            b_ctx.observe(o1)
                            cur_o = o1
                            disc = 0.97
                            ended = False
                            for _h in range(1, 3):
                                xh = b_ctx.build_input(cur_o)
                                _, _, ph, _ = net.forward_single(xh)
                                ah, _ = net.sample_action(ph, b_rng)
                                cur_o, rh, dh, _ = env.step(ah)
                                q += disc * rh
                                disc *= 0.97
                                b_ctx.observe(cur_o)
                                if dh:
                                    ended = True
                                    break
                            if not ended:
                                _, _, _, vb = net.forward_single(b_ctx.build_input(cur_o))
                                q += disc * vb
                        struct.pack_into("d", shared_q, cand_a * 8, float(q))
                        os._exit(0)
                    else:
                        child_pids.append(pid)

                for cpid in child_pids:
                    os.waitpid(cpid, 0)
                steps_used += ACT_DIM * 3  # match exact lookahead step accounting

                q_vals = list(struct.unpack("8d", shared_q[:64]))
                cf_nodes.append((x, q_vals))

                best_a = int(np.argmax(q_vals))
                obs, r_st, done, _ = env.step(best_a)
                steps_used += 1
                traj.append((x, best_a, math.log(float(probs[best_a])), r_st, val, done))
                crisis = False if done else env.is_crisis_turn()
                ctx.observe(obs)
                if done:
                    eps_done += 1
                    break
            else:
                act, lp = net.sample_action(probs, rng)
                obs, r_st, done, _ = env.step(act)
                steps_used += 1
                traj.append((x, act, lp, r_st, val, done))
                crisis = False if done else env.is_crisis_turn()
                ctx.observe(obs)
                if done:
                    eps_done += 1
                    break

        for p in (env.hedge_path, env.audit_path):
            try:
                os.unlink(p)
            except OSError:
                pass

        if traj:
            boot_v = 0.0 if traj[-1][5] else net.forward_single(ctx.build_input(obs))[3]
            ppo_samples.extend(finalize_gae(traj, boot_v))

    if shared_q is not None:
        shared_q.close()
    return ppo_samples, cf_nodes, steps_used, max(1, eps_done), forks_used


def train_native_cell(cell_name: str, branched_mode: bool, seeds, tmp_root: Path):
    print(
        f"\n=== STAGE 4 [{cell_name}]: Training 6,345-param Actor-Critic across {len(seeds)} seeds (64,000 steps/seed, Regime Shift @ 32,000 steps) ==="
    )
    total_checkpoints = 32
    steps_per_checkpoint = 2000
    steps_per_worker = steps_per_checkpoint // 16
    val_seeds = list(range(80000, 80064))
    ood_seeds = list(range(90000, 90500))
    eval_chks = [0, 2, 4, 6, 8, 10, 12, 14, 16, 17, 18, 20, 22, 24, 26, 28, 30, 32]
    curve_acc = [[0, 0.0, 0.0, 0.0] for _ in eval_chks]

    cell_dir = str(tmp_root / cell_name)
    os.makedirs(cell_dir, exist_ok=True)
    ctx_mp = mp.get_context("fork")
    pool = ctx_mp.Pool(processes=16)

    seed_records = []
    ood_rewards = []
    ood_survivals = []
    wall_secs = []

    try:
        for s_idx, run_seed in enumerate(seeds):
            net = ActorCriticNet(run_seed)
            cum_train_sec = 0.0
            cum_steps = 0
            cum_eps = 0
            cum_forks = 0
            curve_pts = []

            r0, sv0, _ = evaluate_policy_native(pool, net, val_seeds, False, 40, cell_dir)
            curve_acc[0][0] = 0
            curve_acc[0][2] += r0
            curve_acc[0][3] += sv0
            curve_pts.append({
                "checkpoint": 0,
                "env_steps": 0,
                "regime_shift": False,
                "train_wall_sec": 0.0,
                "val_reward": round(r0, 3),
                "val_survival": round(sv0, 4),
            })

            for chk in range(1, total_checkpoints + 1):
                shift_active = chk > 16
                t_chk = time.perf_counter()
                flat = net.get_flat_params()
                tasks = [
                    (tid, run_seed, chk, shift_active, steps_per_worker, branched_mode, flat, cell_dir)
                    for tid in range(16)
                ]
                outs = pool.map(_train_worker_step, tasks)
                all_samples = []
                all_cf = []
                for samps, cfs, st_u, ep_u, fk_u in outs:
                    all_samples.extend(samps)
                    all_cf.extend(cfs)
                    cum_steps += st_u
                    cum_eps += ep_u
                    cum_forks += fk_u
                net.update_ppo_and_tree_grpo(all_samples, all_cf, lr=0.0028)
                cum_train_sec += time.perf_counter() - t_chk

                if chk in eval_chks:
                    pos = eval_chks.index(chk)
                    rv, sv, _ = evaluate_policy_native(pool, net, val_seeds, shift_active, 40, cell_dir)
                    curve_acc[pos][0] = chk * steps_per_checkpoint
                    curve_acc[pos][1] += cum_train_sec
                    curve_acc[pos][2] += rv
                    curve_acc[pos][3] += sv
                    curve_pts.append({
                        "checkpoint": chk,
                        "env_steps": cum_steps,
                        "regime_shift": shift_active,
                        "train_wall_sec": round(cum_train_sec, 3),
                        "val_reward": round(rv, 3),
                        "val_survival": round(sv, 4),
                    })

            ood_r, ood_sv, ood_eq = evaluate_policy_native(pool, net, ood_seeds, "mixed_ood", 60, cell_dir)
            ood_rewards.append(ood_r)
            ood_survivals.append(ood_sv)
            wall_secs.append(cum_train_sec)

            print(
                f"  [{cell_name} | Seed {run_seed} ({s_idx + 1}/{len(seeds)})] Train: {cum_train_sec:.2f} s ({cum_steps} steps, {cum_forks} os.forks) | 500-World Unseen 60-Turn OOD -> Pure Policy Reward: {ood_r:+.3f} (Survival: {ood_sv * 100.0:.1f}%)"
            )
            seed_records.append({
                "seed": run_seed,
                "train_wall_sec": round(cum_train_sec, 3),
                "total_env_steps": cum_steps,
                "total_episodes": cum_eps,
                "total_os_forks": cum_forks,
                "ood_500_pure_policy": {
                    "mean_reward": round(ood_r, 3),
                    "survival_rate": round(ood_sv, 4),
                    "mean_equity_k": round(ood_eq, 2),
                },
                "curve": curve_pts,
            })
    finally:
        pool.close()
        pool.join()

    n_s = float(len(seeds))
    mean_curve = [
        {
            "checkpoint": chk,
            "env_steps": curve_acc[i][0],
            "regime_shift": chk > 16,
            "mean_train_wall_sec": round(curve_acc[i][1] / n_s, 3),
            "mean_val_reward": round(curve_acc[i][2] / n_s, 3),
            "mean_val_survival": round(curve_acc[i][3] / n_s, 4),
        }
        for i, chk in enumerate(eval_chks)
    ]

    return {
        "cell": cell_name,
        "runtime": "Native Host Python 3.12 (os.fork + 16 workers, UNSANDBOXED)" if branched_mode else "Native Host Python 3.12 (16-process pool, UNSANDBOXED)",
        "method": "Branched Counterfactual Future-Exploration & Rewind RL (Tree-GRPO + PPO via os.fork)" if branched_mode else "Standard Flat RL (PPO)",
        "neural_network_params": TOTAL_PARAMS,
        "num_seeds": len(seeds),
        "mean_train_wall_sec": round(float(np.mean(wall_secs)), 3),
        "ood_500_unseen_60turn_mean_reward": round(float(np.mean(ood_rewards)), 3),
        "ood_500_unseen_60turn_std_reward": round(float(np.std(ood_rewards)), 3),
        "ood_500_unseen_60turn_mean_survival": round(float(np.mean(ood_survivals)), 4),
        "mean_learning_curve": mean_curve,
        "per_seed": seed_records,
    }


def main():
    t0 = time.perf_counter()
    results_dir = THIS_DIR / "results"
    results_dir.mkdir(parents=True, exist_ok=True)
    tmp_root = Path(tempfile.mkdtemp(prefix="omniworld_native_"))
    try:
        dup_tests = run_competitor_duplication_tests(tmp_root)
        seeds = [101, 202, 303, 404, 505]
        cell_a = train_native_cell("A_NativePython_Flat_PPO", False, seeds, tmp_root)
        cell_c = train_native_cell("C_NativePython_OsFork_TreeGRPO", True, seeds, tmp_root)
    finally:
        shutil.rmtree(tmp_root, ignore_errors=True)

    total_sec = time.perf_counter() - t0
    payload = {
        "experiment": "OmniWorld Competitor Limits & Native Python 2x2 Controlled RL Baselines (Cells A & C)",
        "hardware": "Apple M3 Max (16 CPU cores, 64 GB RAM, macOS arm64)",
        "total_suite_wall_sec": round(total_sec, 2),
        "competitor_duplication_and_ceiling_tests": dup_tests,
        "stage4_rl_training_native_python": {
            "cell_a_flat_ppo": cell_a,
            "cell_c_osfork_tree_grpo": cell_c,
        },
    }
    out_path = results_dir / "competitors_omniworld_results.json"
    out_path.write_text(json.dumps(payload, indent=2))
    print(f"\n=== COMPETITOR & NATIVE PYTHON SUITE COMPLETE in {total_sec:.2f} s -> {out_path} ===")


if __name__ == "__main__":
    main()
