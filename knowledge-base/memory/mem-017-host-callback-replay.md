# DET-11 · Host callback recording without repeat calls

Use one stable request encoding for live and replay paths. The ID from `CallbackReplay::start` identifies the exact start event, even when another request has identical bytes. Finish a callback in tape order and check `is_finished`. A mismatch keeps the cursor unchanged. Branches share immutable history only.

`BeforeCall` means that dispatch did not run. `AfterCall` carries the actual reply. An external action might have completed, so never repeat it just because recording ran out of space. The hash can reveal predictable requests and the reply itself is stored in full. Redact confidential data before recording.

Five [capture and replay pairs](../../records/DET-11/02-experiment-and-benchmark.json) reproduced 81,925 SHA-256 calls. The playback processes invoked zero providers. The adapter is independent of the Python SDK.
