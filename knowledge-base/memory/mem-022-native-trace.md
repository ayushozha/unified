# CI-01 · Keep descriptor operation names in native traces

Linux handles some descriptors before WLK reaches the typed syscall dispatcher. Keep the raw call and signed return when adding operation labels. Both pipe variants create the same host object. Quiet mode must continue to skip formatting.

The [Linux release check](../../records/CI-01/02-experiment-and-benchmark.json) compared traced programs with direct execution. The tail latency of launches in emulation increased even though the median stayed similar. Avoid treating a virtual machine's resident set as the guest process's own memory.
