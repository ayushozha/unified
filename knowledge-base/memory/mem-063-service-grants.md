# AGT-25a · Host tool grants in restricted environments

AGT-25a tested explicit host tool names before dispatch and before replay, including denial after a permission was revoked. Five Rust policy tests, ten guest tests and thirty existing checks passed.

[Measured results](../../records/AGT-25a/02-experiment-and-benchmark.json). Each policy path matched 320 live host calls and 320 replayed replies. The guest used the same request sequence and produced one byte-identical recording across both configurations.
