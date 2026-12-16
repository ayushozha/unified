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
