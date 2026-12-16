# Releasing

This repository releases two crate families independently, with one script,
[`scripts/release.py`](../../scripts/release.py):

| | Wasmer | WLK |
| --- | --- | --- |
| Crates | publishable members of the root workspace and of `lib/webgpu`, including the [submodule crates](#submodule-crates) | publishable members of `wlk/` (all but `wlk-native`) |
| Version | `[workspace.package] version` in `Cargo.toml`, lockstep | `[workspace.package] version` in `wlk/Cargo.toml`, lockstep |
| Tag | `v8.0.0-alpha.1` | `wlk-v0.0.1` |
| Release PR branch | `release-<version>` | `wlk-release-<version>` |
| Changelog | `CHANGELOG.md` | `wlk/CHANGELOG.md` |
| Ships | GitHub release (CLI and C API archives, Windows installer, source archive) and crates.io | crates.io |

WLK depends on neither the engine nor any Wasmer crate, and Wasmer crates use WLK
crates through path dependencies with a version, so **release WLK first** whenever
the Wasmer release needs WLK changes that are not on crates.io yet.

The script derives the GitHub repository from `GITHUB_REPOSITORY`, `gh repo view` or
the `origin` remote; nothing is hard-coded. It never pushes, tags or publishes
without the flag that asks for it.

```text
release.py {wasmer,wlk} plan                      versions, publish order, blockers
release.py {wasmer,wlk} sync [--dry-run]          version requirements on local dependencies
release.py wasmer sync --engine-version X [--dry-run]   set the engine caret baseline to published X
release.py {wasmer,wlk} prepare VERSION [--engine-version X] [--dry-run] [--push]
release.py {wasmer,wlk} tag [--ref REF] [--dry-run] [--push]
release.py {wasmer,wlk} publish [--dry-run] [--no-verify] [--strict] [--trusted-publishing] [--max-wait SECONDS]
release.py {wasmer,wlk} trusted-publishing [--repo OWNER/NAME]
```

Contributors do not edit `CHANGELOG.md` or crate versions by hand; `prepare`
generates both.

## Version numbers

- **Wasmer** crates share one version. Crates still on 0.x use the derived version
  `0.<major * 100 + minor>.<patch>[-pre]`: release 8.0.0-alpha.1 gives
  0.800.0-alpha.1. A publishable crate whose version fits neither scheme is moved
  to the derived version, with a warning.
- **The engine** (wasmerio/wasmer-engine) has its own releases. It is a Git
  dependency with an explicit version; see [The engine](#the-engine).
- **WLK** crates share their own version, independent of Wasmer.

`sync` (also run by `prepare`) gives path dependencies on the families' publishable
crates the version requirement `cargo publish` needs: exact (`=X`) within a family,
caret (`X`) from Wasmer to WLK. Path-only dev-dependencies stay as they are; Cargo
strips them on publish. That includes the manifests in the `lib/gui`, `lib/media`,
`lib/napi` and `lib/webgpu` submodules ([Submodule crates](#submodule-crates)).

**A requirement never names a version that crates.io has from an older release.**
Old wasmerio/wasmer releases own many of the same crate names (`wasmer-cli` 7.5.0,
`wasmer-config` 0.705.0, `wasmer-types` 7.5.0, `wasmer-napi` 0.705.0, ...). A crate
published with such a requirement would depend on that old code. So:

- `sync` skips a crate whose current version is on crates.io unless this repository
  released it (its family tag, such as `v8.0.0-alpha.1`, exists). Those dependencies
  stay plain `path` dependencies until `prepare` moves the family to a new version.
  `plan` reports the dependents as blocked.
- Set the engine caret baseline with `sync --engine-version X` or
  `wasmer prepare VERSION --engine-version X`. Both require `wasmer-engine` X on
  crates.io (see [The engine](#the-engine)).
- The crates of a submodule [released from its own repository](#submodule-crates)
  are never given a requirement by the script.

## Prerequisites

- `gh` authenticated with rights to push branches and tags and open PRs here.
- The `lib/napi`, `lib/gui`, `lib/media` and `lib/webgpu` submodules checked out
  ([build.md](build.md#getting-the-sources)): Cargo needs their manifests to load
  the root workspace, so the script refuses to run without them.
- The pinned toolchains (`rust-toolchain.toml`, `wlk/rust-toolchain.toml`).
- For publishing from CI (the usual way, including the first publish of new
  crates): a `crates-io` environment (repository settings → Environments) with
  required reviewers and deployment branches and tags limited to `v*` and `wlk-v*`
  tags. Create it before the first run: GitHub creates a missing environment
  automatically, without any protection rules. Token authentication uses the
  `CRATES_IO_TOKEN` organization secret, which wasmerio shares with this repository
  (as with wasmer and wasmer-engine), so nobody needs a crates.io token of their
  own. [Trusted Publishing](#trusted-publishing) configs name the environment.
  The environment gates the publish job, not the secret: environment protection
  does not apply to organization secrets, so any workflow in this repository can
  read `CRATES_IO_TOKEN`.
- For publishing locally instead: `cargo login` with a crates.io token that has
  owner rights on the crates. The script runs plain `cargo publish`, so any
  credentials cargo accepts work (`CARGO_REGISTRY_TOKEN` too, but it is never
  required).
- After the first publish of a new crate, run
  `cargo owner --add github:wasmerio:wasmer-core <crate>`.
- `main` is green.

## Steps

### 1. Check the plan

```bash
python3 scripts/release.py wlk plan
python3 scripts/release.py wasmer plan
```

`plan` lists each publishable crate in publish order with its status: *will
publish*, *already published*, or *BLOCKED* with the reason (a dependency that is
not on crates.io yet). It also reports configuration errors, such as a published
crate that depends on a `publish = false` crate.

### 2. Open the release PR

```bash
python3 scripts/release.py wasmer prepare 8.0.0-alpha.1 --dry-run   # print the diff
python3 scripts/release.py wasmer prepare 8.0.0-alpha.1 --push
```

`prepare` needs a clean tree, submodules included. Then it:

1. creates the release branch;
2. bumps the family's versions, the submodule crates' included (and, for Wasmer,
   `AppVersion` in `scripts/windows-installer/wasmer.iss`);
3. adds a changelog section under `## **Unreleased**` from the first-parent commits
   since the family's previous tag reachable from `HEAD` (`feat` → *Added*, `fix` →
   *Fixed*, the rest → *Changed*; the first release just says so);
4. runs `sync` and `cargo update --workspace` in `wlk/`, the root and `lib/webgpu`
   (whose lock it first moves to the root's engine revision). With
   `--engine-version X`, `prepare` also writes the caret requirement and updates
   both engine locks from engine `main` (see [The engine](#the-engine));
5. commits each submodule it changed on `release-<family>-<version>` in that
   submodule, then everything else, with the submodule pointers, as
   `chore(release): <Family> <version>`;
6. with `--push`, pushes the submodule branches and the release branch and opens
   the PR. Without it, it stops after the local commits.

Merge the submodule branches in their repositories as well: the release commit
points at them.

A Wasmer release PR runs the full release build matrix of `build.yml` (it runs for
`release-*` branches), so platform failures show up before merging. Edit the
changelog section and merge the PR.

### 3. Tag

```bash
git fetch origin
python3 scripts/release.py wasmer tag --dry-run      # tags origin/main by default
python3 scripts/release.py wasmer tag --push
```

`tag` reads the version from the commit it tags and refuses to create a tag that
already exists, locally or on `origin`; it never moves a tag.

Pushing a Wasmer tag starts `build.yml`, whose `release` job creates a **draft**
GitHub release named "Release v<version>" with generated notes. A version with a
pre-release part (`-alpha.1`, `-rc.1`) becomes a prerelease and is never marked
"Latest". To rebuild a release for an existing tag, run
`gh workflow run build.yml --ref v<version> --field release=v<version>`. The
`--ref` must be the tag itself; the workflow refuses any other ref, because the
release assets are built from it.

Check the platform archives, the Windows installer and
`wasmer-full-source.tar.gz` against the `release` job in
[build.yml](../../.github/workflows/build.yml), edit the description, and publish
the draft. The [packaging guide](packaging.md#sources) explains which submodules
the source archive contains.

### 4. Publish the crates

From the tag, locally or with the `Release crates` workflow
([release-crates.yml](../../.github/workflows/release-crates.yml), run on the tag;
a real publish goes through the protected `crates-io` environment):

```bash
git checkout wlk-v0.0.1
python3 scripts/release.py wlk publish --dry-run
python3 scripts/release.py wlk publish
```

`publish` requires a clean tree whose `HEAD` carries the family's tag. It skips
crates whose version is already on crates.io, so an interrupted run resumes where
it stopped. It publishes the remaining crates in dependency order with
`cargo publish -p … -p …`. Blocked crates are skipped and listed; the run still
succeeds unless `--strict` is given. The workflow's dry run skips `plan`, whose
errors for requirements not yet synced would stop it; the dry run syncs them for
its duration.

New crates can hit the crates.io publishing rate limit. On HTTP 429, `publish`
waits until the registry's retry time plus five seconds, or ten minutes if the
response has no usable time. It checks which crates in the batch reached
crates.io and retries the rest. The total wait budget defaults to four hours
(`--max-wait 14400`). If the next wait would exceed the budget, the script stops
and a rerun resumes from the remaining crates.

Publish crates only after the GitHub release is verified: a GitHub release can be
redone, a published crate version cannot.

### Dry runs

`publish --dry-run` packages every crate of the family, blocked ones included, in
one `cargo publish --dry-run` per workspace, with verification builds unless
`--no-verify` is given. For its duration it gives every family and external crate a
requirement and resolves them from this checkout
(`--config patch.crates-io.<crate>.path=…`), so the whole graph is checked before
anything exists on crates.io and never against an old release of the same name. The
engine comes from crates.io once its version is published, from its locked Git
revision before that; a crate whose engine dependency has no version cannot be
packaged and is listed. A crate that needs one that is `publish = false` cannot be
packaged and is listed instead. `wasmer-webgpu` is always packaged with
`--no-verify`: its build needs Dawn. The run restores the lockfiles, moves
`lib/webgpu`'s lock to the root's engine revision for its duration, and accepts a
dirty tree.

## Trusted Publishing

`release-crates.yml` authenticates a real publish in one of two ways, chosen with
its `auth` input:

- `token` (default): the `CRATES_IO_TOKEN` organization secret, exported as
  `CARGO_REGISTRY_TOKEN`, in a job that runs in the `crates-io` environment.
- `trusted-publishing`: [Trusted Publishing](https://crates.io/docs/trusted-publishing).
  `rust-lang/crates-io-auth-action` exchanges the job's GitHub OIDC token
  (`id-token: write`) for a crates.io token that expires after 30 minutes and is
  revoked when the job ends. No secret is stored.

The choice is explicit rather than a fallback from one to the other. A Trusted
Publishing token can only publish crates that already exist and whose config names
this repository, workflow and environment. If the workflow quietly fell back to the
secret, a missing config would go unnoticed, and the run would still fail on
brand-new crates. With `trusted-publishing`, `publish --trusted-publishing` refuses
to start if any crate to publish has never been published.

crates.io rules (checked against crates.io's source, December 2026):

- **A new crate's first version needs an API token.** crates.io rejects a Trusted
  Publishing token for a crate that does not exist yet ("Trusted Publishing tokens
  do not support creating new crates. Publish the crate manually, first"). The
  first alpha creates every WLK crate and several Wasmer crates (`wasix-*`,
  `wasmer-extension`, `wasmer-sdk`, ...), so
  the first release of each family runs with `auth: token`, from CI with the
  `CRATES_IO_TOKEN` organization secret.
- **Configs are per crate**, created by a user owner of the crate (a team owner is
  not enough) on `https://crates.io/crates/<crate>/settings`. A config names the
  repository owner (crates.io also stores the owner's numeric GitHub ID), the
  repository name, the workflow file name (`release-crates.yml`) and, optionally,
  the environment. Set the environment to `crates-io` so that only the protected
  environment can publish.
- **A config only matches the repository it names.** When wasmer-next is pushed to
  wasmerio/wasmer, every crate needs a new config naming `wasmer`. Delete the old
  `wasmer-next` configs.
- Once a crate publishes through Trusted Publishing, its settings can require it
  ("Trusted Publishing only"), which makes crates.io reject API tokens for it.
- The token expires after 30 minutes. `cargo publish` waits for each crate to
  reach the index, so a long run can outlast it. Rerun the workflow and `publish`
  resumes with the crates that are still missing.

To see which crates still need a first publish with a token, and the config
values and settings page for every crate:

```bash
python3 scripts/release.py wlk trusted-publishing                      # this repository
python3 scripts/release.py wasmer trusted-publishing --repo wasmerio/wasmer
```

It uses only the public crates.io API and no credentials, so it cannot tell which
configs already exist; reading them needs an owner's token. Check each crate's
settings page.

## The engine

Wasmer crates depend on the engine (`wasmer-engine`, `wasmer-types`, ...) through Git
dependencies on wasmerio/wasmer-engine on branch `main` with a caret requirement starting at a published version:

```toml
wasmer-types = { version = "8.0.0-alpha.1", git = "https://github.com/wasmerio/wasmer-runtime", branch = "main" }
```

A crate name belongs to one repository. The engine publishes `wasmer-cache` (the
synchronous `Cache` trait and `FileSystemCache`), which the root workspace's `cache`
feature takes from the engine like the other engine crates; this repository's layered
module cache is `wasmer-module-cache` (`lib/module-cache`).

Local builds use the engine revision recorded in `Cargo.lock`.
`cargo update -p wasmer-engine` follows engine `main` within the caret
requirement, which accepts later prereleases of the same version, such as
`8.0.0-alpha.2`. `cargo publish` uses the crates.io dependency. For local
development, `[patch."https://github.com/wasmerio/wasmer-runtime"]` can swap in an
engine checkout ([engine-development.md](engine-development.md#patching-the-engine-locally)).

`sync` carries the root manifest's engine requirement to the engine dependencies of
the other manifests, such as `lib/webgpu`'s, so `prepare` writes it into the
submodule's release branch. A crate whose engine dependency has no version is
blocked ("git dependency on the engine without a published version").

To change the published baseline:

```bash
python3 scripts/release.py wasmer sync --engine-version 8.0.0-alpha.2 --dry-run
python3 scripts/release.py wasmer sync --engine-version 8.0.0-alpha.2
```

It refuses unless `wasmer-engine` 8.0.0-alpha.2 is on crates.io: old wasmerio/wasmer
releases own the other engine names (`wasmer-types` 7.5.0 exists), so only
`wasmer-engine` proves the engine was released. The commands write `version = "X"`
and run `cargo update -p wasmer-engine` in the root and WebGPU workspaces.
Commit the manifests and lockfiles together. Push the WebGPU commit before
committing its submodule pointer.

`plan` requires engine dependencies to name a published baseline. Before
publishing, it also verifies that the resolved version is on crates.io and
that its lockfile revision matches the commit recorded in the published
crate's `.cargo_vcs_info.json`.

## Submodule crates

`wasmer-gui`, `wasmer-gui-surface`, `wasmer-webgpu`, `wasmer-media` and
`wasmer-napi` live in submodules (`lib/gui`, `lib/webgpu`, `lib/media`,
`lib/napi`). For now they are released with Wasmer: they get the Wasmer version
(0.x crates the derived one, so `wasmer-media` moves from 0.1.0 to the scheme),
`prepare` commits their changes on `release-wasmer-<version>` in each submodule's
repository, and `publish` publishes them in dependency order with the root crates
and the separate `lib/webgpu` workspace.

Who releases them is one table, `SUBMODULES` in
[`scripts/release.py`](../../scripts/release.py). Set a submodule to `EXTERNAL` to
release it from its own repository instead. The script then treats it like the
engine: it never bumps, commits to, publishes or gives a requirement to its crates,
Wasmer crates depend on them through plain `path` dependencies, and `plan` and
`publish` report the dependents as blocked until a version is added by hand
(`wasmer-napi = { version = "...", path = "../napi" }`) and is on crates.io.
`prepare` then refuses a release that the submodule's own manifest pins against.

Old wasmerio/wasmer releases own some of these names: `wasmer-napi` 0.705.0 and
0.706.0 are on crates.io, so `wasmer-napi` publishes only from a new version, and
nothing requires 0.705.0.

`plan` blocks a crate without a `license` or `description`, which crates.io
rejects. `wasmer-media` gets `license = "MIT"` in
[wasmerio/media#10](https://github.com/wasmerio/media/pull/10).
