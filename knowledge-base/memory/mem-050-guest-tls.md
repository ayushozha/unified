# LNG-20a · Private HTTPS and secure WebSockets on WASIX

Pass loopback=True only when a guest needs private sockets. Use a disposable server identity for TLS checks. Warm median time fell from 42.94 ms to 5.52 ms on reuse. The first request took 400 ms and 717 ms respectively. Memory pressure affected the host during testing. This is one development-build run and does not isolate server timing.

[Measured results](../../records/LNG-20a/02-experiment-and-benchmark.json). Both modes returned all 33 distinct bodies. Holding the TLS objects verified 33 connections versus one.
