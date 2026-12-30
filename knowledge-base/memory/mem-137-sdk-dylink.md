# INT-02k · Share library preparation within a native SDK client

Compiling a library once still leaves the loader to read its metadata on each new machine. The native SDK now connects its existing `DylinkCache` to ordinary commands from one client. An extension that changes engine settings keeps a separate path. Every command gets fresh stores, imports, instances, memory, globals and function tables. There is no persistent cache change.

The Python main and three side libraries charged about 50.1 MiB together. A 32 MiB trace saw 20 misses, 17 evictions and zero hits in five sessions. A separate 64 MiB diagnostic retained these entries plus two optional forwarding modules. The INT-02k timed release excludes those forwarding modules. Budget counts resident charges per client. Live references can outlast eviction.

Changing the side library forced a miss. The same command returned 17 from two fresh counters and 31 after replacement. The [validation record](../../records/INT-02k/03-blast-radius.md) distinguishes the default tests from the optional engine tests that require a baseline fixture repair.

With the same Python pool and executable analysis, median warm opening time fell from 146.03 to 71.86 ms. Complete checkout time fell from 155.46 to 79.18 ms. The baseline ran about 85 minutes earlier. Later feeds showed no clear change and the first open remained around 1.2 seconds. See the [30 warm checkouts per build](../../records/INT-02k/02-experiment-and-benchmark.json).
