"""Check the rendered workloads and the finite request stream separately."""

import json
import os
import subprocess
from pathlib import Path

import pytest

CHART = Path(__file__).resolve().parent / "unified-worker"
IMAGE = "localhost/unified@sha256:" + "a" * 64


def render(tmp_path, **overrides):
    env = {"PATH": os.environ["PATH"], "HOME": str(tmp_path), "KUBECONFIG": str(tmp_path / "absent")}
    values = {"image": IMAGE, "inputSecret": "workload-input", "imagePullPolicy": "Never", **overrides}
    settings = tmp_path / "test-values.json"
    settings.write_text(json.dumps(values))
    return subprocess.run(
        ["helm", "template", "offline", CHART, "--values", settings],
        env=env,
        check=False,
        capture_output=True,
        text=True,
        timeout=30,
    )


def test_restricted_template(tmp_path):
    import yaml

    rendered = render(tmp_path, cpus=3, memory="5Gi", scratch="2Gi", deadlineSeconds=180)
    assert rendered.returncode == 0, rendered.stderr
    docs = {obj["kind"]: obj for obj in yaml.safe_load_all(rendered.stdout)}
    assert set(docs) == {"Job", "NetworkPolicy"}
    job = docs["Job"]["spec"]
    assert job["activeDeadlineSeconds"] == 180 and job["backoffLimit"] == 0
    labels = job["template"]["metadata"]["labels"]
    spec = job["template"]["spec"]
    assert spec["restartPolicy"] == "Never" and not spec["automountServiceAccountToken"]
    security = spec["securityContext"]
    assert (
        security["runAsNonRoot"]
        and security["runAsUser"] == security["runAsGroup"] == security["fsGroup"] > 0
    )
    assert security["seccompProfile"] == {"type": "RuntimeDefault"}
    [worker] = spec["containers"]
    assert worker["image"] == IMAGE and worker["imagePullPolicy"] == "Never"
    assert {item["name"]: item["value"] for item in worker["env"]} == {
        "UNIFIED_OMNI_FIXTURES": "/fixtures",
        "UNIFIED_OMNI_SCRATCH": "/tmp",
        "UNIFIED_INCIDENT_INPUT": "/input/requests.jsonl",
        "RAYON_NUM_THREADS": "3",
    }
    assert worker["resources"]["requests"] == worker["resources"]["limits"] == {"cpu": "3", "memory": "5Gi"}
    assert worker["securityContext"] == {
        "allowPrivilegeEscalation": False,
        "readOnlyRootFilesystem": True,
        "capabilities": {"drop": ["ALL"]},
    }
    mounts = {item["name"]: item for item in worker["volumeMounts"]}
    assert mounts["input"]["readOnly"] and mounts["scratch"]["mountPath"] == "/tmp"
    secret, scratch = spec["volumes"]
    assert secret["secret"]["secretName"] == "workload-input"
    assert secret["secret"]["defaultMode"] == 0o440
    assert secret["secret"]["items"] == [{"key": "requests.jsonl", "path": "requests.jsonl"}]
    assert scratch["emptyDir"] == {"sizeLimit": "2Gi"}
    policy = docs["NetworkPolicy"]["spec"]
    assert policy["podSelector"]["matchLabels"] == labels
    assert set(policy["policyTypes"]) == {"Ingress", "Egress"}
    assert policy["ingress"] == policy["egress"] == []


@pytest.mark.parametrize(
    "bad",
    [
        {"image": ""},
        {"image": "example/worker:latest"},
        {"inputSecret": ""},
        {"inputSecret": "bad/name"},
        {"scratch": "0Gi"},
        {"cpus": 0},
        {"memory": "0"},
        {"deadlineSeconds": -1},
        {"extraEnv": {"example": "value"}},
    ],
)
def test_invalid_job_values_fail_before_install(tmp_path, bad):
    result = render(tmp_path, **bad)
    assert result.returncode != 0 and "schema" in result.stderr.lower()


@pytest.mark.skipif("UNIFIED_INCIDENT_WORKER" not in os.environ, reason="requires local native worker")
def test_file_errors_and_unchanged_interactive_protocol(tmp_path):
    def run(path, data=b""):
        env = {k: os.environ[k] for k in ("UNIFIED_OMNI_FIXTURES", "RAYON_NUM_THREADS") if k in os.environ}
        if path is not None:
            env["UNIFIED_INCIDENT_INPUT"] = str(path)
        return subprocess.run(
            [os.environ["UNIFIED_INCIDENT_WORKER"], "--chronolab"],
            env=env,
            check=False,
            input=data,
            capture_output=True,
            timeout=180,
        )

    path = tmp_path / "requests.jsonl"
    assert run(path).returncode != 0
    path.touch()
    assert run(path).returncode != 0
    bad = b'["stats",null]\n["unknown","private-marker"]\n["stats",null]\n'
    path.write_bytes(bad)
    failed = run(path)
    assert failed.returncode != 0 and b"invalid batch request" in failed.stderr
    assert b"private-marker" not in failed.stderr + failed.stdout
    assert len(failed.stdout.splitlines()) == 2
    interactive = run(None, bad)
    assert interactive.returncode == 0
    ready, first, error, last = map(json.loads, interactive.stdout.splitlines())
    assert ready["ready"] and "error" in error and first["result"]["turns"] == last["result"]["turns"] == 0
