# Credentialed reads for offline agents

The host maps a tool name to one fixed HTTPS GET, a credential resolver and a projection that chooses which fields the guest may receive. The guest supplies only the name. Its private Python environment has no network or workspace grant. The host grants exact tool names in the manifest, verifies the TLS peer and only then resolves the credential for that request.

Run this example in the SDK directory with the optimized package installed, OpenSSL available and `WASMER_TEST_FILES` set to the pinned fixtures. The test server listens only on loopback and creates its own temporary certificate and synthetic token.

```python
import os
import sys
from pathlib import Path

from wasmer_rl.credentials import AuthorizedGet, CredentialBroker
from wasmer_rl.monty import PACKAGE

sys.path.insert(0, "tests")
from credential_service import service

package = (Path(os.environ["WASMER_TEST_FILES"]) / PACKAGE).read_bytes()
with service() as peer:
    read = AuthorizedGet(
        peer.url + "/balance",
        credential=lambda: peer.token,
        project=lambda data: str(data["public"]).encode(),
        ca_pem=peer.ca,
    )
    broker = CredentialBroker(package, {"balance": read})
    code = "result = external_lookup('balance')"
    live = broker.run(code)
    assert live["reason"] == "exited" and live["result"] == b"17"
    assert broker.run(code, replay=live["tape"]) == live
    assert len(peer.requests) == 1
```

Use a trusted host credential store for the resolver. Set `kind="api_key"` for `X-API-Key` or use the default [bearer header](https://www.rfc-editor.org/rfc/rfc6750#section-2.1). The resolver must return a nonempty string of visible ASCII characters. The projection must return bytes and should return only explicitly approved fields. Omit `ca_pem` to use the default trust roots. The SDK uses [HTTPSConnection](https://docs.python.org/3/library/http.client.html#http.client.HTTPSConnection) without a proxy, redirect handler or cookie jar.

## Trust and limits

- Only register trusted, read-only resources. The host controls the path, port and credentials. Queries, user information, fragments and request bodies are refused. This interface does not support writes or automatic retries.
- The SDK requires a verified connection, HTTP 200 and uncompressed JSON no larger than 65,536 bytes. It rejects direct token reflections before and after projection and hides provider exceptions from the guest. A malicious provider could encode a secret in a different form. Trust the service, DNS, host and projection. Never log headers, unfiltered payloads or credentials.
- Default limits are one tool request, a 30 s guest deadline and a 5 s socket timeout. A synchronous host callback is responsible for its own overall deadline. Size and time limits for callbacks are separate from process memory limits.
- A tape contains projected replies and request digests. Keep it private and scoped to the authenticated tenant and service configuration. A tape does not prove its origin. Replay still checks current tool grants. The host must not mix recordings between tenants.

Run `python -m pytest tests/test_credentials.py tests/test_tool_grants.py` for the broker and manifest checks. On macOS run `python benchmarks/wlk/credential_broker.py` from the repository root. It compares fresh TLS connections and local replay.
