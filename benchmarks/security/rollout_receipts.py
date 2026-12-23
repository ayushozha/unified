"""Time SEC-21 rollout receipts and check one with a separate implementation.

Run on macOS after building the example:

    cd vendor/wasmer-next && cargo +nightly build --release --locked -p wasmer-world \\
        --features receipts --example receipt_bench
    lockf -k ~/.local/share/unified-ci/timing.lock python3 \\
        benchmarks/security/rollout_receipts.py --bin <receipt_bench> --out results.json

Each round is a fresh process. The report keeps every round and the median of each
percentile. The check shares no code with the Rust crates: Python rebuilds the hash chain
from the published layout and OpenSSL verifies the Ed25519 signature.
"""

import argparse
import base64
import hashlib
import json
import os
import statistics
import struct
import subprocess
import tempfile
from pathlib import Path

# RFC 8410 SubjectPublicKeyInfo header for an Ed25519 key.
SPKI = bytes.fromhex("302a300506032b6570032100")


def sized(data):
    return struct.pack("<Q", len(data)) + data


def check(sample, openssl):
    """Return named results for one receipt, from its transcript and module bytes."""
    envelope = json.loads(sample["envelope"])
    payload = base64.b64decode(envelope["payload"], validate=True)
    kind = envelope["payloadType"].encode()
    signed = b"DSSEv1 %d %s %d %s" % (len(kind), kind, len(payload), payload)
    with tempfile.TemporaryDirectory() as folder:
        base = Path(folder)
        (base / "key.der").write_bytes(SPKI + bytes.fromhex(sample["public_key"]))
        (base / "sig").write_bytes(base64.b64decode(envelope["signatures"][0]["sig"]))

        def signature_valid(message):
            (base / "message").write_bytes(message)
            command = [openssl, "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                       "-inkey", base / "key.der", "-in", base / "message", "-sigfile", base / "sig"]
            return subprocess.run(command, capture_output=True).returncode == 0

        valid, altered = signature_valid(signed), signature_valid(signed + b" ")

    statement = json.loads(payload)
    claim = statement["predicate"]
    module = statement["subject"][0]["digest"]["sha256"]
    head = hashlib.sha256(
        b"wlk-rollout-chain-v1\0" + bytes.fromhex(module) + bytes.fromhex(claim["verifier"]["sha256"])
        + sized(claim["engine"].encode())
        + struct.pack("<IQQ", claim["memoryPages"], int(claim["fuelPerCall"]), int(claim["seed"]))
        + sized(struct.pack("<i", sample["observation"]))
    ).digest()
    total = 0.0
    for i, (action, observation, reward, terminated, truncated) in enumerate(sample["steps"]):
        head = hashlib.sha256(
            head + struct.pack("<Q", i) + sized(struct.pack("<i", action))
            + sized(struct.pack("<i", observation)) + struct.pack("<dB", reward, terminated | truncated << 1)
        ).digest()
        total += reward
    return {
        "openssl_accepts_signature": valid,
        "openssl_refuses_altered_payload": not altered,
        "python_chain_matches": head.hex() == claim["chain"],
        "python_reward_matches": struct.pack(">d", total).hex() == claim["rewardBits"],
        "module_digest_matches": hashlib.sha256(bytes.fromhex(sample["wasm"])).hexdigest() == module,
        "step_count_matches": str(len(sample["steps"])) == claim["steps"],
    }


def openssl_speed(openssl):
    """Operations per second of OpenSSL's own Ed25519 on this machine."""
    output = subprocess.run([openssl, "speed", "-seconds", "2", "ed25519"],
                            capture_output=True, text=True, check=True).stdout
    line = next(line for line in output.splitlines() if "(Ed25519)" in line)
    sign, verify = line.split()[-2:]
    return {"sign_per_second": float(sign), "verify_per_second": float(verify)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--bin", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--rounds", type=int, default=5)
    parser.add_argument("--episodes", type=int, default=3000)
    parser.add_argument("--openssl", default="/opt/homebrew/bin/openssl")
    args = parser.parse_args()

    load = [os.getloadavg()[0]]
    rounds = []
    for _ in range(args.rounds):
        output = subprocess.run([args.bin, str(args.episodes)], capture_output=True, text=True, check=True)
        rounds.append(json.loads(output.stdout))
        load.append(os.getloadavg()[0])
    samples = [r.pop("sample") for r in rounds]
    checks = check(samples[0], args.openssl)
    checks["same_envelope_in_every_process"] = all(s == samples[0] for s in samples)

    def median(*path):
        values = []
        for value in rounds:
            for key in path:
                value = value[key]
            values.append(value)
        return statistics.median(values)

    first = rounds[0]
    result = {
        "load_1min": [round(value, 2) for value in load],
        "median_steps_per_second": {k: median("steps_per_second", k) for k in first["steps_per_second"]},
        "median_latency": {
            name: {k: median("latency", name, k) for k in values} for name, values in first["latency"].items()
        },
        "openssl_speed": openssl_speed(args.openssl),
        "checks": checks,
        "rounds": rounds,
    }
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({k: v for k, v in result.items() if k != "rounds"}, indent=2))
    if not all(checks.values()):
        raise SystemExit("independent check failed")


if __name__ == "__main__":
    main()
