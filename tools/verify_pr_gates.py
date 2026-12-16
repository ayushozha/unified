#!/usr/bin/env python3
"""
Verifies all 5 mandatory PR Gates for a sub-feature `<ID>` before opening or merging a PR on `ayushozha/unified`.
Usage: python3 tools/verify_pr_gates.py CHK-02
"""

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

REQUIRED_BLAST_DIMS = [
    "memory_and_mmu_safety",
    "determinism_and_branch_isolation",
    "security_and_escape_surface",
    "cross_platform_parity",
    "compiler_tier_compatibility",
    "api_and_abi_stability",
    "hot_path_latency_impact",
    "clean_revertability",
]


def fail(msg: str):
    print(f"[GATE FAILED] {msg}", file=sys.stderr)
    sys.exit(1)


def main():
    if len(sys.argv) != 2:
        fail("Usage: python3 tools/verify_pr_gates.py <SUBFEATURE_ID>")
    sub_id = sys.argv[1].strip()
    rec_dir = ROOT / "records" / sub_id
    if not rec_dir.is_dir():
        fail(f"Missing record directory: {rec_dir}")

    # Gate 0: Upstream isolation check
    remotes = subprocess.check_output(["git", "-C", str(ROOT), "remote", "-v"]).decode()
    if "wasmerio/" in remotes.lower():
        fail("Forbidden wasmerio/* remote detected!")

    # Gate 1: Research doc
    r1 = rec_dir / "01-research.md"
    if not r1.is_file() or len(r1.read_text().strip()) < 300:
        fail(f"Gate 1 failed: {r1} missing or under 300 chars")

    # Gate 3: Experiment & Benchmark JSON
    r2 = rec_dir / "02-experiment-and-benchmark.json"
    if not r2.is_file():
        fail(f"Gate 3 failed: missing {r2}")
    exp = json.loads(r2.read_text())
    for req in ["schema_version", "subfeature_id", "capability_ids", "timestamp_utc", "hardware", "reproduce_command", "baseline_metrics", "candidate_metrics", "correctness_checks", "verdict"]:
        if req not in exp:
            fail(f"Gate 3 failed: missing '{req}' in {r2}")
    if exp["subfeature_id"] != sub_id:
        fail(f"Gate 3 failed: subfeature_id '{exp['subfeature_id']}' != '{sub_id}'")
    if exp["verdict"] != "PASS":
        fail(f"Gate 3 failed: experiment verdict is '{exp['verdict']}'")
    if not exp["correctness_checks"] or not all(c.get("passed") is True for c in exp["correctness_checks"]):
        fail("Gate 3 failed: one or more correctness_checks did not pass")

    # Gate 4: Blast-Radius Evaluation JSON + Markdown
    r3_json = rec_dir / "03-blast-radius.json"
    r3_md = rec_dir / "03-blast-radius.md"
    if not r3_json.is_file() or not r3_md.is_file():
        fail("Gate 4 failed: missing 03-blast-radius.json or 03-blast-radius.md")
    br = json.loads(r3_json.read_text())
    dims = br.get("dimensions", {})
    for d in REQUIRED_BLAST_DIMS:
        if d not in dims:
            fail(f"Gate 4 failed: missing blast-radius dimension '{d}'")
        if dims[d].get("status") not in ("SAFE", "MITIGATED"):
            fail(f"Gate 4 failed: dimension '{d}' has status '{dims[d].get('status')}'")
    if not br.get("regression_tests_run") or not all(t.get("passed") is True for t in br["regression_tests_run"]):
        fail("Gate 4 failed: regression_tests_run missing or failing")
    if br.get("approved_for_merge") is not True:
        fail("Gate 4 failed: approved_for_merge is not True")

    # Gate 5: Memory, Capability Count (no cut features!), Index & Changelog
    cap_file = ROOT / "knowledge-base" / "data" / "capabilities.json"
    if not cap_file.is_file():
        fail("Gate 5 failed: missing knowledge-base/data/capabilities.json")
    caps = json.loads(cap_file.read_text())
    if len(caps.get("capabilities", [])) < 273:
        fail(f"Gate 5 failed: capabilities count dropped below 273 ({len(caps.get('capabilities', []))}) — cutting features is forbidden!")
    if len(caps.get("benchmarks", [])) < 18:
        fail(f"Gate 5 failed: benchmarks count dropped below 18 ({len(caps.get('benchmarks', []))})!")
    if not (ROOT / "knowledge-base" / "index" / "crates.md").is_file():
        fail("Gate 5 failed: missing generated knowledge-base/index/crates.md")
    changelog = (ROOT / "knowledge-base" / "CHANGELOG.md").read_text()
    if sub_id not in changelog:
        fail(f"Gate 5 failed: '{sub_id}' not recorded in knowledge-base/CHANGELOG.md")

    print(f"[ALL 5 PR GATES PASSED] Sub-feature '{sub_id}' verified cleanly ({len(caps['capabilities'])} capabilities intact).")


if __name__ == "__main__":
    main()
