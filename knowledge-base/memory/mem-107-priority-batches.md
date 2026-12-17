# PAR-08 · Admit urgent batches with bounded overtaking

A bounded priority queue gives urgent batches earlier access to shared lanes without preempting in-flight work. Admission deadlines cover waiting and memory checks. Running guest code retains its own budget and deadline.

[Measured results](../../records/PAR-08/02-experiment-and-benchmark.json). Four processes verified every outcome and the full digest across 192,384 lane updates. Each of 2,004 rounds ended with an empty queue and no lane permits outstanding.
