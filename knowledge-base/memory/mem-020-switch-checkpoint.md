# CHK-17 · Switch-wide network checkpoints

Use `Switch::checkpoint` for the complete paused switch. Machine peers use the ordered socket tables. Direct TCP goes through `MemoryStream` and direct UDP has independent queues for incoming datagrams and error quotes. The shared budget must cover all of them. The image contains weak references and cannot keep endpoints alive.

Only restore into the original switch with unchanged topology and socket options. Reject an unfinished handshake or a changed attachment. A new attachment invalidates the image even if the address and wait queue look the same. Check every identity before editing any socket. Notify waiters after all writes, including the direct backend.

[Five benchmark runs](../../records/CHK-17/02-experiment-and-benchmark.json) restored 163,860 payloads and matched the digest from sending again. The image does not track elapsed timers or machine memory.
