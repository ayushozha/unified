# Run SandboxFusion Python requests on Unified

Install a release wheel of the [Python SDK](README.md) with its `fusion`
extra and set `WASMER_TEST_FILES` to the pinned fixture tree. Run examples
from this directory. Only package installation needs network access.

```sh
python -m pip install 'wasmer-rl[fusion]' --no-index --find-links /path/to/wheelhouse
python -m pytest -p no:cacheprovider tests/test_fusion.py
```

Use the [upstream Python request and response types](https://bytedance.github.io/SandboxFusion/docs/docs/how-to/python-sdk/).
The operator supplies the trusted image and digest. Each call creates a
new private workspace, boots a guest interpreter, and closes the sandbox.

```python
import os
from pathlib import Path
from sandbox_fusion import RunCodeRequest
from wasmer_rl.sandbox_fusion import PythonRunner

package = Path(os.environ["WASMER_TEST_FILES"]) / "examples/python--python@3.13.5.webc"
runner = PythonRunner(package.read_bytes(), "c03ebe0946e66edf598fd7a1f192101f60e4e9c0095aecd04e049989692bdcab")
result = runner.run(RunCodeRequest(language="python", code="print(int(input()) + 1)", stdin="41"))
assert result.status == "Success" and result.run_result.stdout == "42\n"
```

## Limits and results

- This adapter supports Python. It rejects other languages. No compiler
  runs, and `compile_result` is null. Nonzero exit codes are reported as
  failed jobs with a completed command. Check both status fields.
- The guest receives no host environment, host directories or network.
  `run_timeout` accepts a positive duration up to 60 seconds, rounded up
  to milliseconds. This command deadline excludes the time to open the
  sandbox, transfer files, and close the sandbox. Allow extra time on the client.
- Source is limited to 64 KiB, stdin to 1 MiB, and each output stream to
  1 MiB. Truncated output fails the job. Invalid UTF-8 in a stream is
  replaced on conversion to text. Use files to return exact bytes.
- Use canonical, relative paths in `files` and `fetch_files`. Encode each
  upload in base64. Combined path count is at most 32. Each transfer
  direction allows 512 KiB of file contents in total. Fetch runs for a
  successful exit. A transfer failure gives a generic sandbox error.
- Command limits do not cap memory use of the entire process tree. Use
  the adapter locally with controlled workloads.
