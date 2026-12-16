# SDK-06 · Transactional environment steps

Private main 81d8d915 has benchmarks/omniworld/engine/src/main.rs::env_step
parsing a benchmark-specific stdout record. benchmarks/omniworld/omniworld_core.py
returns a single done flag. The world SDK has numeric calls and opaque
checkpoints, but no public environment transition or reset protocol. Follow
[Gymnasium's environment API](https://gymnasium.farama.org/api/env/) with
separate termination and truncation flags, structured info and seeded reset.
Leave the historical benchmark format untouched.

Start with scalar i32 actions and observations. The guest exports reset(i64)
returning an observation and step(i32) returning observation, f64 reward and
two binary flags. Stage the call in a branch, validate every value and only
then publish guest state and episode position. Checkpoint the counter and
terminal state so rewind is complete. Preserve ordinary reset for programs
without an episode reset export. Validate invalid signatures, failed resets,
non-finite rewards, both flags, repeated terminal calls and deterministic
rewind in Rust and Python. Measure raw exports and the structured transition
using identical guest results. Gymnasium classes and vector batching have
their own integration gates.
