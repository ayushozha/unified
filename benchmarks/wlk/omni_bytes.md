# Reproduce the OmniWorld binary transfer measurement

Use a macOS arm64 build of the repository's Wasmer 8 CLI and a private,
writable fixture directory. The compiled module cache must be created by
your own build. Never load a cache from an untrusted source. Run from the
repository root with `WASMER_RL_CLI` set to the absolute CLI path.

```sh
export UNIFIED_OMNI_FIXTURES="$(mktemp -d)"
images=vendor/wasmer-next/lib/sdk/rl-python/images
python3 "$images/wheels.py" python313 "$UNIFIED_OMNI_FIXTURES"
"$WASMER_RL_CLI" package unpack --format webc \
  --out-dir "$UNIFIED_OMNI_FIXTURES/package" \
  "$UNIFIED_OMNI_FIXTURES/python--python@3.13.20.webc"
ln -s package/python "$UNIFIED_OMNI_FIXTURES/python313_unmodified.wasm"
ln -s package/fs "$UNIFIED_OMNI_FIXTURES/python313-rootfs"
cargo +nightly test --locked --release \
  --manifest-path benchmarks/omniworld/engine/Cargo.toml \
  --bin wasmer8-omniworld -- --ignored --exact py_vm::exchange::tests::binary_round_trip
python3 benchmarks/wlk/omni_bytes.py
```

The native test verifies the module digest before boot. It exercises empty
input, the exact command buffer limit, an oversized input, insufficient
output capacity, a handler that raises, incidental console output, a wrong
return type, a fork and a rewind.

`ThreadWorldPool::call_bytes` resolves a named Python function in the
current world. The function accepts and returns bytes. The length returned
by the call identifies the valid prefix of the caller's output buffer.
Discard the world on a WebAssembly trap. An ordinary Python exception
leaves the interpreter available for a later call, including any application
state changes made by the handler before it failed.

Measure the same transformation using a text command and a direct call.
The text case uses hex to preserve all byte values. The direct case copies
the input to a Python bytes object and reads the reply through the checked
memory view. Neither path measures a complete training turn.
