# WASIX v2 dynamic linking

`Module::parse` and `Plan::new` implement the metadata/planning part of
[the execution architecture](../../../docs/architecture/execution.md#dynamic-linking). The runtime connects the four existing `dl_*` imports to per-image
source graphs and per-store instances for the bounded native and browser profiles below.
Every module is compiled from the bytes it was built with and instantiated as built;
libc2 calls constructors after publication.

## How a module is loaded

No module's bytes are changed, the main's or a library's. The loader reads a module's
linking metadata (`dylink.0`, imports, exports, element segments) from its bytes, plans
from that, and has the engine instantiate the module. This is what the original Wasmer
linker did (`lib/wasix/src/state/linker` in wasmerio/wasmer); the planner, the all-store
transaction and its rollback are this loader's own.

wasm-ld generates four functions into every dynamically linked module. The program's
author does not write them, and they call no import:

| Function | What it does | Who runs it |
| --- | --- | --- |
| `__wasm_init_memory`, the start function | copies the module's data segments into memory, once: a flag in the module's own data guards the copy | the engine, at every instantiation |
| `__wasm_apply_data_relocs` | stores the addresses that depend on where modules were loaded into the module's data | the loader, once per process |
| `__wasm_apply_tls_relocs` | the same, inside the current thread's TLS block | the loader for the loading thread; `__wasm_init_tls` for every other |
| `__wasm_init_tls(block)` | copies the TLS image to `block`, points `__tls_base` at it, and calls the function above | the loader, once per further thread |

The order, for a main `M` and its libraries `L1..Ln`, dependencies first:

1. **Plan** from metadata: graph, bases, table slots, symbol targets. Missing symbols and
   type mismatches fail here, before any instance exists.
2. **Reserve** memory for each library.
3. **Instantiate `M`** (exec does, `wasix_exec::instantiate_module`). Its `GOT.*` imports
   are host-owned globals holding the planned addresses. Its function imports from
   libraries go through forwarders, since no library instance exists yet.
4. **Instantiate `L1..Ln`** in dependency order. Imports bind to the exports of modules
   already instantiated, by name, and to forwarders for cycles.
5. **Fill** what needed live instances: the TLS addresses (each library's `__tls_base`
   after its start function ran) and the table slots.
6. **Relocate**, once per process: the two relocation helpers of each library, then of `M`.
7. **Publish**, then constructors: libc2 drains the queue, or the host calls them for v1.

`dlopen` runs steps 2 and 4 to 6 for the new libraries in the calling thread's store,
inside the transaction's Prepare phase. Every other store instantiates them in the Apply
phase, when the loading store's instances have copied their data: each finds the flag set,
fills its own table, and gets a TLS block the host reserved, through `__wasm_init_tls`. A
new thread replays the same for every loaded library before its entry runs.

What follows from running modules as built:

- **Guest code runs during a load**: the start function and the helpers above, with every
  other thread of the process parked. One that loops holds the process until it is killed.
  Linker-made ones call no import; what an import does when one calls it is not defined.
- **A dynamic module with an active data segment is refused.** Every thread's instance
  would apply it again, over data the program changed. lld emits passive segments for a
  shared memory. A side module that defines its own table is refused too.
- **A failed load is rolled back**: each store empties its new table slots and restores
  rebound lazy slots, and the loader zeroes each new library's range (which clears the
  flag) and releases it. What a hand-written helper wrote outside its own module stays.
- **A dynamically linked main starts from its compiled module alone.** The loader reads
  the main's metadata from what the engine keeps of a module (its `ModuleInfo` and its
  `dylink.0` section), the same way on every backend. A main read back from an artifact
  (`wasmer compile`) starts as one just compiled does. In a browser the engine has that
  description only of a module it compiled from bytes: one made from a
  `WebAssembly.Module` alone does not start. A library's metadata is parsed from its
  file's bytes, before it compiles.
- **An instance is asked by name for what it imported from `env`.** A position-independent
  main imports its memory, function table, `__stack_pointer` and exception tags. Exec adds
  them to the instance's exports, where the ABIs and this loader look them up.

The caller supplies validated module descriptions, identity-deduplicated dependency
edges matching each `needed` list, the root and the global lookup order. The runtime opens
files through the current caller's guest namespace and retains the opened Image
backing for identity lifetime. The pure planner preserves runtime paths; the
loader searches literal paths without `$ORIGIN` or other expansion.

Supported metadata is wasm32 core modules with function signatures, import/export
indices and types, `dylink.0` allocation information, dependencies, runtime paths
and symbol flags. Duplicate sections/entries, dangling strong flag entries, malformed or
trailing subsection fields, invalid alignments and unknown flag bits fail parsing.
Undefined weak annotations omitted from actual wasm imports by lld are retained;
semantic `env` flags also apply to GOT imports. Unknown subsections are retained
for a later compatibility check, not interpreted.
GC/typed-function signatures, exact function imports/exports and wasm64 are rejected.

Plans contain cycle-safe graph order, aligned relative memory/table reservations,
direct function and GOT fixups, and separate TLS/absolute/data offsets. Tables
reserve null at zero and the existing signal sentinels at one and two. Global scope precedes the local load group; hidden/local
definitions bind locally. Lookup takes the first visible definition including weak
definitions, as musl's `ldso/dynlink.c:find_sym2` does. Missing strong NOW references
fail, missing weak references become zero, and missing strong LAZY direct
functions remain explicitly deferred. Missing GOT references and type errors
are errors in either mode. Non-linker import
namespaces and well-known `env` infrastructure are host bindings requiring checks.
This is userspace linker policy; Linux `fs/binfmt_elf.c:load_elf_binary` loads the
interpreter, rather than implementing these symbol lookups in the kernel.

Reservations describe a fresh relative layout, not additions to an existing live
image. The image owner must supply aligned bases and reconcile proposed function
slots with element segments and imported function aliases. `deferred_checks`
records that reconciliation, host import checking and unknown global values.

`Module::parse` also reads where a module's active element segments go, so the planner
gives a function the slot its own module puts it in, and names each exported function, so
the loader finds a symbol's definition in an instance by its export. A module that
exports one of the helpers' names with another type is refused, as is an asyncify module.

The native path supports startup DT_NEEDED and nonsecure LD_PRELOAD, NOW explicit
handles, exported data/functions, per-store DSO TLS, cyclic direct-function dependencies with resolved NOW targets, existing
and future peers, shared `Image` CLONE_VM groups, missing-symbol rollback, and
no-unload close. Existing admission registers every store; an atomic
mm image-owner token rejects mixed/custom or independently selected owners.
All registered stores park, instantiate the new libraries and fill their tables before
atomic graph publication; libc2 drains constructors afterward. Fresh exec selects a new
image/mm, retaining surviving old-mm attachments. Shared graphs contain source,
layout, file owners and immutable compiled artifacts, never store-local engine objects.
The image coordinator parses each DSO once and caches its compiled
Module per source/engine/format. Stores instantiate that code with their own
imports, tables, globals and TLS; required range/identity checks remain.
The image releases cache ownership at logical retirement, while live engine
instances retain their normal code ownership.

Native embedders can opt into reuse across loader roots by passing the same
`Arc<DylinkCache>` to `wasix_runtime::MachineBuilder::dylink_cache`. The default
disables in-memory cross-root reuse, as does a zero byte budget. This works
with custom loaders that reuse the same compiled main artifact: the main's parsed metadata
is keyed by that artifact's identity.
Side-file parsing uses live shared image identities or the image's content hash for copied
files.

Side modules load through the machine's `Loader::load_side` with the main instance's
engine and a `SideRequest`: the side module's content hash, a layout tag (the memory
styles its code is compiled for) and its image, which a loader compiles as it is on a cache
miss. `wasix_load::ModuleLoader` composes the persistent key from these, its compiler's
version and the engine's settings. One compiled module serves every main.
`prepare_side_for_prewarm` yields the layout for a side-only file.

On native engines, `DylinkCache::with_forwarders` also admits checked
modules generated for indirect calls. The native SDK opts in for its
client cache. Other embedders keep the existing per-image behavior unless
they opt in. Reuse requires matching engine identity, deterministic profile
and every generated byte, including signatures, table limits and slots.
Each instance receives its own imported table. The generated bytes and
reported artifact size share the library budget. If the engine cannot
report a size, the cache returns the module without retaining it.

The byte and optional entry limits evict least-recently-used entries. An
optional time-to-idle evicts entries on a host thread even without further
access. Identical preparations in flight share their result. `stats()`
reports cumulative hits (including joined preparations), misses and evictions,
plus the current charged bytes and entry count.

The cache holds only weak references to package byte owners. It charges its
own parsed source and plan allocations and the engine's measured compiled
artifact heap. Native archives also charge their backing bytes. The cache
does not own a Store or Engine. Active roots may continue using artifacts
after eviction, and the engine's executable mappings retain their existing
engine-managed lifetime. Dependency lookup, memory reservations, stack/TLS,
table placement and relocation still run for each root.

The browser JS profile uses the same EH/PIC NOW and direct-function LAZY loader.
The browser's engine object envelopes transport compiled Modules into future/idle realms; a cold realm
uses Wasmer's existing retained-source compile-once/cache fallback. No compilation
Promise is awaited on a blocking guest worker. Cold compilation errors return
normal preparation errors before publication. Generated forwarding code is cached
per exact signature/slot/table-limit variant. The host supplies a main Module that was
compiled from bytes: the engine describes only such a module (`Module::info`), and the
loader reads the main's metadata from that description. Opaque host Modules use the
existing transport contract. NEXT and asyncify remain unsupported.

Startup prepares imports before main instantiation using the committed
new environment and security identity. Secure startup ignores LD_LIBRARY_PATH
and LD_PRELOAD without rewriting the guest environment. Files use the existing
namespace/credential/regular-file/noexec path, never host paths. Explicit preloads
precede needed libraries in global scope after main; file identity deduplicates
both, and real metadata dependency edges stay intact.

The optional host-only `Abi::prepare` returns a store-local consuming bind
attachment; ordinary/custom ABI defaults retain their imports/bind behavior.
A trusted Kernel startup snapshot and closed/drained admission prove the initial
mm is fresh and has only its starting task before real memory/layout attaches.
Reservations then reuse the existing mmap allocator. Main is instantiated first
with typed NOW forwarders, so side modules use its actual tags/libc functions.
The existing transaction instantiates every library and applies all relocations before
the main's entry; future stores prepare their own imports/TLS against that committed graph. Custom
controls without startup snapshots retain their prior dependency-free plugin
profile and cannot start metadata requiring dependencies.

Libc drains queued DSO constructors after main TLS/SSP and secure initialization,
before main `_init`/constructors. It reuses the recursive loader lock and permits
nested dlopen and constructor-created threads after publication. Main TLS remains
libc/pthread-owned; side imports requiring late binding to main TLS stay rejected.
Explicit-handle `dlsym` of main TLS reads the calling store's current
`__tls_base`, so initialized pthreads see their own block without changing
the frozen import bindings or taking ownership of main TLS.
No constructor runs under the gate; the linker's helpers do.

Pre-instantiation preparation runs after kernel exec commit. Existing failures
before the no-return boundary keep the old image; new-image startup failures
retain the current SIGSEGV/error behavior and cannot resume the old executable.
This stage does not adopt musl's startup-linker exit127 convention. Pre-bind
embedding failures return an error plus the existing process fault; a failed
post-bind prepare_entry follows the existing entry-fault status path. Scoped
cleanup releases unpublished reservations before runner retirement, while
surviving old-mm CLONE_VM users retain their original image.

When a resolved direct-function provider has not yet been instantiated, the store
creates a typed Wasm forwarding function calling its reserved table slot, with no
symbol lookup or per-call host resolver. Their instances remain stage-owned until publication and are retained
with the committed per-store graph afterward. Imported/re-exported function
chains resolve to concrete definitions; table elements and symbol addresses use
those definitions rather than forwarding aliases. All targets are filled by
host Apply before atomic publication, and rollback clears only new slots. Future
stores replay the same frozen NOW targets with their own forwarding instances.

Native and browser `RTLD_LAZY` can defer a missing strong direct-function import.
A typed Wasm forwarder calls its reserved per-store slot, initially
populated with an `unreachable` stub. Calling it while unresolved follows the
existing process SIGILL trap path; it does not kill other CLONE_VM processes.
A call that has already selected an unresolved stub keeps that outcome if a
concurrent publication binds the slot; an executing guest frame is never replayed.
A later GLOBAL load or promotion binds that edge once, in every current store
and future-store replay, without rebinding old NOW targets. The existing loader
transaction saves and restores the exact prior values of changed deferred slots
on failure or cancellation. Constructors still run only after publication.
NOW takes precedence when both binding mode bits are supplied; startup stays NOW.
Missing GOT.func/GOT.mem/data/TLS references and unresolved function exports,
elements or references requiring a concrete definition remain unsupported.

A library's `GOT.mem` import of a main TLS variable is a host-owned global of the
library's store: the variable's address in that store's thread, the thread's main TLS
base plus the variable's offset. A thread that loads the library has its base already.
A thread created later instantiates the library before its libc sets `__tls_base`, so
the loader takes the base from the thread's start block as the thread starts
(`LoadPolicy::thread_tls_base`): `tls_base` of v1's `__wasi_thread_start_t`, and of
libc2's `struct start_block` (`guest/libc/src/thread/wasm32/clone.c`). The binding is the
thread's, set once: guest code that re-points `__tls_base` afterwards moves `dlsym`'s
answer, not the import. An import whose offset is outside the main's TLS block is
rejected.

The profile fails closed for asyncify, NEXT,
caller-sensitive lookup, active data segments and definition-free function
alias cycles. DSO-local TLS and calls through main libc TLS accessors are supported.
Ptrace syscall-entry/exit stops retain their exact pending future. An opt-in per-store
driver pauses that future only at a kernel-origin syscall-entry/exit stop, services
validated host loader work under the store lock, then resumes the same future without
continuing the tracee or replaying ptrace events. Other pending kernel operations
keep progressing to their ordinary safe return boundary; they may hold loader-needed
locks. Mutable tracer siginfo cannot grant outside cooperation. Default/custom ABIs
remain opted out; no acknowledgement is fabricated.

Managed runners await store retirement and drain only their counted loader cleanup
jobs; unrelated host work remains detached. Weak final callbacks run after guest/task
teardown and prior loader jobs. Kernel membership by original gate includes unstarted
and surviving CLONE_VM users; common mappings retire only after the last user, while
retained Rust handles keep metadata and the owner nonce until their final drop.
Retired images/stores reject entry and loader reuse. Exec keeps a fresh mm independent
from surviving old-mm users, and dead weak callbacks are pruned across replacements.

Cancellation transfers the exact suspended cleanup continuation; provided native
workers finish their loader scope before exiting. Externally driven callers must
keep the executor context alive for transferred cleanup, as required by the host
executor. This preserves the existing whole-run Kernel cancellation policy and does
not provide recovery after the embedding application shuts that executor down.

The pure core tests do not need the engine:

```sh
cargo test -p wasix-dylink --no-default-features
```

The existing default `sys` and optional `js` engine feature wiring is retained.

With `sys`, `StagedExports` (`src/store.rs`) is one store's
instantiate/apply/rollback/publication building block. Instantiation checks the supplied
address-space memory/table identity and that the module's element slots are fresh and
empty, reserves table capacity, and has the engine instantiate the module as built.
Apply fills the planned table slots, with no awaits or guest calls.
Rollback empties the module's slots and zeroes what its code initialized; old image state
and signal sentinel slots remain untouched. Publication consumes an applied staging
object. The caller must retain the object for rollback until the mm-wide transaction
publishes every store; there is no implicit cross-store coordination or cancellation
guarantee in this type. The runtime coordinator supplies mm-wide phases, image ownership
and the libc protocol. Wasm physical capacity growth cannot be rolled back.

The engine-backed unit tests are opt-in, so the pure planner tests stay cheap:

```sh
cargo test -p wasix-dylink --no-default-features --features engine-tests
```


Wasm32 WASIX v1 PIC mains use the same loading, all-store publication and cleanup. Wasix1 supplies the base ABI and its legacy
path, handle and symbol-scope policy. As in the v1 linker, actual Wasm exports
resolve by name even when their dylink flags mark them hidden/local; TLS and
absolute-address flags still control addressing. Native v2 lookup keeps visibility
strict. Its unchanged libc does not drain a loader
constructor queue: each successful transaction instead claims its newly loaded
side constructor batch and invokes it through an ordinary guest call,
after admission reopens. Recursive loads own distinct batches. Resident reopens
never replay constructors, including a batch abandoned by a guest trap or
cancellation. A guest constructor error remains the original calling-task error;
it does not roll back published guest effects or trigger loader-wide failure.
Main constructors remain owned by the base ABI's `_initialize`/`_start` path.
A v1 guest's malloc grows its heap with `memory.grow` and breaks if the host grows
memory in the middle of an allocation, so wasix1's policy supplies a `ThreadTls` hook
(`LoadPolicy::thread_tls`). The loader then reserves no TLS block for a new thread.
Before the thread's entry runs, with no loader lock held, the hook allocates and
initializes its block of each library in the guest, as the v1 linker did, and the
loader fills in the imports of those libraries' TLS variables. A load while threads
run still reserves their blocks of the new libraries in the host.
