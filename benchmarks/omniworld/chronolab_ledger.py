"""Transactional order book for the ChronoLab guest. All amounts are integer cents."""

import random
import sqlite3

# Each tuple names the physical quantity, price and invoice columns, respectively.
ORDER_LAYOUTS = {
    "store": ("units", "unit_cents", "total_cents"),
    "depot": ("pieces", "price_cents", "billed_cents"),
    "wholesale": ("quantity", "rate_cents", "invoice_cents"),
}
ACCOUNTS = ("cash", "stock", "capital", "debt", "revenue", "cost", "expenses")
LOT_COSTS = range(100, 500)
TABLES = ("accounts", "orders", "inventory_lots", "ledger", "incidents")


def schema(columns):
    qty, price, total = columns
    return f"""
    PRAGMA foreign_keys=ON;
    PRAGMA recursive_triggers=ON;
    CREATE TABLE accounts(
        name TEXT PRIMARY KEY, balance INTEGER NOT NULL DEFAULT 0,
        CHECK (name<>'stock' OR balance>=0), CHECK (name<>'debt' OR balance<=0)
    ) STRICT;
    CREATE TABLE ledger(
        ref TEXT PRIMARY KEY, turn INTEGER NOT NULL CHECK(turn>=0),
        debit TEXT NOT NULL REFERENCES accounts, credit TEXT NOT NULL REFERENCES accounts,
        cents INTEGER NOT NULL CHECK(cents>0), CHECK(debit<>credit)
    ) STRICT;
    CREATE TRIGGER post AFTER INSERT ON ledger BEGIN
        UPDATE accounts SET balance=balance+NEW.cents WHERE name=NEW.debit;
        UPDATE accounts SET balance=balance-NEW.cents WHERE name=NEW.credit;
    END;
    CREATE TRIGGER immutable BEFORE UPDATE ON ledger BEGIN
        SELECT RAISE(ABORT,'posted journal');
    END;
    CREATE TRIGGER keep_entry BEFORE DELETE ON ledger BEGIN
        SELECT RAISE(ABORT,'posted journal');
    END;
    CREATE TABLE inventory_lots(
        id INTEGER PRIMARY KEY, remaining INTEGER NOT NULL CHECK(remaining>=0),
        cost_cents INTEGER NOT NULL CHECK(cost_cents>0)
    ) STRICT;
    CREATE TABLE orders(
        id INTEGER PRIMARY KEY, lot INTEGER NOT NULL REFERENCES inventory_lots,
        {qty} INTEGER NOT NULL CHECK({qty}>0), {price} INTEGER NOT NULL CHECK({price}>0),
        {total} INTEGER NOT NULL CHECK({total}>=0), settled INTEGER CHECK(settled>=1)
    ) STRICT;
    CREATE TABLE incidents(
        ref TEXT PRIMARY KEY, order_id INTEGER REFERENCES orders, due INTEGER NOT NULL CHECK(due>=1),
        resolved INTEGER CHECK(resolved>=1)
    ) STRICT;
    CREATE TRIGGER issued BEFORE UPDATE ON orders
    WHEN OLD.settled IS NOT NULL OR OLD.id<>NEW.id OR OLD.lot<>NEW.lot
         OR OLD.{qty}<>NEW.{qty} OR OLD.{price}<>NEW.{price}
    BEGIN SELECT RAISE(ABORT,'fixed order terms'); END;
    CREATE TRIGGER settle AFTER UPDATE OF settled ON orders WHEN NEW.settled IS NOT NULL BEGIN
        SELECT RAISE(ABORT,'invoice mismatch') WHERE NEW.{total}<>NEW.{qty}*NEW.{price};
        UPDATE inventory_lots SET remaining=remaining-NEW.{qty} WHERE id=NEW.lot;
        INSERT INTO ledger VALUES('sale/'||NEW.id,NEW.settled,'cash','revenue',NEW.{total});
        INSERT INTO ledger SELECT 'cost/'||NEW.id,NEW.settled,'cost','stock',NEW.{qty}*cost_cents
            FROM inventory_lots WHERE id=NEW.lot;
        UPDATE incidents SET resolved=NEW.settled WHERE order_id=NEW.id;
    END;
    """


class SettlementBook:
    def __init__(self, seed, layout="store", damaged=True):
        self.columns = ORDER_LAYOUTS[layout]
        self.db = sqlite3.connect(":memory:", isolation_level=None)
        self.db.executescript(schema(self.columns))
        self.db.executemany("INSERT INTO accounts(name) VALUES(?)", [(name,) for name in ACCOUNTS])
        rng = random.Random(seed)
        self.post("opening", 0, "cash", "capital", rng.randrange(90_000, 120_000))
        self.post("loan", 0, "cash", "debt", 20_000)
        for lot in (1, 2):
            cost = rng.choice(LOT_COSTS)
            units = rng.randrange(24, 40)
            self.db.execute("INSERT INTO inventory_lots VALUES(?,?,?)", (lot, units, cost))
            self.post(f"purchase/{lot}", 0, "stock", "cash", units * cost)
        wrong = rng.randint(1, 4) if damaged else None
        for number in range(1, 5):
            qty = rng.randrange(2, 8)
            price = rng.randrange(650, 2000)
            total = price * qty - (rng.randrange(1, 50) if number == wrong else 0)
            self.db.execute(
                "INSERT INTO orders VALUES(?,?,?,?,?,NULL)", (number, 1 + number % 2, qty, price, total)
            )
            self.db.execute("INSERT INTO incidents VALUES(?,?,?,NULL)", (f"ship/{number}", number, 3))

    def post(self, ref, turn, debit, credit, cents):
        self.db.execute("INSERT INTO ledger VALUES(?,?,?,?,?)", (ref, turn, debit, credit, cents))

    def reconcile(self):
        qty, price, total = self.columns
        return self.db.execute(
            f"UPDATE orders SET {total}={qty}*{price} WHERE settled IS NULL AND {total}<>{qty}*{price}"
        ).rowcount

    def settle(self, turn):
        return self.db.execute("UPDATE orders SET settled=? WHERE settled IS NULL", (turn,)).rowcount

    def balances(self):
        return dict(self.db.execute("SELECT name,balance FROM accounts"))

    def snapshot(self):
        return {table: self.db.execute(f"SELECT * FROM {table} ORDER BY 1").fetchall() for table in TABLES}
