# RT-01o · Checked memory copies

Moving warning formatting into cold functions reduced a 24-byte read from 1.878 to 1.595 ns on main (15.08%) and from 1.934 to 1.597 ns on the combined build (17.45%).
Across the 12 Wasmer memory tests, 8 wins, 0 losses, 4 unclear against main and 9 wins, 0 losses, 3 unclear for the combined build against its parent.

In the optimized arm64 drivers the 24-byte read inside MemoryBuffer::read executed 25 instructions instead of 34. The local read frame fell from 224 bytes to 16 and the write frame fell from 224 bytes to 64 in both pairs. All 139 instructions in read_large matched after normalizing branch addresses.

Each paired trial was faster for 30 of 32 groups and inconclusive for two. Both improved 24-byte and 256-byte reads at all 192 matched offsets. The median 256-byte reduction was 9.53% in isolation and 13.60% in the combined build. Against alpha 5, the combined trial was faster in 26 groups and inconclusive in six. At 256 bytes, it read faster at 186 of 192 offsets with a 5.24% median reduction. This follow-up does not change the official result.
The combined build beat alpha 5 on eight of twelve official memory cases with four inconclusive and no clear loss. The 256-byte read was 6.116 ns against 6.047 ns on alpha 5. Its difference was inconclusive, as were both frame copies and the 4,096-byte write. The 4,096-byte write point estimate rose 5.66% against the combined parent, also inconclusive.

In the separate boundary check, all six valid operations got faster and all six failed operations got slower in every pass. On main, exact-end copies saved 0.18–0.61 ns and one-byte overruns cost an additional 0.70–0.88 ns. In the combined pair, valid copies saved 0.17–0.61 ns and overruns cost an extra 0.70–0.86 ns. These times exclude a tracing subscriber.

Singlepass failed host_functions_fail_with_their_own_error at emitter_arm64.rs:3042 on main, the combined parent and the combined trial. Both new memory tests passed even on Singlepass.

[Evidence](../../records/RT-01o/03-blast-radius.md) · [Experiment](../../records/RT-01o/02-experiment-and-benchmark.json)
