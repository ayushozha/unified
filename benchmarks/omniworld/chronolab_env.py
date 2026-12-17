"""Numerical actions for one ChronoLab episode. All operating amounts are cents."""

import sqlite3
from collections import deque
from struct import Struct

import numpy as np
from chronolab import BATCH, DEFAULT_DISPUTE_BPS, FEATURES, ROWS, observed_labels, open_stream
from chronolab_contract import MARGIN_CENTS, MAX_UNIT_DEMAND
from chronolab_ledger import SettlementBook

ACTIONS = (
    "observe",
    "reconcile",
    "settle",
    "filter",
    "accept_all",
    "retrain",
    "hedge",
    "borrow",
    "repay",
    "restock",
    "tighten",
    "relax",
)
HORIZON = 100
CHARGEBACK_DELAY = 4
CREDIT_LIMIT = 60_000
CREDIT_STEP = 10_000
LOT_SIZE = 12
HEDGE_TURNS = 5
SCALES = np.array([20_000, 1, 10, 3000, 1000])
FEATURE_COUNT = 32
STEP_FRAME = Struct(f"<BBqd{FEATURE_COUNT}f")


class ChronoLab:
    """Seeded rolling business state. Public operating profit excludes the private rubric."""

    def __init__(
        self,
        seed,
        *,
        horizon=HORIZON,
        layout="store",
        damaged=True,
        crisis=2,
        defect_shift=0,
        dispute_bps=DEFAULT_DISPUTE_BPS,
    ):
        if type(horizon) is not int or not 1 <= horizon <= HORIZON:
            raise ValueError("invalid episode horizon")
        if (
            type(crisis) is not int
            or crisis < 1
            or type(defect_shift) is not int
            or not 0 <= defect_shift <= 2000
        ):
            raise ValueError("invalid incident schedule")
        if type(seed) is not int or not 0 <= seed < 2**32:
            raise ValueError("invalid episode seed")
        self.book = SettlementBook(seed, layout, damaged)
        try:
            self.stream = open_stream(seed, self.book.db, dispute_bps=dispute_bps, initial_disputes=False)
        except Exception:
            self.book.db.close()
            raise
        self.horizon, self.crisis, self.defect_shift = horizon, crisis, defect_shift
        self.pending = deque([0] * CHARGEBACK_DELAY)
        self.ticks = 0
        self.hedge = 0
        self.threshold = 0.5
        self.clean = False
        self.accepted = 0
        self.done = False

    @property
    def equity(self):
        balances = self.book.balances()
        return balances["cash"] + balances["stock"] + balances["debt"] - sum(self.pending)

    def _post(self, name, debit, credit, amount):
        if amount:
            self.book.post(f"{name}/{self.ticks}", self.ticks, debit, credit, int(amount))

    def _apply(self, action):
        book = self.book
        if action == "reconcile":
            book.reconcile()
        elif action == "settle":
            try:
                book.settle(self.ticks)
            except sqlite3.IntegrityError:
                return False
        elif action in ("filter", "accept_all"):
            self.clean = action == "filter"
        elif action == "retrain":
            end = self.stream.turn * BATCH
            recent = self.stream.frame.iloc[np.arange(end - 5 * BATCH, end) % ROWS]
            self.stream.fit_reports(recent.loc[~recent.disputed])
        elif action == "hedge":
            self._post("premium", "expenses", "cash", 125)
            self.hedge = HEDGE_TURNS
        elif action == "borrow":
            amount = min(CREDIT_STEP, CREDIT_LIMIT + book.balances()["debt"])
            if amount <= 0:
                return False
            self._post("draw", "cash", "debt", amount)
        elif action == "repay":
            balance = book.balances()
            amount = min(CREDIT_STEP, -balance["debt"], max(0, balance["cash"]))
            if amount <= 0:
                return False
            self._post("repay", "debt", "cash", amount)
        elif action == "restock":
            lot, cost = book.db.execute(
                "SELECT id,cost_cents FROM inventory_lots ORDER BY remaining,id LIMIT 1"
            ).fetchone()
            if book.balances()["cash"] < cost * LOT_SIZE:
                return False
            book.db.execute("UPDATE inventory_lots SET remaining=remaining+? WHERE id=?", (LOT_SIZE, lot))
            self._post("restock", "stock", "cash", LOT_SIZE * cost)
        elif action in ("tighten", "relax"):
            self.threshold = 0.25 if action == "tighten" else 0.75
        return True

    def _accept(self, scores):
        return scores < self.threshold

    def _sale(self, cost, units):
        return (cost + MARGIN_CENTS) * units

    def _arrivals(self):
        stream = self.stream
        window = self.ticks * BATCH % ROWS
        batch = stream.frame.iloc[window : window + BATCH][FEATURES].to_numpy()
        risk = stream.classifier.predict_proba(stream.scaler.transform(batch))[:, 1]
        accepted = self._accept(risk)
        fraud = observed_labels(batch).astype(bool)
        self.accepted = int(accepted.sum())
        self._post("fees", "cash", "revenue", 2 * int((accepted & ~fraud).sum()))
        self._post("claims", "expenses", "cash", self.pending.popleft())
        self.pending.append(14 * int((accepted & fraud).sum()))
        loss = max(0, int(batch[:, 3].mean()) - 1000)
        self._post("defects", "expenses", "cash", loss // (10 if self.hedge else 1))
        self.hedge = max(0, self.hedge - 1)

    def _deliver(self):
        db = self.book.db
        forecast = db.execute("SELECT forecast FROM model_registry ORDER BY turn DESC LIMIT 1").fetchone()[0]
        requested = MAX_UNIT_DEMAND if forecast >= 10_000 else 1
        lot, remaining, cost = db.execute(
            "SELECT * FROM inventory_lots ORDER BY remaining DESC,id LIMIT 1"
        ).fetchone()
        units = min(remaining, requested)
        if units:
            db.execute("UPDATE inventory_lots SET remaining=remaining-? WHERE id=?", (units, lot))
            self._post("dispatch", "cost", "stock", cost * units)
            self._post("wholesale", "cash", "revenue", self._sale(cost, units))
        self._post("lost", "expenses", "cash", 150 * (requested - units))

    def observe(self):
        stream = self.stream
        db = self.book.db
        qty, price, total = self.book.columns
        orders, incorrect = db.execute(
            f"SELECT COUNT(*),COUNT(*) FILTER(WHERE {total}<>{qty}*{price}) FROM orders WHERE settled IS NULL"
        ).fetchone()
        pending, late = db.execute(
            "SELECT COUNT(*),COUNT(*) FILTER(WHERE due<?) FROM incidents WHERE resolved IS NULL",
            (self.ticks,),
        ).fetchone()
        stock = db.execute("SELECT SUM(remaining) FROM inventory_lots").fetchone()[0]
        fitted, forecast = db.execute(
            "SELECT fitted,forecast FROM model_registry ORDER BY turn DESC LIMIT 1"
        ).fetchone()
        b = self.book.balances()
        values = stream.frame[FEATURES].to_numpy()
        quantiles = np.quantile(values, [0.5, 0.9], axis=0) / SCALES
        raw = [
            b["cash"] / 100_000,
            -b["debt"] / CREDIT_LIMIT,
            b["stock"] / 50_000,
            self.equity / 100_000,
            -b["revenue"] / 100_000,
            b["expenses"] / 100_000,
            stock / 100,
            orders / 4,
            incorrect / 4,
            pending / 4,
            late / 4,
            sum(self.pending) / 10_000,
            self.hedge / HEDGE_TURNS,
            self.threshold,
            float(self.clean),
            1 - self.ticks / self.horizon,
            *quantiles.ravel(),
            stream.frame.reported_fraud.mean(),
            np.linalg.norm(stream.classifier.coef_) / 10,
            stream.frame.disputed.mean(),
            self.accepted / BATCH,
            forecast / 20_000,
            fitted / BATCH,
        ]
        if len(raw) != FEATURE_COUNT or not np.isfinite(raw).all():
            raise ValueError("invalid observation")
        return np.clip(raw, -10, 10).astype(np.float32).tolist()

    def step(self, action):
        if self.done:
            raise RuntimeError("episode already ended")
        if (
            isinstance(action, bool)
            or not isinstance(action, (int, np.integer))
            or not 0 <= action < len(ACTIONS)
        ):
            raise ValueError("invalid action")
        before = self.equity
        self.ticks += 1
        applied = self._apply(ACTIONS[action])
        shifted = self.ticks >= self.crisis
        self.stream.advance(
            self.clean, contaminated=shifted, defect_shift=self.defect_shift if shifted else 0
        )
        self._arrivals()
        self._deliver()
        debt = -self.book.balances()["debt"]
        self._post("interest", "expenses", "cash", (debt + 999) // 1000)
        equity = self.equity
        terminated = equity <= 0
        truncated = self.ticks >= self.horizon and not terminated
        self.done = terminated or truncated
        return (
            self.observe(),
            (equity - before) / 100,
            terminated,
            truncated,
            {"turn": self.ticks, "equity_cents": equity, "applied": applied},
        )

    def step_bytes(self, data):
        """One action byte in. Return flags, turn, equity cents, reward and observations."""
        if len(data) != 1:
            raise ValueError("expected one action byte")
        obs, reward, terminated, truncated, info = self.step(data[0])
        flags = int(terminated) | (int(truncated) << 1) | (int(info["applied"]) << 2)
        return STEP_FRAME.pack(flags, self.ticks, info["equity_cents"], reward, *obs)

    def close(self):
        self.book.db.close()
