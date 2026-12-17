"""AGT-21 workload shared by the WASIX world and the native CPython baselines."""
import sqlite3, hashlib, json, random
def _build(seed, root):
    global heap, db, log, rng
    rng = random.Random(seed)
    heap = {f"k{i}": [i, f"value-{seed}-{i}" * 2, {"n": i * seed}] for i in range(30000)}
    db = sqlite3.connect(root + "/agent.db", isolation_level=None)
    db.execute("create table if not exists notes(id integer primary key, k text, v real)")
    db.execute("delete from notes")
    db.executemany("insert into notes(k, v) values (?, ?)", [(f"n{i}", rng.random()) for i in range(2000)])
    db.execute("begin")
    db.execute("insert into notes(k, v) values ('pending', ?)", (seed,))
    log = open(root + "/agent.log", "a+")
    log.write(f"world {seed} ready\n")
    log.flush()
def _fp():
    h = hashlib.sha256()
    h.update(json.dumps(heap, sort_keys=True).encode())
    for row in db.execute("select id, k, v from notes order by id"):
        h.update(repr(row).encode())
    h.update(str(db.in_transaction).encode())
    pos = log.tell(); log.seek(0); h.update(log.read().encode()); log.seek(pos)
    h.update(str(pos).encode())
    h.update(repr(rng.getstate()).encode())
    return h.hexdigest()
def _request(k):
    v = heap[f"k{k % 30000}"]
    s = db.execute("select count(*), sum(v) from notes where id <= ?", (k % 2000 + 1,)).fetchone()
    log.write(f"req {k}\n")
    return f"R|{v[0]}|{s[0]}|{rng.random():.12f}"
