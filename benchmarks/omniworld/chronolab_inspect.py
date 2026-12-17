"""Read a frozen incident through a disposable private copy."""

import json


def inspect_episode(episode):
    episode.runtime.check()
    app = episode.app
    if not app.done or not app.book.db.in_transaction:
        raise RuntimeError("expected a completed transactional episode")
    db = app.book.db
    db.execute("PRAGMA query_only=ON")
    if db.execute("PRAGMA query_only").fetchone() != (1,):
        raise RuntimeError("inspection requires read-only SQLite")
    stream = app.stream
    ledger = app.book.snapshot()
    # The ordinary equality snapshot sorts by reference. Reposting needs the
    # original order so stock is purchased before it can be consumed.
    ledger["ledger"] = db.execute("SELECT * FROM ledger ORDER BY rowid").fetchall()
    return {
        "attempts": episode.attempts,
        "errors": episode.errors,
        "integrity": sorted(episode.integrity),
        "submitted": episode.submitted,
        "turn": app.ticks,
        "ledger": ledger,
        "registry": db.execute("select * from model_registry order by turn").fetchall(),
        "pending": list(app.pending),
        "files": app.files(),
        "mean": stream.scaler.mean_.tolist(),
        "scale": stream.scaler.scale_.tolist(),
        "coef": stream.classifier.coef_[0].tolist(),
        "intercept": float(stream.classifier.intercept_[0]),
    }


def collect_report(episode):
    return json.dumps(inspect_episode(episode), allow_nan=False, separators=(",", ":")).encode()
