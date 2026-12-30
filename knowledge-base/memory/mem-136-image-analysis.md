# INT-02j · One scan per immutable image

A compiled-module hit still led `run_next` to read every instruction for indirect table writes. The native SDK now holds one raw scan result per compilation owner. The loader must validate the module before consulting this slot. Match the identical live byte owner, address range, engine and module. Reapply each launch's hooks even on a hit. Copied images and unknown loaders keep the original scan.

The [paired source comparison](../../records/INT-02j/02-experiment-and-benchmark.json) kept the same warm Python pool on both sides. Across 30 fresh sessions per build, median opening time fell from 172.57 to 146.03 ms. Sampling found main analysis in 898 of 5,538 guest startup observations before and zero of 4,746 afterward. The side libraries still needed preparation. Cold launches remained around 1.2 seconds and later feeds were similar.

Use the recorded overlay and wrapper commits for reproduction. The experimental dynamic library and forwarder caches are separate. Losing the current slot by alternating images costs another scan but leaves each running session's result intact.
