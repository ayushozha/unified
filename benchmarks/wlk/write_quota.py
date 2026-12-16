"""Exercise failed shared writes interleaved with valid, sparse writes through WLK."""

import hashlib

from measure import save, step_summary, trial

N = 1025


def measure(reject):
    runs = [trial("wlk-kernel", "tests::mapped::measure_write_quota",
                  WLK_REJECT=1 if reject else None) for _ in range(5)]
    if any(len(r["warm"]) != N - 1 or min(*r["start"], *r["live"], r["elapsed_ns"]) <= 0
           for r in runs):
        raise ValueError("incomplete measurements")
    return dict(step_summary(runs), sha256=sorted({bytes(r["sha256"]).hex() for r in runs}),
                sizes=sorted({r["length"] for r in runs}), blocks=sorted({r["blocks"] for r in runs}),
                rejections=[r["rejected"] for r in runs])


if __name__ == "__main__":
    before, after = measure(False), measure(True)
    expected = hashlib.sha256(b"".join(i.to_bytes(8, "little") for i in range(N))).hexdigest()
    save("CI-03", __file__, before, after, [
        {"name": "File bytes", "passed": before["sha256"] == after["sha256"] == [expected],
         "detail": f"All valid reads must match the independent SHA-256 {expected}."},
        {"name": "No phantom charge", "passed": before["blocks"] == after["blocks"] == [N * 8]
         and before["sizes"] == after["sizes"] == [(N - 1) * 8192 + 8],
         "detail": "Guest statx must report eight 512-byte sectors per written 4 KiB block."},
        {"name": "Every oversized operation failed", "passed": before["rejections"] == [0] * 5
         and after["rejections"] == [N] * 5, "detail": "The driver requires EFBIG before each retry."},
    ], "Compare valid sparse kernel writes and reads against the same work preceded by an "
       "oversized write on each step. Both modes use the patched kernel. Five fresh macOS "
       "processes per mode. Block accounting and length are measured through statx. "
       "Process counters include the kernel and guest, but can exclude unmapped shared pages. "
       "Compression is not tracked.", capability="ENG-13")
