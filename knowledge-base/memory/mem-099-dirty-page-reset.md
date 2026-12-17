# CHK-11 · Selectively discard changed pages in a private Linux branch

An opt-in Linux rewind discards only private and swapped pages and returns the page count. Only active on a private view of the same intact sealed image.

[Measured results](../../records/CHK-11/02-experiment-and-benchmark.json). The ARM Linux measurement required exactly three dirty pages at each selective reset and matching parent and sibling digests across all four guests. Boundary, branching, coalescing and fallback tests ran independently.
