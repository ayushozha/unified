"""Process a private work queue through the local ASGI app and record it in SQLite."""

import asyncio
import json
import runpy
import sqlite3
from contextlib import closing
from pathlib import Path


async def process(jobs):
    app = runpy.run_path("guest_web.py")
    if not isinstance(jobs, list):
        raise TypeError("expected a list of jobs")
    with closing(sqlite3.connect("totals.db", autocommit=False)) as db, db:
        db.execute("CREATE TABLE IF NOT EXISTS results(label TEXT NOT NULL, total INTEGER NOT NULL)")
        async with app["client"](app["fast"]) as session:
            for job in jobs:
                response = await session.post("/total", json=job)
                response.raise_for_status()
                result = response.json()
                db.execute("INSERT INTO results VALUES (:label, :total)", result)
        return db.execute("SELECT COUNT(*) FROM results").fetchone()[0]


if __name__ == "__main__":
    print(asyncio.run(process(json.loads(Path("jobs.json").read_bytes()))))
