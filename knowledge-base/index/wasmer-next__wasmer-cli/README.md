# Crate Index: `wasmer-cli` (`vendor/wasmer-next/lib/cli`)

- **Source tree:** `wasmer-next` · **Files:** `121` · **Lines:** `22590` · **Functions:** `647` (`192` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/backend.rs` | 871 | 22 (16) | `panics` | Common module with common used structures across different |
| `src/bin/wasmer.rs` | 9 | 1 (0) | — | — |
| `src/bin/wasmer_headless.rs` | 4 | 1 (0) | — | — |
| `src/commands/add.rs` | 213 | 6 (0) | `panics` | Add a Wasmer package's bindings to your application. |
| `src/commands/app/cdn/disable.rs` | 22 | 1 (0) | — | Disable CDN cache for an app. |
| `src/commands/app/cdn/enable.rs` | 22 | 1 (0) | — | Enable CDN cache for an app. |
| `src/commands/app/cdn/mod.rs` | 63 | 2 (0) | — | Manage app CDN cache. |
| `src/commands/app/cdn/purge.rs` | 34 | 1 (0) | — | Purge CDN cache for an app. |
| `src/commands/app/cdn/status.rs` | 156 | 5 (0) | `tables` | Show CDN cache status for an app. |
| `src/commands/app/create.rs` | 938 | 16 (2) | `panics` | Create a new Edge app. |
| `src/commands/app/database/list.rs` | 52 | 1 (0) | — | List volumes tied to an edge app. |
| `src/commands/app/database/mod.rs` | 25 | 1 (0) | — | App volume management. |
| `src/commands/app/delete.rs` | 63 | 1 (0) | — | Delete an Edge app. |
| `src/commands/app/deploy.rs` | 1468 | 25 (3) | `tables`, `panics` | — |
| `src/commands/app/deployments/get.rs` | 30 | 1 (0) | — | Get deployments for an app. |
| `src/commands/app/deployments/list.rs` | 51 | 1 (0) | — | List volumes tied to an edge app. |
| `src/commands/app/deployments/logs.rs` | 54 | 1 (0) | — | Get logs for an app deployment. |
| `src/commands/app/deployments/mod.rs` | 27 | 1 (0) | — | App volume management. |
| `src/commands/app/get.rs` | 40 | 1 (0) | — | Get information about an edge app. |
| `src/commands/app/info.rs` | 42 | 1 (0) | — | Show short information about an Edge app. |
| `src/commands/app/list.rs` | 122 | 1 (0) | — | List Edge apps. |
| `src/commands/app/logs.rs` | 289 | 4 (0) | `tables`, `panics` | Show logs for an Edge app. |
| `src/commands/app/mod.rs` | 84 | 1 (0) | — | Edge app commands. |
| `src/commands/app/purge_cache.rs` | 57 | 1 (0) | — | Get information about an edge app. |
| `src/commands/app/regions/list.rs` | 36 | 1 (0) | — | List available Edge regions. |
| `src/commands/app/regions/mod.rs` | 25 | 1 (0) | — | Information about available Edge regioins. |
| `src/commands/app/regions/utils/mod.rs` | 2 | 0 (0) | — | — |
| `src/commands/app/regions/utils/render.rs` | 56 | 2 (0) | `tables` | — |
| `src/commands/app/secrets/create.rs` | 237 | 6 (0) | — | Create a new app secret. |
| `src/commands/app/secrets/delete.rs` | 169 | 4 (0) | — | Delete an existing app secret. |
| `src/commands/app/secrets/export.rs` | 94 | 1 (0) | — | Export app secrets to a file or stdout. |
| `src/commands/app/secrets/import.rs` | 214 | 4 (0) | — | — |
| `src/commands/app/secrets/list.rs` | 64 | 1 (0) | — | Retrieve the value of an existing app secret. |
| `src/commands/app/secrets/mod.rs` | 62 | 1 (0) | — | Manage and reveal secrets related to Edge apps. |
| `src/commands/app/secrets/reveal.rs` | 119 | 2 (0) | — | Reveal the value of an existing app secret. |
| `src/commands/app/secrets/update.rs` | 232 | 6 (0) | — | Update an existing app secret. |
| `src/commands/app/secrets/utils/mod.rs` | 177 | 8 (7) | — | — |
| `src/commands/app/secrets/utils/render.rs` | 115 | 6 (1) | `tables`, `panics` | — |
| `src/commands/app/util.rs` | 411 | 16 (13) | `panics` | App identifier. |
| `src/commands/app/version/activate.rs` | 44 | 1 (0) | — | Switch the active version of an app. (rollback / rollforward) |
| `src/commands/app/version/get.rs` | 53 | 1 (0) | — | Show information for a specific app version. |
| `src/commands/app/version/list.rs` | 110 | 2 (0) | — | List versions of an app. |
| `src/commands/app/version/mod.rs` | 29 | 1 (0) | — | Edge app version management. |
| `src/commands/app/volumes/credentials/mod.rs` | 164 | 3 (1) | `tables`, `panics` | Retrieve access credentials for the volumes of an app. |
| `src/commands/app/volumes/credentials/rotate_secrets.rs` | 109 | 1 (0) | — | Rotate the secrets linked to volumes of an app. |
| `src/commands/app/volumes/enable_s3.rs` | 108 | 1 (0) | — | Enable (or disable) the S3 endpoint for an app's volumes. |
| `src/commands/app/volumes/list.rs` | 40 | 1 (0) | — | List volumes tied to an edge app. |
| `src/commands/app/volumes/mod.rs` | 231 | 8 (3) | `tables` | App volume management. |
| `src/commands/auth/login/auth_server.rs` | 147 | 5 (2) | `panics` | A utility struct used to manage the local server for browser-based authorization. |
| `src/commands/auth/login/mod.rs` | 406 | 10 (1) | `panics` | Login into Wasmer (using a browser or by providing a token created in https://wasmer.io/settings/access-tokens |
| `src/commands/auth/logout.rs` | 111 | 1 (0) | `panics` | Log out from Wasmer |
| `src/commands/auth/mod.rs` | 30 | 1 (0) | — | Manage authentication in Wasmer |
| `src/commands/auth/whoami.rs` | 33 | 1 (0) | `panics` | Print the current user and where is logged into |
| `src/commands/binfmt.rs` | 187 | 3 (1) | `panics` | Register wasmer as binfmt interpreter |
| `src/commands/cache.rs` | 51 | 2 (1) | — | The options for the `wasmer cache` subcommand |
| `src/commands/compile.rs` | 102 | 2 (1) | — | The options for the `wasmer compile` subcommand |
| `src/commands/config.rs` | 313 | 4 (0) | — | The options for the `wasmer config` subcommand: `wasmer config get --OPTION` or `wasmer config set [FLAG]` |
| `src/commands/connect.rs` | 110 | 1 (0) | — | Connects to the Wasmer Edge distributed network. |
| `src/commands/container/mod.rs` | 13 | 0 (0) | — | Container related commands. (inspecting, unpacking, ...) |
| `src/commands/container/unpack.rs` | 10 | 1 (1) | — | RENAMED: the 'container unpack' command has been renamed to 'package unpack'! |
| `src/commands/cron.rs` | 411 | 13 (0) | `panics` | Cron job commands. |
| `src/commands/domain/get.rs` | 32 | 1 (0) | — | Show a domain |
| `src/commands/domain/list.rs` | 37 | 1 (0) | — | List domains. |
| `src/commands/domain/mod.rs` | 40 | 1 (0) | — | Manage DNS records |
| `src/commands/domain/register.rs` | 45 | 1 (0) | — | Show a domain |
| `src/commands/domain/zonefile.rs` | 75 | 2 (0) | — | Show a zone file |
| `src/commands/gen_completions.rs` | 39 | 1 (1) | `panics` | The shell to generate the autocompletions script for. |
| `src/commands/gen_manpage.rs` | 31 | 1 (1) | — | Where to store the generated file(s) to. |
| `src/commands/init.rs` | 574 | 11 (0) | `panics` | CLI args for the `wasmer init` command |
| `src/commands/inspect.rs` | 100 | 2 (1) | — | The options for the `wasmer validate` subcommand |
| `src/commands/mod.rs` | 505 | 9 (1) | `panics` | The commands available in the Wasmer binary. |
| `src/commands/namespace/create.rs` | 109 | 7 (0) | — | Create a new namespace. |
| `src/commands/namespace/get.rs` | 34 | 1 (0) | — | Show a namespace. |
| `src/commands/namespace/list.rs` | 26 | 1 (0) | — | List namespaces. |
| `src/commands/namespace/mod.rs` | 27 | 1 (0) | — | Manage namespaces. |
| `src/commands/package/build.rs` | 187 | 4 (2) | `panics` | Build a container from a package manifest. |
| `src/commands/package/common/macros.rs` | 11 | 0 (0) | — | — |
| `src/commands/package/common/mod.rs` | 384 | 12 (9) | `panics` | — |
| `src/commands/package/common/wait.rs` | 134 | 8 (7) | `panics` | Different conditions that can be "awaited" when publishing a package. |
| `src/commands/package/download.rs` | 302 | 2 (1) | `panics` | Download a package from the registry. |
| `src/commands/package/get.rs` | 316 | 5 (0) | `panics` | Show basic metadata of a package without unpacking or downloading it. |
| `src/commands/package/mod.rs` | 34 | 0 (0) | — | Package related commands. |
| `src/commands/package/publish.rs` | 162 | 2 (1) | — | Publish (push and tag) a package to the registry. |
| `src/commands/package/push.rs` | 313 | 7 (1) | `panics` | Push a package to the registry from a `wasmer.toml` project or a raw `.webc` file. |
| `src/commands/package/search.rs` | 250 | 7 (0) | — | Search for packages in the registry. |
| `src/commands/package/tag.rs` | 669 | 11 (1) | `panics` | Tag an existing package. |
| `src/commands/package/tree.rs` | 223 | 9 (0) | `panics` | Print a package's resolved dependency tree. |
| `src/commands/package/unpack.rs` | 139 | 2 (1) | `panics` | Extract contents of a webc image to a directory. |
| `src/commands/package/yank.rs` | 380 | 23 (0) | `panics` | Yank packages from the registry. |
| `src/commands/run/extensions.rs` | 181 | 10 (5) | — | The extensions a run gives its guests besides WASIX: the wasm C API, and the experimental |
| `src/commands/run/machine.rs` | 1193 | 43 (7) | `unsafe`, `locks`, `panics` | Runs programs on the WASIX v2 kernel through the Wasmer SDK (`lib/sdk/native`): WASIX v2 |
| `src/commands/run/mod.rs` | 380 | 9 (1) | `unsafe` | — |
| `src/commands/run/package_source.rs` | 46 | 2 (1) | — | CLI representation of a target to execute. |
| `src/commands/run/progress.rs` | 96 | 7 (2) | — | What `wasmer run`'s progress line shows while the SDK loads packages and modules. |
| `src/commands/run/target.rs` | 54 | 1 (1) | — | We've been given the path for a file... What does it contain and how should |
| `src/commands/run/terminal.rs` | 4 | 0 (0) | — | The shared native host-terminal policy used by `wasmer run`. |
| `src/commands/run/terminal_signals.rs` | 717 | 26 (2) | `unsafe`, `locks`, `panics` | CLI job control. Tokio permanently installs signal handlers, so this policy belongs to |
| `src/commands/run/wasi.rs` | 514 | 12 (8) | `panics` | What `--dns` picks (see [`Wasi::dns`]). |
| `src/commands/self_update.rs` | 40 | 3 (1) | `panics` | The options for the `wasmer self-update` subcommand |
| `src/commands/ssh.rs` | 184 | 3 (0) | — | Edge SSH command. |
| `src/commands/validate.rs` | 40 | 2 (1) | — | The options for the `wasmer validate` subcommand |
| `src/commands/wast.rs` | 43 | 2 (1) | — | Runs a .wast WebAssembly test suites |
| `src/commands/world.rs` | 174 | 4 (1) | — | Local, metered environment commands. All guest calls use the host SDK. |
| `src/common.rs` | 39 | 1 (1) | — | Common module with common used structures across different |
| `src/config/env.rs` | 428 | 24 (14) | `panics` | Command-line flags for determining the local "Wasmer Environment". |
| `src/config/mod.rs` | 351 | 20 (14) | `panics` | The default value for `$WASMER_DIR`. |
| `src/edge_config.rs` | 214 | 11 (7) | — | Token used for ssh access. |
| `src/error.rs` | 154 | 5 (3) | — | Implements `PrettyError` to print pretty errors in the CLI (when they happen) |
| `src/lib.rs` | 44 | 1 (1) | — | The Wasmer binary lib |
| `src/logging.rs` | 146 | 4 (2) | `panics` | Logging functions for the debug feature. |
| `src/opts.rs` | 45 | 2 (2) | — | Formatting options for a single item. |
| `src/stdout.rs` | 39 | 2 (2) | `panics` | The CLI's own stdout. Rust ignores SIGPIPE so the guest I/O path can handle it itself. |
| `src/types.rs` | 597 | 31 (1) | `tables`, `panics` | Render the full name (`namespace/name`) of a package version's package. |
| `src/utils/mod.rs` | 336 | 13 (7) | `panics` | Utility functions for the WebAssembly module |
| `src/utils/package_wizard/mod.rs` | 427 | 0 (0) | `panics` | — |
| `src/utils/progress.rs` | 236 | 15 (9) | `panics` | The one progress line every command draws: a spinner, a bar when the total is known, |
| `src/utils/prompts.rs` | 287 | 8 (8) | `panics` | — |
| `src/utils/render.rs` | 88 | 8 (2) | `panics` | — |
| `src/utils/timestamp.rs` | 69 | 3 (3) | — | Try to parse the string as a timestamp in a number of well-known formats. |
| `src/utils/unpack.rs` | 130 | 3 (3) | — | Convenience function that will unpack .tar.gz files and .tar.bz |
| `src/utils/yaml.rs` | 555 | 21 (2) | `panics` | Format-preserving YAML editing for `app.yaml`. |
