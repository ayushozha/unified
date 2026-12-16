# Run FastAPI and Flask in a native OmniWorld Python world

Follow [omni_bytes.md](omni_bytes.md) to prepare the private interpreter
fixture directory. Keep the same `UNIFIED_OMNI_FIXTURES` and the Python SDK
[wheel cache](../../vendor/wasmer-next/lib/sdk/rl-python/images/README.md).
Run at the repository root. The first command may fetch missing packages.

```sh
images=vendor/wasmer-next/lib/sdk/rl-python/images
python3 "$images/wheels.py" bridge "$WASMER_RL_WHEELS"
python3 "$images/prepare_bridge.py"
cargo +nightly test --locked --release \
  --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --ignored --exact http::round_trip --nocapture
python3 benchmarks/wlk/omni_http.py
```

Preparation writes a new `bridge-wheels` directory within the fixture root.
Reuse that directory for later measurements. Prepare a new private fixture
directory to change packages. The host loads the wheel tree at `/wheels`
only in the HTTP tests. Keep it and any compiled code under your control.

Use the [guest adapters](../../vendor/wasmer-next/lib/sdk/rl-python/images/bridge.md)
to bind a fixed route in the interpreter. The host calls the bound function
by name with `ThreadWorldPool::call_bytes`. Pass only the body, without an
HTTP envelope, and read two status bytes followed by the reply. Discard
the world after a Wasm trap. A rejected reply may still have side effects.

The benchmark sends each 24-byte payload through the real router four
times, once per framework and transport. The text reference uses source
evaluation, hex and stdout. The candidate uses checked guest memory in
both directions. FastAPI results appear at the top level and Flask results
under `flask`. Each application has its own `median_under_20us` indicator.
Correct output alone does not satisfy the latency target.
