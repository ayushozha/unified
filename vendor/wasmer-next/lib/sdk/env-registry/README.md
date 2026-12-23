# Wasmer environment registry

Publish an RL environment and its verifier as one versioned `.webc` package,
find it again by name and version, and load it into a
[`wasmer-world`](../world/README.md). A registry is a plain directory. It
needs no server and no network.

```rust
use wasmer_env_registry::{Manifest, Registry, VersionReq};
use wasmer_world::Value;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    # let folder = tempfile::tempdir()?;
    # let directory = folder.path();
    let source = "tests/fixtures/episode";
    let registry = Registry::create(directory)?;
    registry.publish(Manifest::from_dir(source)?.pack(source)?)?;

    let entry = registry.resolve("scalar-episode", &VersionReq::parse("^1.0")?)?;
    let environment = registry.load(&entry)?;
    let programs = environment.compile()?;

    let mut world = programs.environment.create();
    world.reset_episode(environment.manifest().seed(Some(40))?)?;
    let step = world.step(2)?;
    assert!(step.terminated);

    let mut verifier = programs.verifier.expect("packaged above").create();
    let score = verifier.call("grade", &[Value::I32(step.observation)])?;
    assert_eq!(&*score, &[Value::F64(1.0)]);
    Ok(())
}
```

## Author an environment

Write `environment.toml` and name each module by its path. Modules may be Wasm
or WAT. See [the example](tests/fixtures/episode/environment.toml).

| Key | Meaning |
| --- | --- |
| `name`, `version`, `description` | Identity. Names use `a-z`, `0-9` and `-`. Versions are semantic versions. |
| `modules` | Module name to file. A package stores the SHA-256 of each module instead. |
| `entrypoint` | The environment's module and its protocol. `scalar` is the `reset` and `step` protocol of `wasmer-world`. |
| `verifier` | Optional module and export that score an episode. It compiles to its own program, so the environment's memory never holds the answers. |
| `observation`, `action` | The values each can take, as Gymnasium's `Discrete`. |
| `seed` | `"caller"`: every reset needs a seed. `{ fixed = 7 }`: every episode uses this one. |
| `limits` | Memory pages and fuel per call. They are part of the environment because they can change an episode. |
| `capabilities` | Host services the environment cannot run without. A world grants none, so `compile` refuses an environment that lists any. |

Unknown keys are refused.

## Directory layout

```text
config.json          {"v":1}
index/ab/cd/<name>   one JSON line per version
blobs/sha256/<hex>   the packages
.lock                held by writers
```

The index follows [Cargo's sparse registry index][cargo]: a client works out
the path from the name and reads one small file. Blobs follow the
[OCI image layout][oci]: a file is named by the SHA-256 of its bytes. Every
path except the listing of all names can be fetched with a plain `GET`, so a
static file server could publish the directory. No HTTP client exists yet.

[cargo]: https://doc.rust-lang.org/cargo/reference/registry-index.html
[oci]: https://github.com/opencontainers/image-spec/blob/main/image-layout.md

## Guarantees

- A published version never changes. Publishing it again is refused, also
  after a yank.
- `resolve` skips yanked versions unless the requirement pins one exactly,
  such as `=1.2.3`.
- `load` checks the package's size and SHA-256, its name and version, and the
  digest of every module before it returns.
- Writers take turns through a file lock and replace files in one step.
  Readers need no lock and no write access. The lock needs a filesystem with
  working file locks, which some network mounts lack.

The digests catch damage and a swapped package. They do not prove who
published it: someone who can write to the directory can change a package and
its index line together. An entry's `digest` covers the manifest and every
module, so a signature over it would close that gap. There are no signatures
yet. Compiling runs on the host outside the fuel limit, so load only from
registries you trust.
