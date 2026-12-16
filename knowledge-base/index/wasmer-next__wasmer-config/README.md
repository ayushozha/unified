# Crate Index: `wasmer-config` (`vendor/wasmer-next/lib/config`)

- **Source tree:** `wasmer-next` · **Files:** `20` · **Lines:** `6548` · **Functions:** `320` (`102` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/app/healthcheck.rs` | 37 | 0 (0) | — | Health check configuration for http endpoints. |
| `src/app/http.rs` | 61 | 0 (0) | — | Defines an HTTP request. |
| `src/app/job.rs` | 469 | 16 (2) | `panics` | Job configuration. |
| `src/app/mod.rs` | 453 | 5 (3) | `panics` | User-facing app.yaml file config: [`AppConfigV1`]. |
| `src/app/pretty_duration.rs` | 465 | 39 (10) | `panics` | A duration parsed from a human-readable value. |
| `src/app/snapshot_trigger.rs` | 126 | 9 (1) | — | Triggered when all the threads in the process goes idle |
| `src/app/ssh.rs` | 48 | 0 (0) | — | Configure SSH server credentials and settings. |
| `src/bin/generate-core-schemas.rs` | 115 | 7 (1) | `panics` | Generates JSON schemas for AppConfig schema |
| `src/cargo_annotations.rs` | 29 | 0 (0) | — | Rust and cargo specific annotations used to interoperate with external tools. |
| `src/filesystem.rs` | 15 | 0 (0) | — | Serializable host-directory mount configuration. |
| `src/hash.rs` | 122 | 12 (2) | `panics` | Sha256 hash, represented as bytes. |
| `src/lib.rs` | 10 | 0 (0) | — | Provides configuration types for Wasmer. |
| `src/network_rules.rs` | 1594 | 76 (30) | `locks`, `panics` | A [`Ruleset`] can be used to specify a whitelist and a blacklist in order to |
| `src/package/error.rs` | 28 | 2 (1) | — | Error that occurs during package ident/source parsing. |
| `src/package/mod.rs` | 1541 | 60 (24) | `panics` | Wasmer package definitions. |
| `src/package/named_package_ident.rs` | 676 | 35 (14) | `panics` | A fully specified version (e.g. `1.2.3+wasix.2`) matched exactly, including its build. |
| `src/package/package_hash.rs` | 139 | 13 (2) | `panics` | Hash for a package. |
| `src/package/package_id.rs` | 98 | 12 (4) | — | — |
| `src/package/package_ident.rs` | 140 | 14 (3) | `panics` | — |
| `src/package/package_source.rs` | 382 | 20 (5) | `panics` | Source location of a package. |
