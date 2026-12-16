# AGT-25 · Credentials for fixed, approved host reads

Use named host services to perform TLS-verified reads for an offline Python guest. Inject the authorization header on the host and return only the projected bytes. The same path implements the approved gateway in AGT-08 and the credential handling required by SEC-09.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Use fresh commands, bounded replies and a new TLS connection for each call. | Rejected overlong and incomplete bodies and invalid projections. Measured the client and isolated loopback service in the same host process. Final physical footprint and RSS were 505,349,392 and 761,593,856 bytes, then 587,613,552 and 843,792,384 bytes. |
| Determinism and branch isolation | Record only approved results. Credential resolution and outgoing requests must stop on replay. | Changed the service data before replay. Confirmed identical responses with no request to the service. A revoked grant prevented disclosure of a previously recorded reply. |
| Security and escape surface | The guest cannot choose a destination, send a body or read host credentials. The service and host projection are trusted. | Tested both header formats, rotation, denied credentials, rejected TLS identity, redirection, token reflection, host exceptions and unchanged guest isolation. A malicious trusted endpoint could encode data in another form. |
| Cross platform parity | Use standard Python TLS and HTTP client support. | macOS arm64 with an ephemeral local test identity. No external API accounts or live customer credentials were used. Linux was not tested. |
| Compiler tier compatibility | No compiler changes. | Staged Python code loaded the optimized AGT-25a extension with its existing manifest enforcement. |
| Api and abi stability | Two optional SDK classes and support for more than one capability identifier in a benchmark record. | The Python 3.9 metadata test covered implicit, single and multiple capability identifiers. The SDK example contacted the service once, then replayed locally. |
| Hot path latency impact | One verified TLS handshake per live operation. Timings measure the request through the projected result inside the guest. | The baseline is a real authenticated call. Replay uses existing bytes and performs no handshake. Neither series includes guest startup in the warm time. Warm p50 / p95 / p99 were 1,333,000 / 1,606,375 / 1,738,917 ns, then 20,292 / 37,708 / 55,709 ns. Throughput was 737.23 and 46546.41 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 31 tests passed with the changed Python package and optimized native module.
- one TLS request and one confirmed replay.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Verified 96 host HTTPS requests and 96 matching offline replies. Checked that the synthetic token was absent from guest outputs, error streams and recordings.
- Two additional tests passed for a newly revoked permission and the default one-call budget.
- The record format test passed with Python 3.9.6.
- Ruff passed on the shared measurement helper.

Only host-approved HTTPS reads are supported. No credentials are passed to the guest. Direct reflections are checked, but returned fields still require a trusted projection. The host owns call deadlines and must keep tapes private and separate by tenant. No production egress, state-changing operation or general network policy was tested.
