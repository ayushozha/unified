"""Verify one switch image with both namespace and direct backend queues."""
import hashlib

from measure import save
from namespace_queues import REQUEST, STEPS, measure


if __name__ == "__main__":
    before = measure(False, whole=True)
    after = measure(True, whole=True)
    expected = hashlib.sha256((REQUEST + b"backendnext") * (STEPS + 1)).hexdigest()
    save("CHK-17", __file__, before, after, [
        {"name": "Two routes and four payloads",
         "passed": before["sha256_per_run"] == after["sha256_per_run"] == [expected],
         "detail": f"Expected per-process digest of both independent TCP and UDP conversations is {expected}."},
        {"name": "Aggregate queue charge",
         "passed": after["queued_charge_bytes"] == len(REQUEST + b"backendnext") + 2 * 768,
         "detail": "Each stream was charged once. Both datagrams included socket overhead."},
    ], "Five fresh processes per mode, sequential. Two kernels and a direct backend client send two "
       "TCP payloads and two datagrams to one guest. After a priming transfer each step includes "
       "sending again or restoring all four queued messages, guest reads and source verification. "
       "Setup and one-time snapshot timing are separate. Throughput includes output hashing. "
       "Memory is sampled before setup and after warm transfers. Compression is not tracked.")
