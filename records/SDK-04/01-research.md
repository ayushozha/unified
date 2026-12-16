# SDK-04 · Create an environment with an explicit builder

Main 81d8d915 offers package assembly through SandboxBuilder in
vendor/wasmer-next/lib/sdk/native/src/sandbox.rs, including by-value
methods such as env and network. The original Python SDK builds
package sandboxes through sandboxes.create. The new world SDK has
Program::compile and Program::create. It lacks a fluent builder for its
bounded, import-free WebAssembly environments.

Use the same consuming Rust pattern for World::builder with pages and
fuel. Give Python the same interface and immutable chaining over the
same Rust builder. Accept text and binary source, validate through
Program::compile, and expose both compile-once/create-many and one-shot
construction. Make the default and explicit paths agree. Keep package
commands on the Sandbox path to preserve its permissions.

Test reusing a builder, independent derived configurations, invalid
limits, imported modules, worker handoff, memory growth and exhausted
fuel. Measure the installed package using direct one-shot creation and
the equivalent builder. Compare ordered return values, setup overhead,
memory and latency. Do not change the existing wasmer-sdk API or claim
a resource policy for an external process.
