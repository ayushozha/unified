# Offline shell and editing tools

Use the [installed SDK](../README.md) from the images directory. Only
preparation uses the network. Point the builder at the Wasmer 8.0.0-alpha.1
CLI from this checkout. Different versions may produce a different archive.
Use the same cache to run the tests and the benchmark.

```sh
export WASMER_RL_WHEELS="$(mktemp -d)"
python prepare_shell.py "$WASMER_RL_WHEELS" --wasmer /path/to/wasmer
python -I -B -m pytest -p no:cacheprovider test_shell_image.py
```

```python
import os
from shell_image import shell_image

with shell_image(os.environ["WASMER_RL_WHEELS"]) as guest:
    result = guest.exec("bash", "-ec", "set -o pipefail\nrg '^x ' - | awk '{s+=$2} END {print s}' | jq '. * 2'",
                        stdin=b"x 3\ny 4\nx 7\n")
    assert result["reason"] == "exited" and result["code"] == 0, result
    assert result["stdout"] == b"20\n"
```

The manifest in [shell.json](shell.json) pins nine third-party packages by
version, length and SHA-256. Bash loads coreutils as a dependency. The jq,
awk, patch and diff packages each mount a different directory at `/bin`.
The preparer extracts the original WebAssembly modules using the Wasmer CLI
and builds a single package without those mounts. Both preparation and use
check the assembled digest. Keep the manifests and builder trusted. Check
the upstream licenses and include the required notices and sources before
redistributing any package.

A context shares files under `/workspace`. Create a new one per session.
There are no host mounts, inherited host credentials or external networking.
Only the named entry points can be called directly. A shell can still invoke
other programs installed in the guest. Pass untrusted data through stdin or
positional arguments. Never interpolate it into a script. The output limit
and timeout apply to each call. Check exit reason, exit code and truncation
before using a result. Both diff and ripgrep use exit code 1 for ordinary
negative results. Use `tar -mxf archive.tar` for trusted archives here because
this sandbox denies restoring file timestamps.

From the repository root run `python3 benchmarks/wlk/wasix_shell.py`. Each
mode uses a separate process. The pipeline carried a substantial memory
cost even after the initial rise stopped. Prefer direct calls when memory is
scarce. See [the measurements](../../../../../../records/LNG-23a/02-experiment-and-benchmark.json).

## POSIX shell

For dash, install the [WASIX C compiler](https://www.wasix.org/docs/language-guide/c/usage/)
and put its binaries on PATH. Use wasixcc 0.4.7 with WASIX clang 21.1.2, a
native C compiler, make and Python 3.12. Run this after preparing the base
tools. The build downloads the pinned dash 0.5.13.5 release, checks the
[Debian source hash](https://deb.debian.org/debian/pool/main/d/dash/dash_0.5.13.5-2.dsc),
builds it without source changes, and copies its copyright notice alongside
the verified WebC file. Different toolchains may give different bytes and
will be rejected.

```sh
python prepare_command.py dash "$WASMER_RL_WHEELS" --wasmer /path/to/wasmer
python -I -B -m pytest -p no:cacheprovider test_dash_image.py
```

Opt in using `shell_image(cache, commands=("dash",))`. Scripts that depend
on pipeline failures should use `guest.exec("dash", "-ec", script)` with
`set -o pipefail`. On this host dash returned 1 from `false | cat` with that
setting. Packaged Bash returned 0. When piping text into ripgrep, explicitly
use `rg pattern -` in either shell. Without the dash, this build can search
the workspace and include unrelated files even when the pipeline succeeds.

The linked target uses the compiler's Asyncify path for fork. The build
disables memfd_create so dash uses pipes for here-documents. From the
repository root run `python3 benchmarks/wlk/wasix_dash.py` to compare the
same four commands with identical input and separate host processes.

## Offline Git

With the same prerequisites as dash, build the Git package and verify it
from the images directory. Leave at least 90 seconds for a cold command.

```sh
python prepare_command.py git "$WASMER_RL_WHEELS" --wasmer /path/to/wasmer
python -I -B -m pytest -p no:cacheprovider test_git_image.py
```

```python
import os
from shell_image import shell_image

with shell_image(os.environ["WASMER_RL_WHEELS"], commands=("dash", "git"), timeout_ms=90_000) as guest:
    script = """
git init -q --template= -b main
cat > note
git add -- note
git -c user.name=Offline -c user.email=offline@example.invalid commit -qm initial
git fsck --full
git show HEAD:note
"""
    result = guest.exec("dash", "-ec", script, stdin=b"initial text\n")
    assert result["reason"] == "exited" and result["code"] == 0, result
    assert result["stdout"] == b"initial text\n" and not result["stderr"], result
```

The build verifies the [Git 2.56.1 archive](https://www.kernel.org/pub/software/scm/git/sha256sums.asc)
and [zlib 1.4](https://zlib.net/). The private source copy has two
adaptations. Git reads standard input as a stream because WASIX reports a
pipe as a zero-length regular file. Internal Git commands call the guest
`/bin/git` directly because file metadata lacks the execute bit. The
upstream NO_POSIX_GOODIES flag keeps maintenance in the foreground.

This package provides local built-ins. Use `--template=` to start without
external templates. The image does not include host configuration, network
remotes, credential helpers, HTTP transport, external language runtimes or
a signing agent. Use separate contexts for separate repositories. Avoid
running scripts from untrusted repositories with sensitive data present.
Review git-COPYING and zlib-LICENSE in the cache and provide the complete
corresponding source and build instructions if redistributing.

From the repository root, `python3 benchmarks/wlk/wasix_git.py` compares
one command per file with processing four files together. Both modes
write the objects and compare their identifiers against the exact bytes.
