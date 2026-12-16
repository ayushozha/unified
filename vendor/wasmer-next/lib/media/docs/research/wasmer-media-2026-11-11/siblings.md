# House style of wasmer-webgpu, wasmer-gui and wasmer-napi

Research for the wasmer-media design. Date: 2026-11-11.

Everything below was read in local checkouts. Paths are abbreviated:

| Prefix | Checkout | Revision read |
|---|---|---|
| `GUI/` | `$SCRATCH/refs/gui` | `41dac65` (2026-11-04), crate `wasmer-gui` 0.705.0 |
| `WGPU/` | `$SCRATCH/refs/webgpu` | `c65e1e3` (2026-10-30), crate `wasmer-webgpu` 0.705.0 |
| `NAPI/` | `~/Development/napi` | `b127dc6`, crate `wasmer-napi` 0.705.0 |
| `SDK/` | `~/Development/wasmer-sdk` | `507f34da` |
| `NAUTA/` | `<repo root>` | working tree |

Tags: **[V]** = read in the cited file at the cited line; **[I]** = inferred or from memory.
No web sources were used: every claim is about source code that is on disk.

The three siblings are not equally good models. wasmer-gui is the newest and the only one
whose API was designed from scratch for this situation; wasmer-webgpu had to keep an upstream
header (`webgpu.h`) byte-for-byte; wasmer-napi keeps Node's N-API and is the only one where
the host calls back into the guest. Where they disagree, the report says which one a new
sibling should copy and why.

---

## 0. The shape all three share

- A guest-side C header whose functions are WebAssembly imports of one named module; a Rust
  crate `wasmer-<x>` that provides those imports natively and, built for
  `wasm32-unknown-unknown` with a `js` feature, inside the Wasmer JS SDK's own wasm module.
  [V] `GUI/src/lib.rs:1-18`, `WGPU/src/lib.rs:1-21`, `NAPI/src/lib.rs:17-19`.
- An embedder-facing `XCtx` built with `XCtx::builder()`, carrying limits and policy, that
  yields `ctx.runtime_hooks()`; with the `wasix` cargo feature those hooks implement
  `wasmer_wasix::runtime::InstantiationHook` (`additional_imports`, `prepare_imports`,
  `configure_new_instance`). [V] `GUI/src/wasix.rs:9-46`, `WGPU/src/ctx.rs:213-216`,
  `NAPI/src/ctx.rs:268`.
- The hooks look at the module's import list and are inert for modules that do not import the
  namespace. [V] `GUI/src/ctx.rs:542-543`, `WGPU/README.md:73-75`, `SDK/rust/src/sandbox.rs:312`.
- `ctx.runtime_control().terminate_all()` as a sticky kill switch. [V] `GUI/src/ctx.rs:385-392`,
  `WGPU/src/ctx.rs:264-267`, `NAPI/src/ctx.rs:108-119`.
- Crate version 0.705.0 in all three, tracking `wasmer-wasix` 0.705; Wasmer dependencies are
  named by version and resolved by the embedding workspace, with the repo's own
  `[patch.crates-io]` pinning one Wasmer revision for standalone builds. [V]
  `WGPU/Cargo.toml:3,38-48,107-121`, `WGPU/README.md:199-212`.
- A standalone runner binary behind a `cli` feature: `gui_wasmer`, `webgpu_wasmer`,
  `napi_wasmer`. [V] `GUI/README.md:266-272`, `WGPU/README.md:32-37`, `NAPI/docs/cli.md:1-8`.
- Repository layout (gui and webgpu are near-identical): `spec/`, `codegen/`, `include/`,
  `guest/`, `src/abi/` (generated), `src/host/`, `js/`, `tests/`, `examples/`, `docs/`,
  `integrations/`. [V] `GUI/README.md:215-234`, `WGPU/README.md:168-181`.

---

## 1. Import module naming, versioning, growth, "Unimplemented = 0", feature queries

### wasmer-gui (the model to copy)

- Module name `wasmer_gui_v0`; the prefix `wasmer_gui_v` identifies any revision. [V]
  `GUI/include/wasmer/gui.h:29`, `GUI/src/lib.rs:50-53`.
- Header declares imports with
  `__attribute__((import_module("wasmer_gui_v0"), import_name("wguiX")))`; "there is no
  library to link". [V] `GUI/include/wasmer/gui.h:28-34`, `GUI/README.md:33-34`.
- Two version axes:
  1. The module name changes only for a break: "What would break a program built today waits
     for a `wasmer_gui_v1`, served next to this one." [V] `GUI/README.md:80-83`.
  2. `WGUI_ABI_VERSION = major << 16 | minor`, currently `0x00000002` (0.2). The INIT macro of
     `WGUIInstanceDescriptor` puts it in `abiVersion`; `wguiGetVersion()` returns the host's
     newest; 0 means the host has no such function. [V] `GUI/include/wasmer/gui.h:53-59,
     1582-1583, 2258-2263`.
- Host check at `wguiCreateInstance`: another major is `WGUIStatus_Unsupported`; and **while
  major is 0, any other minor is also refused**, because "Before 1.0 a minor version may lay
  structs out anew". A zeroed descriptor (`abiVersion == 0`) is treated as this version. [V]
  `GUI/src/host/global.rs:19-33`, `GUI/include/wasmer/gui.h:15-16`.
- **Unimplemented = 0.** `WGUIStatus_Unimplemented = 0`, `Success = 1`. For any import name in
  `wasmer_gui_v0` that this build does not know, the hooks synthesize a stub that does nothing
  and returns a zero of each result type. So a program built against a newer header still
  instantiates on an older host and learns what is missing when it calls. [V]
  `GUI/include/wasmer/gui.h:156-161`, `GUI/src/ctx.rs:469-495, 562-573`, test
  `GUI/src/ctx.rs:673-705`, guest test `GUI/tests/programs/newer.c:1-30`.
  - A *known* import declared with a different signature does not link. [V]
    `GUI/src/ctx.rs:707-721`.
  - An unknown *module revision* (`wasmer_gui_v9`) is refused at instantiation with a message
    naming the supported module. [V] `GUI/src/ctx.rs:545-551, 723-736`.
- The generator enforces what makes stubbing safe: every function returns a status or
  nothing; a function returning `uint32`/`bool` must be marked `"stub_result": "exception"`
  to assert that 0 is a safe answer (only `wguiGetVersion` and `wguiHasFeature` are). [V]
  `GUI/codegen/spec.py:450-455`, `GUI/spec/gui.json` (`get_version`), unit test
  `GUI/src/lib.rs:121-133`.
- Additive growth has four channels, all in v0:
  - new functions (stubbed on old hosts);
  - new event record types, and longer records: every record starts with its `size`, and "a
    record a program does not know, or one longer than it expects, is stepped over by its
    size" [V] `GUI/include/wasmer/gui.h:1957-1967`;
  - new chained structs: every descriptor starts with `WGUIChainedStruct* nextInChain`; hosts
    skip unknown `sType`s unless bit `WGUI_STYPE_MUST_UNDERSTAND = 0x80000000` is set, in
    which case the call fails with `Unsupported`. v0 defines no sTypes yet. [V]
    `GUI/include/wasmer/gui.h:79-83, 195-203, 1556-1563`, `GUI/src/abi/mod.rs:421-427`;
  - new enum values / feature names; unknown event-mask classes are accepted silently. [V]
    `GUI/src/host/instance.rs:234-239`.
- Feature queries: `wguiHasFeature(feature)`, `wguiGetFeatures(capacity, features, count)`,
  and `requiredFeatures` in the instance descriptor (missing one fails creation with
  `Unsupported`). A feature is "the host can do it **and** the embedder allows it": the window
  system's list filtered by `GuiPolicy`. [V] `GUI/include/wasmer/gui.h:2265-2281, 1586-1588`,
  `GUI/src/host/mod.rs:219-252`. 36 features; several are declared `Reserved:` (ClipboardData,
  PrimarySelection, Gestures, KeyboardLayout, TextSurrounding, DragAndDrop, EventFd,
  Gamepads). [V] `GUI/include/wasmer/gui.h:254-271`.
- Rule stated in the README: "What a host cannot do, it says. Features are asked for, never
  assumed, and nothing is imitated". [V] `GUI/README.md:95-97`.

### wasmer-webgpu (same naming, opposite stub policy)

- Module `wasmer_webgpu_v0`. [V] `WGPU/spec/abi.json:3`.
- `wasmer_wgpu_abi_version()` returns `major << 16 | minor`; `WEBGPU_ABI_VERSION = 0x0000_0001`;
  the guest shim checks the major half before anything else. [V] `WGPU/src/lib.rs:57-61`,
  `WGPU/docs/architecture.md:300-307`.
- An import name the build does not know makes the module `WebGpuAbi::Unknown` and it is
  **refused at instantiation**: "A guest that uses an addition imports it, so on a host that
  predates it the guest fails to instantiate rather than at some later call." [V]
  `WGPU/src/lib.rs:63-87`, `WGPU/docs/architecture.md:303-307`.
- Reason [I]: `webgpu.h` functions return handles, `void` or values with no "unimplemented"
  code, so a zero stub cannot be told apart from a real answer. gui could adopt the lenient
  policy because it controlled its own return convention.
- Feature queries are WebGPU's own (`wgpuAdapterHasFeature`, instance features); the only
  Wasmer additions are `WGPUWasixSurfaceSourceCanvas` (sType `0x00070001`, vendor prefix
  `0x0007`) and `wgpuWasixSurfaceGetSize`. [V] `WGPU/include/webgpu/webgpu_wasix.h:20-55`,
  `WGPU/spec/abi.json:171-215`, vendor prefix at `abi.json:173`.

### wasmer-napi (outlier, older)

- Standard N-API lives in the unversioned module `napi`; the version is inferred from the
  import names (all known → `V10`, any unknown → `Unknown` → refused). Wasmer's additions live
  in `napi_extension_wasmer_v0`, matched strictly. [V] `NAPI/src/lib.rs:17-19, 215-233`,
  `NAPI/src/ctx.rs:236-266, 343-358`.
- Option structs are versioned with leading `size` + `version` fields, and v2 structs embed
  v1 and append (`..._options_v2 { v1; realm_or_null; }`). [V]
  `NAPI/include/unofficial_napi_wasm32_abi.h:10-16, 63-67, 79-83`.

---

## 2. Handles, struct layout for wasm32, who allocates, variable-size results

### Handles

| | gui | webgpu |
|---|---|---|
| C type | `typedef uint32_t WGUIWindow;` etc. [V] `GUI/include/wasmer/gui.h:126-138` | upstream opaque pointers, 32-bit on wasm32 [V] `WGPU/docs/architecture.md:71` |
| Encoding | `(generation << 20) \| (index + 1)`, 12-bit generation [V] `GUI/src/host/table.rs:55-68` | `(generation << 24) \| (index + 1)`, 8-bit generation [V] `WGPU/src/native/table.rs:33-57` |
| Null | 0 is never a handle [V] `gui.h:118-120` | 0 is null [V] `architecture.md:103` |
| Checks | liveness + type on every use; failure is `WGUIStatus_InvalidHandle`, "never a wrong object" [V] `GUI/src/host/table.rs:1-6`, `GUI/docs/architecture.md:32-35` | liveness + type; failure is a WebGPU validation error or null result [V] `WGPU/docs/architecture.md:101-107` |
| Lifetime | no reference counts; `wguiXDestroy` returns `void`; each entry records the instance it was made on and dies with it [V] `GUI/src/host/table.rs:43-48`, `GUI/src/host/mod.rs:298-318` | guest reference count per entry (`AddRef`/`Release`), because `webgpu.h` says so [V] `WGPU/src/native/table.rs:18-26` |
| Table scope | one table per `GuiScope` (a command and what it spawns) [V] `GUI/src/host/mod.rs:156-161`, `GUI/src/ctx.rs:320-332` | one per guest process, found through the linear memory's base address [V] `WGPU/src/native/mod.rs:84-131` |
| Threads | a handle works on every thread [V] `gui.h:118-120` | natively yes; in a browser a handle belongs to the worker that made it [V] `WGPU/README.md:117-118` |
| Guest exit | `GuiEnv::drop` destroys the instances that wasm instance created [V] `GUI/src/env.rs:44-54` | host dropped with the process; devices destroyed on terminate [V] `WGPU/src/ctx.rs:264-267` |

Reusing a slot bumps its generation in both. [V] `GUI/src/host/table.rs:117-120`,
`WGPU/docs/architecture.md:106-107`.

### Layout rules (gui's generator rules; a new header should adopt them verbatim)

- Target is wasm32: pointers and `size_t` are 4 bytes, 4-aligned (`SIZE(WGUIStringView, 8, 4)`).
  [V] `GUI/guest/tests/abi_check.gen.c:16-21`.
- Lowering of C arguments to wasm, as documented for webgpu and identical in gui: handle,
  enum, `uint32_t`, `size_t`, bool, any pointer → `i32`; `uint64_t` and 64-bit flags → `i64`;
  `float`/`double` → `f32`/`f64`. [V] `WGPU/docs/architecture.md:69-75`,
  `GUI/src/abi/imports.gen.rs:8-54`.
- **Structs are never passed by value across the import**: gui's generator refuses it
  ("structs are passed by pointer"); webgpu, which inherits by-value structs from `webgpu.h`,
  lowers them to a pointer to a copy. [V] `GUI/codegen/spec.py:458`,
  `WGPU/docs/architecture.md:74`.
- Enums are `typedef enum` with `_Force32 = 0x7FFFFFFF`; bool is `typedef uint32_t WGUIBool`;
  flag sets are `uint64_t` (`WGUIFlags`) where they "have room for 64", else `uint32_t` with
  `static const` values. [V] `GUI/include/wasmer/gui.h:114-116, 192, 1019-1021`.
- Every extensible descriptor starts with `WGUIChainedStruct* nextInChain` and has a
  `WGUI_X_INIT` macro usable from C99, C11 and C++11+. [V] `GUI/include/wasmer/gui.h:36-49,
  1580-1603`. A `NULL` descriptor means "the INIT values". [V] `gui.h:2276-2281`.
- Strings: UTF-8, never required to be NUL-terminated. In structs:
  `WGUIStringView { const char* data; size_t length; }` with `length == WGUI_STRLEN (SIZE_MAX)`
  meaning "NUL-terminated". As function arguments: a `(const char* s, size_t sLength)` pair.
  Invalid UTF-8 is `InvalidArgument`. [V] `GUI/include/wasmer/gui.h:67-68, 140-152, 170-173,
  2480`.
- Arrays are `(size_t count, const T* items)`, inputs only. [V] `GUI/codegen/spec.py:464`,
  `gui.h:2404, 2531`.
- Event records are a wire format, not C ABI: little-endian, 8-byte aligned, fixed-width
  fields only, **no implicit padding** (explicit `reserved` fields), fixed part a multiple of
  8, total ≤ `WGUI_MAX_EVENT_SIZE = 8192`; strings inside a record are
  `WGUIEventString { uint32_t offset; uint32_t length; }` relative to the record start. The
  generator fails the build on a violation. [V] `GUI/include/wasmer/gui.h:61-65, 1957-1990`,
  `GUI/codegen/spec.py:428-446`.
- 32-byte record header: `size, type, flags, window, u64 timestamp (ns, monotonic,
  non-decreasing), device, sequence`. [V] `GUI/include/wasmer/gui.h:1962-1981`,
  `GUI/codegen/spec.py:40` (`HEADER_SIZE = 32`).
- Guest-controlled counts have host ceilings: gui `MAX_ARRAY_LENGTH = 1<<16`,
  `MAX_STRING_BYTES = 1<<20`, `MAX_CHAIN_LENGTH = 16`; webgpu `1<<20` and `64<<20`. [V]
  `GUI/src/abi/mod.rs:72-77`, `WGPU/src/abi/mod.rs:71-74`.
- Units are part of the convention: physical pixels, nanosecond `uint64_t` times,
  `WGUI_WAIT_FOREVER = UINT64_MAX`, refresh rate in thousandths of a hertz. [V]
  `GUI/include/wasmer/gui.h:18-19, 70-71, 1646-1647`.
- NAPI's equivalent is a hand-written mirror header of fixed-width "wire" structs with
  `_Static_assert(sizeof(...) == N)`, every pointer/`size_t` a `uint32_t`. [V]
  `NAPI/include/unofficial_napi_wasm32_abi.h:7-9, 105-137`.

### Who allocates

- **The guest, always.** The host "reads structs out of guest memory and writes results back
  with bounds-checked copies; it never keeps a pointer". [V] `WGPU/docs/architecture.md:109-115`.
- A pointer outside linear memory traps the guest ("like the segfault it is"); every other
  decoding error is a status. A host panic becomes a guest trap, never an unwind through wasm
  frames. [V] `GUI/src/host/mod.rs:387-397, 448-471`.
- Guest memory is shared with the guest's other threads, so bytes are copied out before the
  backend looks at them. [V] `WGPU/src/host/queue.rs:71-73`, `WGPU/docs/dawn.md:83-87`.
- webgpu's `wgpuBufferGetMappedRange` cannot return a host pointer, so the guest shim
  allocates a **shadow in the guest heap** and copies through
  `wgpuBufferReadMappedRange`/`WriteMappedRange`. [V] `WGPU/docs/architecture.md:176-184`.
  There is no zero-copy host-memory view in any sibling.

### Variable-size results (three patterns, all caller-allocated)

1. **List/name getters**: `(size_t capacity, T* out, size_t* count)`; the host writes up to
   `capacity` and always sets the full count/length. `wguiGetFeatures`,
   `wguiInstanceGetDisplays`, `wguiDisplayGetName`, `wguiWindowGetSurfaceSelector`. [V]
   `GUI/include/wasmer/gui.h:2269-2274, 2350-2356, 2444-2449, 2467-2476`.
2. **All-or-nothing blobs**: `WGUIStatus_BufferTooSmall` — "The size needed was written;
   nothing else was" (`wguiInstanceReadClipboard`). [V] `GUI/include/wasmer/gui.h:176-177,
   2378-2388`. webgpu's blob getters return the bytes required and fill only if it fits;
   `wasmer_wgpu_poll` returns bytes written or `-needed`. [V] `WGPU/docs/architecture.md:89-90`,
   `WGPU/spec/abi.json:78-81`.
3. **Record batches**: `wguiInstancePollEvents(instance, buffer, capacity, &written)` copies
   as many whole records as fit; the buffer must be 8-byte aligned and at least
   `WGUI_MAX_EVENT_SIZE`, "so one record always fits". [V] `GUI/include/wasmer/gui.h:2296-2310`.

### Bulk data (relevant to media)

- `wguiWindowPresentPixels` copies the frame out of guest memory **during the call**; the
  window system keeps one slot for the newest frame, never a queue ("Frames weigh megabytes
  and a guest can draw faster than anything shows"). Limit `max_frame_bytes` = 128 MiB. [V]
  `GUI/docs/architecture.md:213-226`, `GUI/include/wasmer/gui.h:2602-2619`, `GUI/src/ctx.rs:32-45`.
- `wgpuQueueWriteTexture` of ≥ 256 KiB goes through reused, still-mapped staging buffers
  (≤ 8 per device, ≤ 64 MiB per guest, dropped after 2 s idle); the module comment names the
  motivating case: "frame-sized uploads (video planes, every frame)". [V]
  `WGPU/src/host/upload.rs:1-41`.

---

## 3. Async model

### 3a. wasmer-gui: "Nothing is called back"

- The guest drains an instance's queue with `wguiInstancePollEvents` (never blocks), or
  blocks in `wguiInstanceWaitEvents(instance, timeout_ns, &reasons)`. `reasons` is a bitmask:
  `Events = 1`, `Woken = 2`, `Interrupted = 4`, `0` = timeout. [V]
  `GUI/include/wasmer/gui.h:1018-1032, 2296-2327`.
- `wguiInstanceWake` ends the current wait or the next one (sticky until taken); the host
  wakes the instance too "when it has other work for the program, such as a WebGPU event".
  [V] `gui.h:2317-2334`, `GUI/src/host/wait.rs:84-93`.
- Long operations are **requests with a guest-chosen `uint64_t tag`** (fullscreen, cursor
  grab, clipboard request/write) that complete as exactly one
  `WGUIRequestCompletedEvent { tag, kind, status }`, also when their window is destroyed
  first (`Cancelled`). A synchronous getter that needs a request first answers
  `WGUIStatus_Pending`. [V] `GUI/include/wasmer/gui.h:178-179, 190-191, 2006-2016, 2378-2396`,
  `GUI/README.md:87-90`.
- "What a platform wants answered on the spot is declared ahead": a polling guest cannot
  `preventDefault` in time, so it states its choices beforehand
  (`wguiWindowSetDefaultActions`, text-input caret rectangle). [V] `GUI/README.md:98-100`,
  `gui.h:2593-2600`.
- Queue discipline: bounded queue (default 1024 records); high-rate state (motion, wheel
  deltas, sizes, redraws) sits in one-element mailboxes and is merged while unread; request
  completions are never lost; on overflow the guest gets `EventsLost { count, classes }`
  followed by records that repair its view. [V] `GUI/docs/architecture.md:45-57`,
  `gui.h:1992-2004`, `GUI/src/ctx.rs:29-31, 43`.
- Pacing is pull: `wguiWindowRequestRedraw` yields one `WindowRedrawRequested` per display
  refresh, none while the window is invisible. [V] `gui.h:2544-2551`,
  `GUI/docs/architecture.md:101-127`.
- Threads: "All functions may be called from any thread." [V] `gui.h:18`. The producer
  (window-system thread) "never takes a lock"; waiters register in a lock-free list and
  park; `notify` bumps an epoch, then unparks. Verified under loom (`make test-loom`). [V]
  `GUI/src/host/wait.rs:1-11, 64-133`, `GUI/Makefile:107-111`.
- Native wait: parks in 50 ms slices; between slices it checks whether the scope was closed
  or the process was killed; after 250 ms it returns `Interrupted` so that signals are not
  starved. [V] `GUI/src/host/instance.rs:17-20`, `GUI/docs/architecture.md:72-88`.
- Signals: WASIX delivers signals only where a program enters the system, so the hooks find
  the runtime's own `sched_yield` among the module's imports and call it on the guest's
  behalf — before `PollEvents` answers (at most every 10 ms) and when `WaitEvents` returns.
  The spec marks such functions `"signals": true`. [V] `GUI/src/host/mod.rs:343-385`,
  `GUI/src/ctx.rs:497-520`, `GUI/codegen/spec.py:254-255`.
- Only two imports are flagged `blocking`: `wguiInstanceWaitEvents` and
  `wguiInstanceCreateWindow`. [V] `GUI/src/abi/imports.gen.rs:16, 21`.

**In the browser.** The gui host is Rust compiled into the SDK's own wasm module, whose one
memory is shared by the page thread and every worker. [V] `GUI/docs/architecture.md:241-247`.

- Input: the page thread's DOM listener calls Rust, the sink writes a record into the
  lock-free queue and wakes the worker where it sleeps: "No message is posted, and the guest
  needs no JSPI to wait." [V] same lines.
- Default (blocking) wait: the worker blocks in `memory.atomic.wait`. One call blocks for at
  most **8 ms** (`BROWSER_PARK_INTERRUPT_AFTER`), then returns `Interrupted`. That bounds one
  call but does not give the worker's event loop a turn: "A program that waits again at once
  keeps the worker", and with it "WebGPU's callbacks, messages, timers". [V]
  `GUI/src/host/instance.rs:30, 198-202`, `GUI/docs/architecture.md:249-255`.
- Optional **suspending wait** (`GuiCtxBuilder::suspending_waits(true)`): the import is
  replaced by an async host function; the guest suspends through JSPI on
  `Atomics.waitAsync` over the instance's epoch word; `Atomics.notify` from any thread ends
  it. Requirements: JSPI (`WebAssembly.Suspending` + `promising`), `Atomics.waitAsync`, a
  `SharedArrayBuffer` memory, and the embedder entering the guest with
  `Function::call_async` — "a guest entered synchronously traps at its first wait". Sleeps
  under 1 ms still park. A `setTimeout(ms + 4)` guard exists because a `waitAsync` that never
  settles "has been seen to happen". [V] `GUI/src/host/web_wait.rs:1-40, 58-102, 140-155,
  228-236`, `GUI/src/ctx.rs:172-205`.
- The other direction (guest → page) does post a message, "a single empty one": the worker
  queues a `ViewCommand` in shared memory and posts `{type:'wasmer-gui', scope}`; the page
  drains the queue. [V] `GUI/docs/architecture.md:262-265`, `GUI/src/web.rs:112-130`.
- The page thread may not block: "a futex wait there traps, and takes the embedder down".
  So in the wasm32 build every shared lock is a try-lock spin and is never held across a
  wait. [V] `GUI/docs/architecture.md:267-272`, `GUI/src/host/mod.rs:62-75`.

### 3b. wasmer-webgpu: callbacks and futures, but still "the host never calls into the guest"

- The stated single design rule: "**The host never calls into the guest.**" Callbacks,
  future bookkeeping, returned-string allocation and mapped ranges live in a guest static
  library, `libwebgpu.a` (172 generated one-line forwarders + a hand-written shim for the 31
  functions that cannot be forwarded). [V] `WGPU/docs/architecture.md:19-28, 44-60`.
- Flow: the shim assigns the future id and records the user callback, then calls a special
  import (`wasmer_wgpu_instance_request_adapter(instance, options, future)` etc.). On
  completion the host queues a record
  `{u64 future; u32 kind; u32 status; u32 handle; u32 aux; u32 message_len; u32 extra_len; message[] pad 8; extra[] pad 8}`
  (32-byte header). The shim collects records with `wasmer_wgpu_poll(buf, cap)` or as the
  result of `wasmer_wgpu_wait`, and invokes the callback at the point its callback mode
  allows. [V] `WGPU/docs/architecture.md:117-143`, `WGPU/src/native/events.rs:16-31`,
  `WGPU/spec/abi.json:42-95`.
- Waiting is futex-style: `epoch = wasmer_wgpu_epoch()`, look at what is already collected,
  then `wasmer_wgpu_wait(futures, count, timeout_ns, epoch, buf, cap)`, which returns at once
  if the epoch moved. That closes the race where another guest thread collects the record.
  [V] `WGPU/docs/architecture.md:145-153`, `WGPU/spec/abi.json:82-90`.
- Native: `wait` blocks on a condition variable "in slices so that termination is noticed".
  [V] `WGPU/docs/architecture.md:155-156`.
- Browser: results arrive only through the worker's event loop, so `wasmer_wgpu_wait`,
  `wasmer_wgpu_yield`, `wgpuSurfacePresent` and `wgpuInstanceCreateSurface` return promises
  and the runtime suspends the guest with **JSPI**; they are the imports flagged
  `"suspending"` in `abi.json`. "Nothing completes (not even an uncaptured error) until the
  guest suspends". [V] `WGPU/docs/architecture.md:156-162`, `WGPU/spec/abi.json:89, 94,
  135-139`, `WGPU/js/webgpu_host.js:24-30`, `WGPU/src/web/mod.rs:174-210, 321-326`.
  - Without JSPI: `wasmer_wgpu_wait` answers `INT32_MIN` ("this host cannot block"), the
    `TimedWaitAny` instance feature is not offered, and present does not pace. [V]
    `WGPU/js/webgpu_host.js:74-75, 1351-1357, 2645-2651, 2949-2951`. The JS SDK refuses the
    `webgpu` option outright when the engine lacks JSPI. [V] `WGPU/README.md:99-101`,
    `SDK/js/src/index.ts:917-927`.
  - `wgpuInstanceProcessEvents` and a zero-timeout wait yield one event-loop turn when work
    is outstanding (a `MessageChannel` macrotask, "not a timer: timers are clamped"). [V]
    `WGPU/docs/architecture.md:160-162`, `WGPU/js/webgpu_host.js:769-795`.
  - `wgpuSurfacePresent` suspends until the worker's next `requestAnimationFrame`. [V]
    `WGPU/js/webgpu_host.js:2641-2651, 797-808`.
  - Kill: "nothing can interrupt a worker from outside", so the kill flag (an `AtomicBool`
    in the SDK's shared memory) is polled every 50 ms while a guest is suspended. [V]
    `WGPU/docs/architecture.md:276-277`, `WGPU/js/webgpu_host.js:81, 730-743`,
    `WGPU/src/web/mod.rs:239-243`.

### 3c. How the two models meet

- A guest with a window and a GPU waits in one place (`wguiInstanceWaitEvents`). webgpu
  therefore exposes `WebGpuCtxBuilder::event_waker(Arc<dyn Fn()>)`, and gui exposes
  `GuiCtx::event_waker()`, which wakes every instance of the context; the embedder plugs one
  into the other and the gui wait returns `WGUIWaitReasons_Woken`. The waker "must only
  signal": no calls into WebGPU, the store or the guest. [V] `WGPU/src/ctx.rs:103-123`,
  `GUI/src/ctx.rs:279-303`, `GUI/README.md:207-213`.
- In a browser this only works when the gui wait *suspends*: a WebGPU promise settles in the
  guest's own worker, which a parked guest is blocking. [V] `GUI/src/ctx.rs:293-295`,
  `WGPU/src/ctx.rs:114-119`.

### 3d. wasmer-napi: the host does call back (do not copy)

- N-API callbacks are guest function-table indices; the host invokes them re-entrantly
  through `__indirect_function_table`. [V] `NAPI/src/guest/callback.rs:63-76`,
  `NAPI/src/ctx.rs:437-445`. The wire structs carry them as `uint32_t ..._callback`. [V]
  `NAPI/include/unofficial_napi_wasm32_abi.h:29-38`.
- The JS-hosted backend needs JSPI for promise-aware entry points
  (`host_js_capabilities().jspi`). [V] `NAPI/src/lib.rs:33-57`.
- Both later siblings state the opposite as their first rule. [V]
  `WGPU/docs/architecture.md:21`, `GUI/include/wasmer/gui.h:9`.

---

## 4. Codegen pipeline and test strategy

### Codegen

- One JSON spec, a Python generator, generated files **checked in** ("building the crate or
  a guest never needs Python"), and `python3 codegen/gen.py --check` in CI to catch stale
  files. [V] `GUI/codegen/gen.py:1-9, 41-60`, `WGPU/codegen/gen.py:1-9`.
- gui: `spec/gui.json` "in the schema `webgpu.h` is described in" (webgpu-headers'
  `webgpu.json`: `constants`, `enums`, `bitflags`, `structs`, `objects` with `methods`,
  `functions`) plus `event_header`, `event_records`, `event_classes`, `events`, and top-level
  `name`, `import_module`, `version {major, minor}`, `doc`. Per-function extras: `blocking`,
  `signals`, `stub_result`. [V] `GUI/spec/gui.json:1-12`, `GUI/docs/architecture.md:15-28`,
  `GUI/codegen/spec.py:247-256`.
- gui outputs (12 files): `include/wasmer/gui.h`, `include/wasmer/gui_names.h` (value → name
  strings), `guest/tests/{abi_check,header_use,link_all}.gen.c`,
  `src/abi/{enums,structs,events,api,imports}.gen.rs`, `js/gui_abi.gen.js`,
  `sys/src/bindings.gen.rs` (crate `wasmer-gui-sys`, the header for Rust guests). [V]
  `GUI/codegen/gen.py:24-38`.
- `api.gen.rs` is one Rust trait per object (`GlobalApi`, `InstanceApi`, `WindowApi`, ...)
  with arguments already decoded; "A missing method is a compile error, which is what keeps
  the host complete." [V] `GUI/src/abi/api.gen.rs:12-25`.
- webgpu: the upstream `spec/webgpu.json` is pinned and unmodified; `spec/abi.json` holds the
  hand-written facts (shim-only functions, special imports with their wasm signatures,
  suspending imports, event kinds, the extension struct). Outputs include the guest
  forwarders, the proc table, and for the Dawn host an FFI layer plus a C layout check
  compiled against the Dawn being linked. [V] `WGPU/spec/abi.json:1-3`,
  `WGPU/codegen/gen.py:23-43`, `WGPU/docs/dawn.md:44-61`.
- The JS side consumes generated offset/enum tables (`gui_abi.gen.js`,
  `webgpu_abi.gen.js`); the Rust web glue imports `IMPORT_MODULE` from that file both to make
  wasm-bindgen ship it and to assert that both halves came from the same spec. [V]
  `GUI/src/web.rs:103-110`, `WGPU/src/web/mod.rs:42-49, 220-226`.
- In the browser build gui registers **one** dynamically typed function for all imports and
  dispatches by index, "since every import of a guest would otherwise bring a typed wrapper
  of its own into the SDK's module"; the crate is built for size there. [V]
  `GUI/docs/architecture.md:274-277`, `GUI/src/abi/api.gen.rs:554-577`.

### Tests

| Layer | What | Where |
|---|---|---|
| Header vs C compiler | `abi_check.gen.c`: `_Static_assert` on every size, alignment, offset, value [V] `GUI/guest/tests/abi_check.gen.c:1-30` | `make check-header` |
| Header as a language citizen | `header_use.gen.c` compiled as C99 and C11 `-pedantic`, C++11 and C++17 [V] `GUI/Makefile` (`check-header`) | same |
| Every import links | `link_all.gen.c` calls every function; a WAT module importing the entire ABI must instantiate [V] `GUI/src/ctx.rs:643-671` | `make test` |
| Conformance programs | `tests/manifest.json` lists runs (program, args, script); expected stdout is `tests/expected/<name>.txt` (gui; `WGUI_BLESS=1` rewrites) or inline in the manifest (webgpu). "The same binaries run on both hosts" [V] `GUI/tests/manifest.json:1-25`, `WGPU/README.md:192-194` | `tests/manifest_tests.rs` |
| Coverage gate | webgpu: the native run fails if any function of the header is used by no program ("203 of 203") [V] `WGPU/README.md:105-106, 193-194`, `WGPU/tests/manifest_tests.rs:147` | |
| Hostile guest | `tests/abi_sweep.rs`: every import with null/wild pointers, wrong-kind handles, all bits set; allowed outcomes are a status or an out-of-bounds trap, never a panic, and never `Unimplemented` for a function that exists [V] `GUI/tests/abi_sweep.rs:1-5`, `WGPU/docs/architecture.md:202-204` | |
| Guest scenarios | `newer.c` (newer header on older host), `misuse.c`, `threads.c`, `killed.c`, `signals.c`; webgpu `budget.c`, `killed.c`, `wait_forever.c`, `submit_and_exit.c` [V] directory listings | |
| Headless host | gui `HeadlessSystem` + JSON scripts that feed input "one step at a time, each when the guest has dealt with the one before", which makes transcripts repeatable; webgpu `Headless` surface + `FrameSink`/`CaptureFrames` [V] `GUI/docs/architecture.md:94-99`, `WGPU/src/surface.rs:105-200` | |
| Embedder tests | limits, kill switch, policy denial [V] `tests/embedder_tests.rs` in both | |
| Concurrency | loom model of the wait/wake handshake [V] `GUI/Makefile` (`test-loom`) | |
| Real backends | `make test-windows` (real windows, xvfb in CI), `make test-gpu`, `make test-dawn`; software adapter via `WEBGPU_TEST_FALLBACK_ADAPTER=1` [V] `GUI/Makefile`, `WGPU/README.md:186-197` | |
| Browser | Playwright driving the **installed** Chrome (`channel: 'chrome'`, nothing downloaded), served with COOP/COEP; webgpu runs the same manifest programs in a dedicated worker with a WASIX stub, plus `abi_sweep`, `host_tests` (imports called by hand with a spy), `embedder_*`, and `runtime_hooks` (the Rust web backend built with wasm-bindgen). gui tests the page half against a recording "core". [V] `WGPU/tests/browser/README.md:1-12, 44-55, 86-122`, `GUI/tests/browser/README.md:1-21` | |
| JSPI path | gui `tests/web_wait.rs` built for wasm32 with shared memory (nightly + `build-std`), run by `wasm-bindgen-test-runner` in Node 26 [V] `GUI/README.md:256-261`, `GUI/Makefile` (`test-web-wait`) | |
| Real consumers | SDL3's own test suite, Dear ImGui's SDL3 example, winit's `window` example, all unchanged [V] `GUI/README.md:64-72` | `integrations/` |
| End to end | "The whole path, from a key press to a guest reading it in a worker, is tested in the Wasmer SDK (`js/tests/browser-gui.test.mjs`)" [V] `GUI/tests/browser/README.md:18-21` | SDK repo |
| Manual | `docs/manual-checks.md` lists what a person must check [V] `GUI/README.md:74-76` | |

CI (gui): ubuntu-24.04 for check; an OS matrix for the headless host; Linux with a virtual
display and software Vulkan for real windows and WebGPU; SDL3/winit jobs; macOS-15 compile
only. [V] `GUI/.github/workflows/ci.yml:32-182`.

Stated coverage limits: native windows "have been run on macOS"; "Linux and Windows are
built and tested by CI only"; browser host tested in Chrome only, "Firefox and Safari have
not been tried". [V] `GUI/README.md:74-78`. webgpu browser checks were made with Chrome 154
on macOS 27; JSPI needs Chrome 137+. [V] `WGPU/tests/browser/README.md:52-63`.

---

## 5. Wiring into the SDKs, permissions, budgets, kill

### Rust SDK

- `SandboxBuilder::webgpu(ctx: wasmer_webgpu::WebGpuCtx)` and
  `SandboxBuilder::gui(ctx: wasmer_gui::GuiCtx)`; both "Disabled by default: without it, a
  guest ... fails to start because its imports are missing." [V]
  `SDK/rust/src/sandbox.rs:208-236`.
- Cargo features: `webgpu`, `gui`, `gui-window`, `gui-webgpu`, `napi-v8` natively;
  `js-webgpu`, `js-gui`, `js-napi` for the browser build. [V] `SDK/rust/Cargo.toml:17-69`.
- Wiring is `OverriddenRuntime::new(runtime).with_instantiation_hook(...)`:
  - webgpu: once per sandbox with `webgpu.runtime_hooks()`. [V] `SDK/rust/src/sandbox.rs:311-316`.
  - gui: **per command**, with a fresh `GuiScope` (`ctx.scope()` → `scope.hooks()`), attached
    to the process control so that killing the command closes the scope. [V]
    `SDK/rust/src/command.rs:300-320, 458`.
  - napi: always on, with `NapiCtx::default()`. [V] `SDK/rust/src/sandbox.rs:627-634`.
- `wasmer_sdk::gui::run_main(|windows| async { ... })` exists because a window system wants
  the process's main thread; the embedder's async main runs on another thread. [V]
  `SDK/rust/src/gui.rs:13-66`.

### JS SDK

- `wasmer.sandboxes.create({ packages, webgpu: { canvas }, gui })`. [V]
  `WGPU/README.md:82-91`, `SDK/js/src/index.ts:155-161, 637-638`.
- The wasm-bindgen core exposes `SandboxBuilderCore.webgpu(options)` (limits,
  `forceFallbackAdapter`, `canvasScope`) and `.gui(settings, page)` (permissions, limits,
  and the JS functions that find canvases). [V] `SDK/js/bindgen/src/lib.rs:339-385`,
  `SDK/js/bindgen/src/gui.rs:15-30, 88-135`.
- JS-facing options are plain data validated in Rust (`gui.permissions.clipboardRead`:
  `"deny" | "on-paste" | "allow"`; `gui.limits.maxWindows`; `webgpu.limits.maxGpuMemoryBytes`).
  [V] `SDK/js/bindgen/src/gui.rs:98-131`, `SDK/js/bindgen/src/lib.rs:345-366`.

### Wasmer CLI

- Each repo ships `integrations/wasmer-cli.patch` against a pinned Wasmer commit
  (`0df5d2ee6c6`, 7.4.2). The repo is a submodule under `lib/<name>`, excluded from the
  workspace; the patch adds an optional dependency, features (`webgpu`/`webgpu-window`,
  `gui`/`gui-window`), and a flag (`--experimental-webgpu`, `--experimental-gui`). A module
  that imports the namespace without the flag is refused with a message naming the flag. The
  gui patch applies on top of the webgpu one. [V] `WGPU/integrations/README.md:6-41`,
  `GUI/integrations/README.md:15-66`.

### Permissions and limits

| | Policy | Limits (defaults) | Usage snapshot |
|---|---|---|---|
| gui | `GuiPolicy`: 13 bools + `ClipboardRead {Deny, OnPaste, Allow}`; default grants most things but `raw_input_unfocused = false` and clipboard read `OnPaste` [V] `GUI/src/ctx.rs:50-116` | `GuiLimits`: instances 16, windows 64, cursors 256, pending events 1024, frame bytes 128 MiB [V] `GUI/src/ctx.rs:20-48` | `GuiCtx::usage()` [V] `ctx.rs:344-359` |
| webgpu | `force_fallback_adapter`, `renderer_mapped_draw_buffers` (Dawn only), `SurfaceProvider`, `canvas_scope` [V] `WGPU/src/ctx.rs:58-137` | `WebGpuLimits { max_devices, max_objects, max_pending_events, max_gpu_memory_bytes }`, all `None` by default; pending events default 4096 [V] `WGPU/src/ctx.rs:16-30`, `WGPU/src/native/mod.rs:26` | `WebGpuCtx::usage()` (processes, devices, objects, GPU bytes) [V] `ctx.rs:219-221` |
| napi | — | `NapiLimits { max_sessions, max_envs, total_memory_bytes, max_total_external_memory, max_total_heap_bytes (deprecated alias) }`; a shared `ResourceBudget` accountant [V] `NAPI/src/ctx.rs:16-33` | `budget()` |

How a refusal reaches the guest:

- gui: `WGUIStatus_Denied` ("The user, a permission or the embedder's policy said no"),
  `WGUIStatus_LimitExceeded`, and the feature disappears from `wguiHasFeature`. [V]
  `GUI/include/wasmer/gui.h:180-183`.
- webgpu: a limit "fails the way running out of that resource does (a null object, an
  out-of-memory error)". Three failure kinds "do not blur": misuse → validation error; wild
  pointer → trap; embedder limit → resource exhaustion. [V] `WGPU/docs/architecture.md:194-200`.
- Diagnostics for the embedder go to stderr behind `WASMER_GUI_LOG=1` /
  `WASMER_WEBGPU_LOG=1`; "Guests learn about their mistakes from the statuses they get, not
  from this." [V] `GUI/src/host/mod.rs:77-90`, `WGPU/src/native/mod.rs:58-69`.

### When a guest is killed

- A `GuiScope` is "the unit an embedder stops as one"; closing it destroys everything in the
  table, wakes waiters, and makes every later import of that scope **trap** with
  "the program was stopped". [V] `GUI/src/ctx.rs:320-332`, `GUI/src/host/mod.rs:190-207,
  430-440`, test `GUI/src/ctx.rs:870-891`.
- Kill detection without cooperation: "WASIX disables the atomics of a killed process's
  memory"; a zero-duration `wait` on an address nobody notifies returns `AtomicsDisabled`.
  Both crates probe it. [V] `GUI/src/host/mod.rs:329-341`, `WGPU/src/native/mod.rs:169-181`.
- Every wait sleeps in slices and checks the scope/kill flag between them. [V]
  `GUI/docs/architecture.md:85-88`.
- Guest state is tied to the wasm instance: "an instance is destroyed with the wasm instance
  that created it". [V] `GUI/docs/architecture.md:89-90`, `GUI/src/env.rs:44-54`.
- webgpu `terminate_all()`: "Wakes every guest thread blocked in a WebGPU wait and destroys
  every device, so killing an instance never has to wait for the GPU. Sticky". [V]
  `WGPU/src/ctx.rs:264-267`. In the browser the kill flag is polled (§3b).
- Pending gui requests complete as `Cancelled` when their target is destroyed. [V]
  `GUI/include/wasmer/gui.h:2285-2288`.
- CLI: a user closing a window is a request to the guest; a guest that does not read it
  within two seconds is taken to be stuck and the run ends. [V] `GUI/integrations/README.md:48-52`.
- Apple detail worth inheriting: every import runs inside an Objective-C autorelease pool,
  because embedder threads keep none and Metal's autoreleased objects otherwise live until
  the thread exits. [V] `WGPU/src/native/mod.rs:28-41`.

---

## 6. Cross-API object passing, and what webgpu has for external images

### What exists: one string

- The only object reference that crosses between two sibling APIs is a **UTF-8 name**:
  `wguiWindowGetSurfaceSelector(window, buffer, capacity, &length)` →
  `WGPUWasixSurfaceSourceCanvas.selector`, chained into `WGPUSurfaceDescriptor`. [V]
  `GUI/include/wasmer/gui.h:2467-2476`, `WGPU/include/webgpu/webgpu_wasix.h:20-37`.
- No handle of one API is accepted by the other. The two handle tables are separate, encoded
  differently (20/12 vs 24/8 bits) and scoped differently (per `GuiScope` vs per process
  memory). [V] §2 table.
- The name is a capability: host-made selectors are `"wgui:"` + 128 unguessable bits, "so
  that only who was given a window's selector can draw on the window"; a window that adopted
  a named embedder target keeps that name. [V] `GUI/src/system.rs:347-363`,
  `GUI/js/gui_page.js:353, 1609-1614`.
- Native resolution: webgpu defines
  `trait SurfaceProvider { fn open(&self, selector: &str) -> Option<SurfaceTarget> }` with
  `SurfaceTarget::{Window(Arc<dyn WindowTarget>), Headless(Arc<dyn FrameSink>)}`; gui (cargo
  feature `webgpu`, which depends on the `wasmer-webgpu` crate) implements providers that
  know its windows, with a fallback for foreign selectors:
  `WebGpuCtx::builder().surface_provider(windows.surfaces(None))`. `WindowTarget` has
  `run_on_owner_thread`, `pre_present`, `wait_presentable` hooks for window-thread rules.
  [V] `WGPU/src/surface.rs:13-61`, `GUI/src/surface.rs:1-73`, `GUI/README.md:148-161`,
  `GUI/Cargo.toml:36-38`.
- Browser resolution: gui's page half calls the embedder's `alias(selector, canvas)` so that
  "WebGPU finds the canvas by the same name"; the webgpu host in the worker calls
  `globalThis.__wasmerWebGpuGetCanvas(selector, scope)`; the SDK asks the owner thread over a
  private `MessagePort` and either transfers an `OffscreenCanvas` to the worker or keeps an
  `HTMLCanvasElement` on the page and receives each frame as an `ImageBitmap`. [V]
  `GUI/js/gui_page.js:353-361`, `WGPU/src/web/mod.rs:51-60`, `SDK/js/src/webgpu-canvas.ts:1-15`.
- The dependency direction is gui → webgpu (optional feature); the APIs themselves stay
  independent: "The two flags are independent, as the two APIs are". [V]
  `GUI/integrations/README.md:54-55`.
- The second cross-API link is the wake bridge of §3c — also embedder-wired, not guest-visible.

### What webgpu has for external images / textures today

Searched both repos for `external`, `copyExternalImage`, `importExternal`, `SharedTexture`,
`IOSurface`, `VideoFrame`, `ImageBitmap`.

1. **`WGPUExternalTexture` cannot be created.** `webgpu.h` declares the type "but offers no
   way to make one"; the native host's table has an uncreatable `ExternalTexture(())`; a
   bind-group layout or entry that chains an external-texture binding is a validation error
   ("external texture bindings are not supported"). README: "External textures are the
   exception: neither host provides them yet." [V] `WGPU/tests/programs/labels_refs.c:229-234`,
   `WGPU/src/host/table.rs:20, 90`, `WGPU/src/host/bind.rs:88-89, 171-174`,
   `WGPU/README.md:222-226, 233`.
2. **Browser only, embedder-side: `host.copyExternalImage(handle, source, options)`.** It is
   a method of the JS host object, *not* a guest import. It wraps
   `GPUQueue.copyExternalImageToTexture`, accepts any `GPUCopyExternalImageSource` ("an
   `ImageBitmap`, a canvas, a `VideoFrame`..."), options `origin`, `size`, `flipY`,
   `premultipliedAlpha`, `colorSpace`; the destination is a guest texture *handle* that needs
   `CopyDst | RenderAttachment`; it runs under error scopes of its own and returns a promise
   of a boolean. The embedder gets the host object through
   `globalThis.__wasmerWebGpuHostCreated(host, scope)`, called in the guest's worker once the
   instance's memory is bound. [V] `WGPU/js/webgpu_host.js:3169-3222`,
   `WGPU/src/web/mod.rs:62-69, 334-358`, `WGPU/docs/architecture.md:279-286`, tests
   `WGPU/tests/browser/host_tests.js:434-488`.
   - Consequence: the guest must tell the embedder its texture handle through some side
     channel of its own, and the embedder's JS must live in the same worker as the guest's
     GPU device. Nauta does exactly this today for canvas frames. [V]
     `NAUTA/tools/wasix/browser-page/worker-host.js:325-343, 428-433`.
3. **Native: nothing.** No `importExternal*`, no `SharedTextureMemory`, no `IOSurface`
   import, no `VideoFrame`. The only `IOSurface` hit is a framework link line for the Dawn
   build. [V] `WGPU/build.rs:66-76` and the grep itself. The crate exposes no public Rust API
   through which another crate could reach the `wgpu::Texture` (or Dawn `WGPUTexture`) behind
   a guest handle: `mod host` and `mod native` are private, the table is `pub(crate)`, and the
   public surface is `abi`, `surface`, `window`, `cli` and the `ctx` types. [V]
   `WGPU/src/lib.rs:26-52`.
4. **The CPU path that exists**: `wgpuQueueWriteTexture`, with the staging-buffer fast path
   of §2 for frame-sized uploads. [V] `WGPU/src/host/upload.rs:1-41`.
5. Two native backends would each need their own import path: wgpu 29 (default; "Not wgpu 30
   yet") and Dawn (`dawn` feature, one Dawn instance per guest process, implicit device
   synchronization). [V] `WGPU/Cargo.toml:49-59`, `WGPU/docs/dawn.md:94-96`. Whether wgpu 29's
   hal escape hatches or Dawn's shared-texture-memory API are usable from this host was not
   checked. [I]
6. Colour: a window surface "presents in sRGB with standard tone mapping"; a headless target
   is told the configured `FrameColorSpace {Srgb, DisplayP3}` and
   `FrameToneMapping {Standard, Extended}`. [V] `WGPU/README.md:235-236`,
   `WGPU/src/surface.rs:71-89`.

---

## 7. Browser host threading

- **Guest**: runs in a Web Worker; the page must be cross-origin isolated (COOP
  `same-origin`, COEP `require-corp`) because guests use a shared memory. [V]
  `WGPU/README.md:93`, `WGPU/tests/browser/README.md:78-84`.
- **SDK module**: the embedder is itself WebAssembly "with one memory shared by the page's
  thread and every worker a guest runs in". [V] `GUI/docs/architecture.md:241-243`.
- **GPU device owner (webgpu)**: the guest's own worker. The host is pure JavaScript created
  per guest instance in that worker; "GPU objects belong to the worker that created them, so
  each guest thread has its own host and handles do not cross threads". Synchronous imports
  go wasm → JS → `navigator.gpu` "with no Rust in between"; only suspending imports pass
  through Wasmer's async host functions. [V] `WGPU/docs/architecture.md:260-277`,
  `WGPU/src/web/mod.rs:1-17`.
- **Page main thread (webgpu)**: owns canvases only. It answers canvas requests over a
  `MessagePort` (transfer an `OffscreenCanvas`, or receive `ImageBitmap` frames for an
  `HTMLCanvasElement`). Presenting is paced by `requestAnimationFrame` *in the worker*. [V]
  `SDK/js/src/webgpu-canvas.ts:1-15`, `WGPU/js/webgpu_host.js:799-809`.
- **gui**: two halves of one Rust crate inside the SDK module — `web.rs` + `gui_page.js` on
  the page thread ("Everything here runs on the thread `open` was called on, which has to be
  the one that owns the page's canvases. That thread may not wait"), `views.rs` on the
  guests' workers. `gui_page.js` "is everything that touches the DOM"; it passes "numbers and
  strings only" to a `core`. [V] `GUI/src/web.rs:1-13`, `GUI/js/gui_page.js:1-14`.
- **No shared GPU worker in any sibling.** [V] (absence; the architecture docs name only the
  guest worker and the page.) Nauta carries its own experimental one outside the siblings:
  `shared-gpu-owner.js` / `shared-gpu-client.js` run the numeric WebGPU ABI in a separate GPU
  Worker fed by a `SharedArrayBuffer` command queue with `Atomics.waitAsync` ("Every WebGPU
  object stays in the GPU Worker. Only numeric ABI arguments and the guest's shared memory
  cross this channel"); it is enabled by `compositor=1` / `sharedgpu=1`. [V]
  `NAUTA/tools/wasix/browser-page/shared-gpu-client.js:1-3`,
  `NAUTA/tools/wasix/browser-page/shared-gpu-owner.js:1-5`,
  `NAUTA/tools/wasix/browser-page/worker-host.js:428-436`.
- **How a JS host exchanges data with a blocked guest** — four mechanisms, in the order the
  siblings prefer them:
  1. Shared memory + `Atomics.notify`: the producer writes into the SDK's shared memory and
     wakes the worker. Works while the guest is blocked in `Atomics.wait`; no message, no
     JSPI. Only available to hosts written in Rust inside the SDK module (gui). [V]
     `GUI/docs/architecture.md:243-247`.
  2. JSPI suspension on a promise: the only way for browser APIs that deliver through the
     worker's event loop (WebGPU; by the same logic any promise- or callback-based Web API in
     that worker). [V] `WGPU/docs/architecture.md:156-159`.
  3. JSPI + `Atomics.waitAsync` on a shared counter: both at once — the worker's event loop
     runs and cross-thread notifications still arrive without a message (gui's suspending
     wait). [V] `GUI/src/host/web_wait.rs:1-13`.
  4. Polling a shared flag on a timer while suspended (kill switch). [V]
     `WGPU/js/webgpu_host.js:730-743`.
- A blocked worker cannot be handed anything by `postMessage`; a bounded park (8 ms) only
  bounds latency for mechanism 1 and does not help mechanism 2. [V]
  `GUI/docs/architecture.md:249-255`.
- Chrome-specific hazards the hosts already work around: a GPU queue freed inside its own
  submit answer deadlocks the thread in Chrome 154 when a worker is reused, so the host keeps
  queues reachable until `onSubmittedWorkDone`; Chrome batches device calls until one needs
  an answer, so the host flushes with an empty error scope. [V]
  `WGPU/docs/architecture.md:288-296`, `WGPU/js/webgpu_host.js:745-767`.
- For media specifically [I, not checked here — another report should verify]: WebCodecs
  decoders deliver output through callbacks on the event loop of the thread that created
  them, so in a guest's worker they fall under mechanism 2 (or 3), exactly like WebGPU.

---

## 8. What the siblings say they got wrong, lack, or are holding open

1. **gui 0.x layout freedom.** "Before 1.0 a minor version may lay structs out anew: a host
   refuses an instance for a program built against another one"; and "hosts of 0.1 only
   compared the major version" — an admitted early mistake, fixed in 0.2. [V]
   `GUI/include/wasmer/gui.h:15-16, 54-58`.
2. **gui was "held open"** until SDL3 and winit ran on it; only then was `wasmer_gui_v0`
   declared grow-only. [V] `GUI/README.md:80-83`.
3. **Reserved, unimplemented features** in gui: clipboard data other than text, primary
   selection, gestures, keyboard layout map, text surrounding the caret, drag and drop,
   **an event fd** ("a file descriptor that becomes readable when events are queued"),
   gamepads. [V] `GUI/include/wasmer/gui.h:254-271`.
4. **No way for a guest to say why it asks for a redraw**: the eager-redraw heuristic may
   answer some guests at once "until a guest can say why it asks". [V]
   `GUI/docs/architecture.md:113-115`.
5. **Blocking waits starve the worker** in a browser; the fix (suspending waits) is opt-in,
   needs JSPI + `call_async`, and "a guest entered synchronously traps at its first wait".
   [V] `GUI/README.md:197-205`.
6. **webgpu external textures**: "neither host provides them yet". [V] `WGPU/README.md:224-226`.
7. **webgpu in a browser**: GPU objects cannot be shared across a guest's threads; JSPI is
   mandatory; released objects wait for the garbage collector unless `Destroy` was called.
   [V] `WGPU/docs/architecture.md:269-277`.
8. **wgpu gaps** natively (no SPIR-V on purpose, no `Snorm10_10_10_2`, no compatibility mode,
   labels after creation go nowhere, sRGB-only window presentation), which is why a second
   native host on Dawn exists; "wgpu stays the default". [V] `WGPU/README.md:228-246`,
   `WGPU/docs/dawn.md:7-25`.
9. **webgpu's strict import policy** means a guest using any addition cannot start on an
   older host. [V] `WGPU/docs/architecture.md:303-307`. gui chose the opposite.
10. **"Window input ... is outside `webgpu.h` and not provided"** — the gap gui was created
    to fill, as a separate API rather than an extension. [V] `WGPU/README.md:248`.
11. **Version pin friction**: "Not wgpu 30 yet: it requires js-sys 0.3.104 ... The Wasmer SDK
    shares its lockfile with this crate and pins wasm-bindgen 0.2.126." [V]
    `WGPU/Cargo.toml:49-51`. A new crate's native dependencies must coexist in that lockfile.
12. **wasix-libc's default signal actions** end a program silently (status 27) until it has
    called `sigaction` once; guests must install a SIGINT handler. [V]
    `GUI/docs/architecture.md:76-83`.
13. **Platform coverage**: macOS run by hand, Linux/Windows by CI only, Chrome only. [V]
    `GUI/README.md:74-78`.
14. **napi**: `max_total_heap_bytes` is a "deprecated alias"; snapshots are a "proposal for
    review. Nothing here is implemented yet"; an unversioned main module forces version
    inference from import names. [V] `NAPI/src/ctx.rs:28-33`, `NAPI/docs/snapshots.md:3`,
    `NAPI/src/ctx.rs:236-249`.

---

## Implications for the wasmer-media design

Each item names the findings it follows from.

1. **Name and version exactly like gui.** Import module `wasmer_media_v0`, prefix
   `wasmer_media_v`; header `<wasmer/media.h>` with `WMEDIA_IMPORT(name)`; no guest library;
   `WMEDIA_ABI_VERSION = major << 16 | minor` carried in the instance descriptor's INIT
   macro; `wmediaGetVersion()`. Decide now whether 0.x minors may re-lay structs (gui's
   rule) and say so in the header prologue. (§1)
2. **Adopt gui's status convention verbatim**: `Unimplemented = 0`, `Success = 1`, then
   `Error, Unsupported, InvalidArgument, InvalidHandle, BufferTooSmall, Pending, Denied,
   LimitExceeded, NotFound, Busy, Lost, Cancelled`. Every function returns a status or
   `void`; unknown imports in `v0` are stubbed to zero; the generator rejects any other
   return type unless marked `stub_result: exception`. Media will grow for years (codecs,
   EME, capture), so the lenient policy of gui, not the strict one of webgpu, is the right
   default. (§1)
3. **Do not copy WebCodecs' callbacks; copy its state machine.** `output`/`error` callbacks
   and promise-returning `flush()`/`isConfigSupported()` become (a) event records in the
   instance queue (`FrameOutput`, `ChunkOutput`, `Dequeue`, `Error`, `NeedKey`...) and (b)
   requests with a guest-chosen `uint64_t tag` completing as exactly one `RequestCompleted`
   record. Records follow gui's wire rules: 8-byte aligned, self-sized, fixed-width, no
   implicit padding, strings as `{offset, length}`. Decoded frames must be **handles in
   records, never pixels in records** (8 KiB record cap). (§2, §3a)
4. **One wait point per program.** A browser engine guest already sleeps in
   `wguiInstanceWaitEvents`. wasmer-media needs `MediaCtxBuilder::event_waker(...)` like
   webgpu's, so the embedder can route "media event ready" into `GuiCtx::event_waker()`; and
   its own `wmediaInstanceWaitEvents`/`Wake` for guests without a window. Consider being the
   first sibling to implement gui's reserved `EventFd` idea so that one `poll()` covers
   sockets, gui and media. (§3c, §8.3)
5. **Hot per-frame state belongs in mailboxes, not the queue**: decode-queue size, playback
   position, buffered ranges, "new frame available" should coalesce while unread, with an
   `EventsLost` recovery rule. A decoder that outputs faster than the guest reads must not
   bury it. Conversely the *frames themselves* are a bounded resource and need explicit
   back-pressure (WebCodecs' `decodeQueueSize`), not coalescing. (§3a)
6. **Handles**: `uint32_t` typed, generation-tagged, 0 = null, table per scope/process,
   everything owned by a `WMEDIAInstance` and destroyed with it and with the wasm instance.
   Frames need an explicit `wmediaVideoFrameClose` (WebCodecs' `close()`), counted against a
   byte and count budget, because a leaked hardware frame pins decoder pool memory.
   Reference counting should be avoided (gui has none); a `Clone` call that makes a second
   handle is enough. (§2)
7. **Compressed input is cheap to copy; decoded output is not.** Follow the house rule that
   the host only copies from/to guest memory for *encoded* chunks (hundreds of KiB per
   frame at most) and for audio PCM. For decoded video, a copy into guest memory followed by
   `wgpuQueueWriteTexture` is three copies of a 4K frame per display frame (~12 MiB for NV12
   2160p) [I: arithmetic]; it should exist only as the fallback path
   (`wmediaVideoFrameCopyTo(frame, layout, buffer, capacity, &size)` with `BufferTooSmall`).
   (§2 "Bulk data")
8. **Video-frame → WebGPU needs new work in wasmer-webgpu; nothing reusable exists
   natively.** Today the only bridge is browser-only and embedder-side
   (`copyExternalImage`). The design must add, in wasmer-webgpu, a way to bring a media frame
   into a guest texture. Following the selector precedent, the lowest-coupling form is a
   chained struct in the webgpu header's WASIX vendor range (`0x0007....`), e.g.
   `WGPUWasixExternalImageSource { chain; WGPUStringView name; }` or an import
   `wgpuWasixQueueCopyExternalImageToTexture(queue, name, nameLength, destination, size)`,
   where `name` is an unguessable capability string that
   `wmediaVideoFrameGetTextureSource(frame, buffer, capacity, &length)` hands out. This keeps
   the two handle tables separate, matches `wguiWindowGetSurfaceSelector`, and maps directly
   onto `GPUQueue.copyExternalImageToTexture(VideoFrame)` in the browser host. (§6)
9. **Mirror `SurfaceProvider` for frames.** wasmer-webgpu should define a small public trait
   (e.g. `ExternalImageProvider { fn open(&self, name: &str) -> Option<ExternalImage> }`
   with platform variants: IOSurface/`CVPixelBuffer` on Apple, D3D11/12 shared handle on
   Windows, dma-buf on Linux, CPU planes as the universal fallback), and wasmer-media should
   implement it behind an optional `webgpu` cargo feature — the same dependency direction as
   gui → webgpu. Both native backends (wgpu 29 and Dawn) must be covered or the feature must
   be reported absent on one. (§6)
10. **Decide early between "copy into an RGBA texture" and "true external texture".**
    `copyExternalImageToTexture` semantics (host does YUV→RGB, guest samples a normal
    `rgba8unorm` texture) need no change to guest shaders and no `WGPUExternalTexture`
    support, which neither host has. A zero-copy `importExternalTexture` path needs external
    texture bindings implemented in both native hosts and is a much larger webgpu change.
    Ship the first; keep a feature name reserved for the second. (§6.1, §8.6)
11. **Browser host placement is the central decision, and the siblings offer two models.**
    (a) webgpu-style: pure JS host in the guest's worker, `VideoDecoder` created there,
    outputs delivered only while the guest is suspended → JSPI mandatory, per-worker object
    ownership. (b) gui-style: Rust host inside the SDK module with a lock-free shared-memory
    queue, decoders owned by a thread that never blocks, guest woken by `Atomics.notify` → no
    JSPI needed to *receive events*. Because the decoded `VideoFrame` must end up on the same
    thread as the guest's `GPUDevice` (webgpu objects belong to the creating worker), model
    (a) is the natural fit for the frame path, and model (b) for control/events; a hybrid is
    likely: events via shared memory, frames claimed in the GPU-owning worker. Whatever is
    chosen, the frame hand-off must be designed together with webgpu's JS host, since
    `copyExternalImage` already lives there. (§3, §6.2, §7)
12. **Assume the guest may be blocked in `Atomics.wait` for up to 8 ms at a time, or
    indefinitely in its own futexes.** Anything that must happen on time without the guest
    (audio rendering above all) cannot depend on the guest's worker event loop. Audio output
    should therefore be host-driven: the guest writes PCM ahead into a host-owned ring
    (copied at the import, in the house style) and the host's audio callback / AudioWorklet
    pulls from it; underrun and "need more data" are mailbox events. (§3a, §7)
13. **Pacing follows gui, not webgpu.** Do not make a media call block for vsync. Give
    frames presentation timestamps on a stated clock, expose
    `wmediaInstanceGetTime` on the same monotonic clock as `wguiInstanceGetTime` (gui
    promises the WASI monotonic clock "where they can"), and let the guest choose which
    frame to draw at each `WindowRedrawRequested`. (§3a; `GUI/include/wasmer/gui.h:2343-2348`)
14. **Features, not assumptions.** Codec/profile/hardware support must be queried
    (`wmediaHasFeature`, plus a request-style `IsConfigSupported` since natively it can
    require probing a decoder), filtered by embedder policy, and "nothing is imitated": a
    host without a hardware HEVC decoder says so instead of silently falling back to an
    unlisted software path. Software fallback should be its own visible feature/flag
    (compare `force_fallback_adapter`). (§1, §5)
15. **Policy and limits struct from day one**: `MediaPolicy` (hardware decode, encode,
    audio output, audio capture, video capture, protected content, each default-deny where
    privacy-relevant, like `raw_input_unfocused`), and `MediaLimits` (max instances,
    decoders, encoders, live frames, **decoded-frame bytes**, pending events, encoded bytes
    queued, audio ring seconds). Refusals are `Denied` / `LimitExceeded`; `ctx.usage()`
    reports live totals; JS SDK options are plain data
    (`media: { permissions: {...}, limits: {...} }`). (§5)
16. **Kill semantics to copy**: per-command `MediaScope` whose close destroys decoders,
    releases hardware sessions and silences audio immediately; kill probe on the guest
    memory; waits in slices; imports of a closed scope trap; `terminate_all()` sticky; native
    imports wrapped in an autorelease pool on Apple (VideoToolbox/AVFoundation autorelease
    heavily [I]). Hardware decoder sessions are a scarce OS resource, so teardown on guest
    death must not depend on the guest. (§5)
17. **Repo and build shape**: `spec/media.json` in the webgpu.json schema + `events`,
    `codegen/gen.py --check`, generated files checked in, `include/wasmer/media.h` +
    `media_names.h`, `sys/` crate for Rust guests, `src/abi/*.gen.rs` with one `*Api` trait
    per object, `js/media_abi.gen.js` + hand-written JS host, cargo features `wasix`, `js`,
    `cli`, `webgpu`, plus one per native backend (`videotoolbox`, `media-foundation`,
    `vaapi`, a software one); `media_wasmer` runner; `integrations/wasmer-cli.patch` adding
    `--experimental-media`; SDK features `media` / `js-media`,
    `SandboxBuilder::media(ctx)`, `sandboxes.create({ media })`. Version 0.705.x. (§0, §4, §5)
18. **Test strategy to replicate**: `abi_check`/`header_use`/`link_all`, `abi_sweep`,
    manifest programs with expected transcripts running unchanged natively and in Chrome,
    `newer.c`/`misuse.c`/`killed.c`/`threads.c`/`budget.c` equivalents, embedder tests, a
    loom model of the wait path. The headless analogue is essential: a **deterministic
    software backend** (fixed test bitstreams → known frame hashes, a null audio sink with a
    manual clock) so that CI needs neither a GPU nor a sound card, exactly as
    `HeadlessSystem` and `FrameSink` make gui and webgpu testable. (§4)
19. **Real-consumer integrations are the acceptance test.** gui was held open until SDL3 and
    winit ran unchanged. For media the equivalents are WebCore's media stack in Nauta
    (WebCodecs + MSE bindings, the existing `HardwareVideoDecoder`/`MediaDecoder` under
    `NAUTA/src/native/media/`) and one portable library port (FFmpeg hwaccel or GStreamer
    element [I: choice not researched]). Do not freeze `wasmer_media_v0` before both run.
    (§8.2)
20. **MSE is probably a guest-side concern on top of a WebCodecs-level ABI**, by the
    siblings' own layering habit: webgpu exposes the low-level standard API and leaves window
    systems to gui; gui exposes primitives and lets SDL3/winit sit on top. Demuxing, buffered
    ranges and `SourceBuffer` state can live in the guest; the ABI needs decode, encode,
    frame, audio-out and clock primitives. The exception is a host with only a high-level
    player (AVPlayer-style, or a browser where MSE + `<video>` is the only path to protected
    content): if that must be supported it should be a separate, feature-gated object
    family, not the base. (§0, §8.10; inference [I])

---

## Open questions

1. **Frame hand-off in the browser**: can a `VideoFrame` decoded on one thread be used by
   `copyExternalImageToTexture` on the guest's GPU-owning worker cheaply (transfer), and
   does the hybrid of implication 11 hold up? Needs a WebCodecs/WebGPU spec read and a
   measurement. Not answerable from the siblings.
2. **Is JSPI an acceptable hard requirement for wasmer-media in the browser**, as it is for
   webgpu, or must decode events also work for a guest that only ever parks (gui's default)?
   Nauta's shell can already grant `gui.suspendingWaits`
   (`NAUTA/tools/wasix/browser-page/worker-host.js:431-432`), which suggests yes for the
   first consumer, but Safari's JSPI status as of 2026-11 was not checked.
3. **Native zero-copy import**: does wgpu 29 expose enough (hal texture import per backend)
   to wrap an IOSurface / D3D shared handle / dma-buf, or does the fast path require the
   Dawn host? Not checked; determines whether implication 9 is one implementation or two.
4. **Where does the cross-API name live** — a webgpu vendor extension struct/import
   (implication 8), or a wasmer-media call that takes a WebGPU texture *handle value*?
   The latter would be the first time one sibling interprets another's handles and would
   require a public lookup API in wasmer-webgpu plus agreement on table scope (gui is
   per-scope, webgpu per-process-memory).
5. **Scope granularity**: per command (gui) or per process memory (webgpu)? Media frames
   must be visible to the same unit as the WebGPU device that consumes them.
6. **Threads in the browser**: webgpu handles do not cross a guest's threads there. Nauta
   decodes and composites on different guest threads? If so the frame capability must be
   claimable from a different worker than the one that owns the decoder.
7. **Shared GPU worker**: Nauta's experimental shared GPU owner moves every WebGPU object
   out of the guest's worker. If that becomes the default, `VideoFrame`s must be transferred
   to that worker instead (`NAUTA/docs/plans/youtube-playback.md:152` already says so).
   Should wasmer-media's JS host be designed for a GPU owner that is not the guest's worker?
8. **Audio clock**: should the audio output device's clock be exposed as its own clock
   (`wmediaAudioOutputGetPosition`) with the monotonic clock as reference, and who is the
   A/V sync master? No sibling has a notion of a non-monotonic device clock.
9. **Protected content (EME/CDM)**: nothing in the siblings addresses opaque,
   non-readable frames. If required for YouTube-class playback of premium content, frames
   must be allowed to be "texture-only" (no `CopyTo`), which the capability-name design
   permits but the fallback path does not.
10. **Should gui's reserved `EventFd` be implemented now**, in gui and media together, so
    that media does not add a third wait primitive (gui wait, webgpu wait, media wait)?
11. **0.x policy**: does wasmer-media also reserve the right to re-lay structs per minor
    version before 1.0, given that its first consumer (a browser engine build) is rebuilt
    with the host anyway, or does it go grow-only immediately?
12. **wasix-libc / wasixcc**: the test programs of both siblings are C built with wasixcc.
    Are fixed test bitstreams (H.264/VP9/AV1/AAC/Opus) small enough to embed, and what are
    their licences? Not researched here.
