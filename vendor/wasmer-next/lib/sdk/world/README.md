# Wasmer World for Rust

Use the local `wasmer-world` crate to run small WebAssembly environments
with checkpoints. To run packages with directories, networking or WASIX
commands, use the sibling [native SDK](../native/README.md).

```rust
use wasmer_world::{Error, Value, World};

fn main() -> Result<(), Error> {
    let source = r#"(module
        (memory (export "memory") 1 2)
        (func (export "add") (param i32) (result i32)
            (i32.store (i32.const 0)
                (i32.add (i32.load (i32.const 0)) (local.get 0)))
            (i32.load (i32.const 0))))"#;
    let program = World::builder(source).pages(2).fuel(1000).compile()?;
    let mut first = program.create();
    let empty = first.snapshot();
    first.call("add", &[Value::I32(7)])?;
    let mut branch = first.fork();
    let value = branch.call("add", &[Value::I32(3)])?;
    assert_eq!(&*value, &[Value::I32(10)]);
    assert_eq!(&first.snapshot().memory()[..4], &7_i32.to_le_bytes());
    first.rewind(&empty)?;
    assert_eq!(&first.snapshot().memory()[..4], &[0; 4]);
    Ok(())
}
```

One program can create many independent worlds. Each worker thread keeps
one warm execution store. Switching programs replaces that store. A worker
that stays idle can retain the most recent store until it switches programs
or exits. Move worlds and snapshots across workers as needed.

A successful call commits memory and mutable globals together. A trap, a
missing export, a type mismatch or fuel exhaustion preserves the last
checkpoint. Rewind accepts snapshots from any branch of the same compiled
program. A snapshot keeps its program and memory alive.

The current contract accepts binary or text modules with one exported
private memory, numeric calls and no imports, tables, passive segments
or start function. The page limit caps memory growth. The per-call
instruction budget is not a wall-clock deadline and does not bound
compilation cost. Treat compilation inputs as trusted.

Run `cargo +nightly test --locked -p wasmer-world` from the Wasmer workspace.

Use `world.save(path)?` and `world.restore(path)?` for local disk recovery.
Only restore trusted files made with the same source bytes, execution
limits, architecture and compatible engine. A file contains the state of
the guest in compressed form, without encryption or a producer signature.
Saving atomically replaces the destination after syncing the new file.
A failed restore preserves all state of the running world.
