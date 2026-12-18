"""Exercise the original Monty row loop and the full payload from pool.rs."""

from callback_streams import compare, workload

ROWS_SHA = "22aa792594e1cf647047eed6fa38e72526ea44f1172ce3f3066793233c061451"

if __name__ == "__main__":
    rows = [
        {
            "order_id": i,
            "customer": f"customer-{i}@example.com",
            "region": "north",
            "amount": (i * 37) % 500 + 1,
            "quantity": i % 7 + 1,
        }
        for i in range(100)
    ]
    expected = 20 * sum(r["amount"] * r["quantity"] for r in rows)
    compare("INT-02c", __file__, workload("ext_rows_loop.py", ROWS_SHA), "fetch_rows", 20, rows, expected)
