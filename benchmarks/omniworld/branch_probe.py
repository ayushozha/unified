"""In-guest state checks shared by the recursive and wide ChronoLab measurements."""

import hashlib
import json
from pathlib import Path

JOURNAL = Path("/world/turns.log")
JOURNAL.write_bytes(b"root\n")


def expand(book, stream, level):
    db = book.db
    db.execute(f"SAVEPOINT turn_{level}")
    assert stream.advance(clean=level % 2 == 0) > 0
    book.post(f"storage/{level}", stream.turn, "expenses", "cash", level)
    with JOURNAL.open("ab") as log:
        log.write(f"{stream.turn} {level}\n".encode("ascii"))


def branch_state(book, stream):
    state = stream.fingerprint()
    frame = stream.events.gi_frame
    state.update(
        book=book.snapshot(),
        generator=(frame.f_lasti, frame.f_locals["turn"]),
        log=hashlib.sha256(JOURNAL.read_bytes()).hexdigest(),
    )
    assert state["sql"][0] and frame.f_locals["turn"] == stream.turn
    assert state["sql"][1][-1][0] == stream.turn
    assert sum(book.balances().values()) == 0
    data = json.dumps(state, sort_keys=True, allow_nan=False).encode("utf-8")
    print(hashlib.sha256(data).hexdigest(), flush=True)
