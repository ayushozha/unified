# DET-08 · Virtual TCP and UDP capture and playback

Assign an ID to each open endpoint for the lifetime of the recording. A new socket using the same descriptor needs a new ID. Record the actual send time, caller capacity, destination and controls. Match these exactly on playback. A failed match leaves the next event available. Cloned cursors share the tape and advance independently.

TCP `MSG_TRUNC` can count bytes without touching the caller's buffer. Store the returned length and no caller bytes in that case. UDP can return a short payload with a larger full length. Preserve the copied prefix, both lengths, sender and flags. Include IPv6 flow information and scope explicitly because the stock codec omits them.

[Five runs](../../records/DET-08/02-experiment-and-benchmark.json) replayed 163,860 operations with no live sockets and the expected payload digest. The adapter uses a separate socket cursor and stores plaintext. Its scope begins after connection setup.
