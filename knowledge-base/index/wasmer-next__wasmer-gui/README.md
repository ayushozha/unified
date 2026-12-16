# Crate Index: `wasmer-gui` (`vendor/wasmer-next/lib/gui`)

- **Source tree:** `wasmer-next` · **Files:** `48` · **Lines:** `28074` · **Functions:** `1308` (`351` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi/api.gen.rs` | 642 | 94 (2) | — | The global functions of `gui.h`. |
| `src/abi/enums.gen.rs` | 3675 | 135 (27) | — | `WGUIStatus` |
| `src/abi/events.gen.rs` | 990 | 54 (4) | — | Bytes every record starts with. |
| `src/abi/imports.gen.rs` | 55 | 0 (0) | — | Name and core wasm signature of every import, in the order of the header. |
| `src/abi/mod.rs` | 519 | 50 (27) | `panics` | The guest ABI: how `gui.h` looks from inside a wasm32 module. |
| `src/abi/structs.gen.rs` | 394 | 14 (0) | — | `WGUIRect`: 16 bytes, align 4 on wasm32. |
| `src/bin/gui_wasmer.rs` | 137 | 4 (0) | — | `gui_wasmer [--window \| --script <file.json> [--screenshots <directory>]] |
| `src/cli.rs` | 300 | 15 (5) | `locks`, `panics` | Runs a WASIX module with the GUI imports installed. |
| `src/clock.rs` | 58 | 4 (3) | — | A clock that also runs where the standard library has none. |
| `src/ctx.rs` | 926 | 55 (24) | `locks`, `panics` | Embedder-facing configuration and the extension that hands the GUI |
| `src/env.rs` | 74 | 3 (2) | — | Per-instance state behind the GUI imports. |
| `src/extension.rs` | 101 | 6 (0) | — | The GUI as an instance extension. |
| `src/headless.rs` | 1336 | 68 (37) | `locks` | The window system that is always there: windows nobody sees. |
| `src/host/clipboard.rs` | 331 | 11 (5) | — | The clipboard functions of `WGUIInstance`. |
| `src/host/cursor.rs` | 30 | 1 (0) | — | `WGUICursor`. |
| `src/host/display.rs` | 101 | 4 (1) | — | `WGUIDisplay`. |
| `src/host/global.rs` | 124 | 5 (1) | `locks` | The functions of `gui.h` that belong to no object. |
| `src/host/icon.rs` | 275 | 10 (3) | — | `wguiInstanceSetIcon`: the program's icon. |
| `src/host/instance.rs` | 427 | 19 (2) | — | `WGUIInstance`: the event queue, waiting, displays, and making things. |
| `src/host/mod.rs` | 466 | 27 (16) | `locks`, `panics` | The host side of the API: what every window system shares. |
| `src/host/request.rs` | 89 | 6 (3) | `panics` | Requests that finish later, and the promise that each finishes once. |
| `src/host/shared.rs` | 927 | 44 (25) | `locks`, `panics` | What the producers of input and a guest's threads share. |
| `src/host/sink.rs` | 1315 | 68 (48) | — | What a window system reports, turned into the records guests read. |
| `src/host/table.rs` | 248 | 16 (9) | `panics` | The handle table: the guest's `WGUI*` handles, and what they refer to. |
| `src/host/tests.rs` | 3605 | 147 (12) | `locks`, `panics` | How events come out, checked on the headless window system: the promises |
| `src/host/wait.rs` | 498 | 24 (7) | `panics` | Waking the threads that wait for an instance's events. |
| `src/host/web_wait.rs` | 233 | 7 (2) | `panics` | `wguiInstanceWaitEvents` that suspends instead of parking, for a guest |
| `src/host/window.rs` | 639 | 28 (2) | `locks` | `WGUIWindow`. |
| `src/lib.rs` | 136 | 6 (1) | `panics` | Windows, input, text entry and the clipboard for WASIX guests running on |
| `src/macos_deadline.rs` | 376 | 20 (3) | `unsafe`, `locks`, `panics` | A timer macOS keeps to, for waits that end at a frame's deadline. |
| `src/native/app.rs` | 1739 | 56 (2) | `panics` | The loop's thread: the only place that touches winit's windows. |
| `src/native/clipboard.rs` | 123 | 6 (4) | `locks` | The system clipboard, for native windows. |
| `src/native/convert.rs` | 357 | 16 (7) | — | winit's events, as what a [`WindowSink`](crate::system::WindowSink) is told. |
| `src/native/display_link.rs` | 213 | 12 (4) | `unsafe`, `panics` | Main-thread-only AppKit pacing for guest redraw requests. |
| `src/native/icon.rs` | 201 | 8 (4) | `unsafe` | The guest's icon on the desktop (`WindowChange::Icon`). |
| `src/native/keys.rs` | 524 | 2 (2) | — | winit's names for keys, as this API's. |
| `src/native/macos_wheel.rs` | 367 | 15 (2) | `panics` | AppKit carries distinct finger and momentum phases; winit combines them. |
| `src/native/mod.rs` | 902 | 39 (7) | `unsafe`, `locks`, `panics` | Native windows, through [winit](https://docs.rs/winit). |
| `src/native/pixels.rs` | 177 | 7 (3) | — | Frames guests draw themselves, shown in native windows without a GPU. |
| `src/native/preferences.rs` | 81 | 5 (3) | `unsafe` | User motion preferences. macOS supplies notifications, without polling. |
| `src/native/retained_surface.rs` | 335 | 20 (1) | `unsafe`, `locks`, `panics` | — |
| `src/native/surface.rs` | 273 | 16 (2) | `unsafe`, `panics` | Native windows as presentation targets. |
| `src/native/title_bar.rs` | 324 | 13 (9) | `unsafe` | Title bars the guest draws: where the system's window controls go, what |
| `src/script.rs` | 667 | 20 (9) | `panics` | Scripted input for guests on a headless window system. |
| `src/surface.rs` | 59 | 5 (1) | — | The guest names a window with `wguiWindowGetSurfaceSelector`. A renderer |
| `src/system.rs` | 494 | 22 (6) | — | The window system behind the API. |
| `src/views.rs` | 1271 | 56 (12) | `locks`, `panics` | A window system whose windows are views of the embedder's own user |
| `src/web.rs` | 940 | 45 (2) | — | The browser's window system: canvases of the page as windows. |
