"""Issue one offline worker license on the trusted issuer's machine using OpenSSL 3."""

import argparse
import os
import re
import subprocess
import tempfile
from pathlib import Path

PRODUCT = "unified-chronolab-v1"
# RFC 8410 Ed25519 SubjectPublicKeyInfo (OID 1.3.101.112 and a 32-byte bit string).
ED25519_SPKI = bytes.fromhex("302a300506032b6570032100")


def check_deployment(name):
    if not re.fullmatch(r"[a-zA-Z0-9._-]{1,64}", name):
        raise ValueError("use 1 to 64 ASCII letters, digits, dots, underscores or hyphens")
    return name


def issuer_key(public):
    der = subprocess.check_output(["openssl", "pkey", "-pubin", "-in", public, "-pubout", "-outform", "DER"])
    if not der.startswith(ED25519_SPKI) or len(der) != len(ED25519_SPKI) + 32:
        raise ValueError("expected an Ed25519 public key")
    return der[len(ED25519_SPKI) :].hex()


def issue(private, deployment, start, expires, output):
    check_deployment(deployment)
    if not 0 <= start < expires < 2**64:
        raise ValueError("invalid UTC validity interval")
    claims = f"{PRODUCT}\n{deployment}\n{start}\n{expires}\n".encode("ascii")
    with tempfile.TemporaryDirectory() as directory:
        message = Path(directory) / "claims"
        message.write_bytes(claims)
        signature = subprocess.check_output(
            ["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", private, "-in", message]
        )
    if len(signature) != 64:
        raise ValueError("expected an Ed25519 signature")
    fd = os.open(output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(claims + signature)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("private_key", type=Path)
    parser.add_argument("deployment")
    parser.add_argument("start", type=int, help="inclusive UTC Unix seconds")
    parser.add_argument("expires", type=int, help="exclusive UTC Unix seconds")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    issue(args.private_key, args.deployment, args.start, args.expires, args.output)
