# Crate Index: `wlk-vnet-host` (`vendor/wasmer-next/wlk/crates/vnet-host`)

- **Source tree:** `wasmer-next` · **Files:** `6` · **Lines:** `6589` · **Functions:** `309` (`55` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/errno.rs` | 34 | 1 (1) | — | Maps a host error to the Linux errno the guest sees. On Linux the host's numbers are the |
| `src/lib.rs` | 141 | 5 (1) | `panics` | Network backend that carries outbound guest connections over host sockets and hands |
| `src/reactor/native/tests.rs` | 1451 | 58 (0) | `unsafe`, `locks`, `panics` | Actual native sockets and canonical reactor lifecycle, following reactor.rs's siblings. |
| `src/reactor/native.rs` | 1931 | 115 (45) | `unsafe`, `locks`, `panics` | Opt-in native factories and owned descriptor retirement on the existing reactor. |
| `src/reactor.rs` | 2291 | 99 (5) | `unsafe`, `locks`, `panics` | The mio reactor thread and the guest-facing stream, datagram and publication objects. |
| `src/resolver.rs` | 741 | 31 (3) | `unsafe`, `locks`, `panics` | The host's resolver behind the namespace's DNS server ([`Backend::lookup`]). |
