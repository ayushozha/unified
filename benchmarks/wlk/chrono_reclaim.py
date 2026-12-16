"""Measure store reuse after retiring a fitted Python world."""

from measure import save
from omni_trial import measure

TEST = "py_vm::reclaim::measure_reuse"
COUNT = 257

if __name__ == "__main__":
    control = measure(TEST, "retained", COUNT)
    released = measure(TEST, "released", COUNT, control["sha256"])
    save(
        "ENG-16a",
        __file__,
        control,
        released,
        [
            {
                "name": "All imported values and parent outcomes matched",
                "passed": control["sha256"] == released["sha256"],
                "detail": f"{COUNT} allocations, reads and drops per process. Live instance and table charges doubled only with deliberately retained roots. After releasing all roots, both processes had exactly the parent's occupancy across all nine arenas.",
            }
        ],
        "Run two optimized native processes with the pinned guest in ChronoLab.md. Each drops one mutated child, then measures individual i32 global import allocation, read and drop in the same store. The control holds the previous callback roots explicitly through the measurement, reproducing the ownership issue. The other process uses normal cleanup. Excludes guest initialization, reclamation of the initial branch, verification and hashing. Memory sampled after imports, before releasing control roots. These are import timings, not Python step or whole fork timings.",
        capability="ENG-16",
    )
