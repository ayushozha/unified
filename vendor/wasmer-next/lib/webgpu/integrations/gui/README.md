# GUI and WebGPU together

This package runs WASIX guests that use both Wasmer GUI and WebGPU. The GUI
host supplies its window and headless surface targets. WebGPU uses those
targets when the guest creates a surface from its GUI window's selector.

From the WebGPU repository root, with wasixcc installed:

```sh
make dawn
make gui-programs
cargo run --locked -p wasmer-webgpu-gui --features winit --bin gui_wasmer -- \
    --window --webgpu integrations/gui/out/triangle.wasm
```

For headless rendering, omit `--window` and pass a frame count after the
guest path. The `--webgpu` flag is accepted for existing invocations. This
runner provides WebGPU by default.

```sh
make test-gui          # Headless frames, readback and display scaling
make test-gui-windows  # Opens a real window
```

Use `GUI_CARGO_FLAGS="--no-default-features --features wgpu"` on either
test target to select wgpu. With wgpu, set `WEBGPU_TEST_FALLBACK_ADAPTER=1`
to select a software adapter. A native test window that cannot be seen
reports a skip. With `WEBGPU_TEST_FRAMES_TOLD=1` the window test's guest also
asks to be told when its frames reached the display, which Dawn on macOS
answers for every frame and other hosts for none.

On macOS with Dawn or wgpu, the window test also opts in to retained presentation. It
commits a color layer and a GPU-backed texture, tests the revision rules and
backing immutability, then presents through the ordinary surface.

WebGPU resolves the surface contract by version. When embedding a local GUI
checkout, add its surface crate to your workspace's crates.io patches so GUI
and WebGPU share the same Rust types:

```toml
[patch.crates-io]
wasmer-gui-surface = { path = "path/to/gui/surface" }
```

For a Git dependency on GUI, use the same URL and source reference as the GUI
dependency in place of the path.
