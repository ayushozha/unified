"""Generate a one-day test identity for the local WASIX network."""

import json
import subprocess
from ipaddress import IPv4Address
from pathlib import Path
from tempfile import TemporaryDirectory

CONFIG = """[req]
prompt = no
distinguished_name = dn
x509_extensions = ext
[dn]
CN = loopback.test
[ext]
subjectAltName = IP:{address}
basicConstraints = critical,CA:FALSE
keyUsage = critical,digitalSignature,keyEncipherment
extendedKeyUsage = serverAuth
subjectKeyIdentifier = hash
authorityKeyIdentifier = keyid:always
"""


def identity(address="127.0.0.1"):
    """Only pass this disposable fixture to an isolated test server."""
    with TemporaryDirectory() as temp:
        path = Path(temp)
        (path / "config").write_text(CONFIG.format(address=IPv4Address(address)))
        subprocess.run(
            [
                "openssl",
                "req",
                "-config",
                "config",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-x509",
                "-sha256",
                "-days",
                "1",
                "-keyout",
                "key.pem",
                "-out",
                "cert.pem",
            ],
            check=True,
            cwd=path,
            capture_output=True,
            timeout=20,
        )
        return {name: (path / name).read_text() for name in ("cert.pem", "key.pem")}


def payload(**items):
    return json.dumps({"identity": identity(), **items}).encode()
