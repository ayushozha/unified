# CI-03 · Return unused guest quota after failed shared writes

Data::reserve retains the ordered short write behavior and returns how many missing blocks it charged. Publish the range only after the host accepts the write. Refund that count on failure. A failed resize must preserve earlier charges, including a partial existing block.

The [guest experiment](../../records/CI-03/02-experiment-and-benchmark.json) issued 5,125 deliberately oversized requests interleaved with sparse writes. Check size and block count through statx. Byte checks alone miss a leaked reservation.
