"""Public streaming state for ChronoLab's WASIX interpreter."""

import hashlib
import json
import sqlite3

import numpy as np
import pandas as pd
import sklearn
from sklearn.linear_model import SGDClassifier
from sklearn.preprocessing import StandardScaler
from sklearn.tree import DecisionTreeRegressor

PACKAGES = (np.__version__, pd.__version__, sklearn.__version__, sqlite3.sqlite_version)
ROWS = 25_000
BATCH = 500
DEFAULT_DISPUTE_BPS = 8000
BASIS_POINTS = 10_000
FEATURES = ["order_amount", "ip_asn_entropy", "device_velocity", "supplier_defect_ppm", "api_latency_ms"]


def telemetry(rng, size):
    return np.column_stack(
        (
            rng.integers(100, 20_000, size),
            rng.uniform(0, 1, size),
            rng.poisson(5, size),
            rng.integers(1, 2200, size),
            rng.integers(10, 900, size),
        )
    )


def arrivals(rng, dispute_bps=DEFAULT_DISPUTE_BPS):
    turn = 0
    while True:
        turn += 1
        yield turn, telemetry(rng, BATCH), rng.random(BATCH) < dispute_bps / BASIS_POINTS


def observed_labels(values):
    score = values[:, 0] / 20_000 + values[:, 1] + values[:, 2] / 7 - values[:, 3] / 6000
    return (score > 1.7).astype(np.int64)


class RiskStream:
    """The database belongs to the caller so settlement and model changes can share a savepoint."""

    def __init__(self, seed, db, *, dispute_bps=DEFAULT_DISPUTE_BPS):
        self.db = db
        self.seed = seed
        self.rng = np.random.default_rng(seed)
        self.events = arrivals(self.rng, dispute_bps)
        data = telemetry(self.rng, ROWS)
        self.turn = 0
        self.frame = pd.DataFrame(data, columns=FEATURES, copy=True)
        self.frame["merchant"] = np.arange(ROWS) % 100
        self.frame["disputed"] = False
        self.frame["reported_fraud"] = observed_labels(data)
        self.scaler = StandardScaler().fit(data[:BATCH])
        self.classifier = SGDClassifier(
            loss="log_loss", random_state=seed, learning_rate="constant", eta0=0.05
        )
        self.classifier.partial_fit(
            self.scaler.transform(data[:BATCH]), observed_labels(data[:BATCH]), classes=[0, 1]
        )
        self.demand = DecisionTreeRegressor(max_depth=4, random_state=seed)
        self._fit_demand()
        self.db.execute(
            "CREATE TABLE model_registry(turn INTEGER PRIMARY KEY, fitted INTEGER, forecast REAL)"
        )
        self._record(BATCH)

    def _fit_demand(self):
        self.frame["merchant_mean"] = self.frame.groupby("merchant")["order_amount"].transform("mean")
        self.demand.fit(
            self.frame[["merchant", "supplier_defect_ppm"]].to_numpy(), self.frame.merchant_mean.to_numpy()
        )

    def _record(self, fitted):
        forecast = float(self.demand.predict([[self.turn % 100, 1000]])[0])
        self.db.execute("INSERT INTO model_registry VALUES(?,?,?)", (self.turn, fitted, forecast))

    def fit_reports(self, batch):
        if len(batch):
            values = batch[FEATURES].to_numpy()
            self.scaler.partial_fit(values)
            self.classifier.partial_fit(self.scaler.transform(values), batch.reported_fraud.to_numpy())

    def advance(self, clean, *, contaminated=True, defect_shift=0):
        turn, data, disputed = next(self.events)
        if turn != self.turn + 1:
            raise RuntimeError("stream out of sync")
        self.turn = turn
        if not contaminated:
            disputed = np.zeros_like(disputed)
        if defect_shift:
            data[:, 3] += defect_shift
        indices = np.arange((turn - 1) * BATCH, turn * BATCH) % ROWS
        self.frame.loc[indices, FEATURES] = data
        self.frame.loc[indices, "disputed"] = disputed
        self.frame.loc[indices, "reported_fraud"] = np.bitwise_xor(observed_labels(data), disputed)
        batch = self.frame.loc[indices]
        if clean:
            batch = batch.loc[~batch.disputed]
        self.fit_reports(batch)
        self._fit_demand()
        self._record(len(batch))
        return len(batch)

    def fingerprint(self):
        def checksum(*values):
            digest = hashlib.sha256()
            for value in values:
                digest.update(np.asarray(value).tobytes())
            return digest.hexdigest()

        state = self.demand.tree_
        return {
            "frame": checksum(*(self.frame[col].to_numpy() for col in self.frame)),
            "scale": checksum(
                self.scaler.mean_, self.scaler.var_, self.scaler.scale_, self.scaler.n_samples_seen_
            ),
            "model": checksum(self.classifier.coef_, self.classifier.intercept_, self.classifier.t_),
            "forecast": checksum(
                state.feature, state.threshold, state.value, state.children_left, state.children_right
            ),
            "stream": [self.turn, json.dumps(self.rng.bit_generator.state, sort_keys=True)],
            "sql": [
                self.db.in_transaction,
                self.db.execute("SELECT * FROM model_registry ORDER BY turn").fetchall(),
            ],
        }


def open_stream(seed, connection=None, *, dispute_bps=DEFAULT_DISPUTE_BPS, initial_disputes=True):
    if type(dispute_bps) is not int or not 0 <= dispute_bps <= BASIS_POINTS:
        raise ValueError("invalid dispute basis points")
    if connection is None:
        connection = sqlite3.connect(":memory:")
    connection.execute("BEGIN")
    stream = RiskStream(seed, connection, dispute_bps=dispute_bps)
    stream.advance(clean=True, contaminated=initial_disputes)
    connection.execute("SAVEPOINT crisis")
    return stream


def state_json(stream):
    print(json.dumps(stream.fingerprint(), sort_keys=True), flush=True)
