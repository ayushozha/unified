# RT-05 · Bound the wait between priority and batch requests

Only trusted request state selects the priority lane. Under continuous mixed arrivals, waiting batch requests take a slot after at most three priority grants. Urgent p99 fell from 2.91 to 1.92 ms and batch p99 rose from 1.51 to 3.07 ms. A preliminary real burst returned 503 once under load. Both reruns passed.

[Measured results](../../records/RT-05/02-experiment-and-benchmark.json). The script checked all 40,000 queued responses and their exact grant order, including 10,000 jobs per class in each policy. Five real WASIX jobs then returned their correct individual results.
