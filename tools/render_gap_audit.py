#!/usr/bin/env python3
"""
Renders `SPECIFICATION.md` and `knowledge-base/repo-gap-audit.md` directly from
`knowledge-base/data/capabilities.json` so Markdown tables and counts never drift from JSON truth.
"""

import collections
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CAP_JSON = ROOT / "knowledge-base" / "data" / "capabilities.json"

BASELINE = 220  # rows in the original specification, sections 1-13


def section_number(section):
    return int(section.split(".", 1)[0])


def market_map(data, by_sec):
    """The shared core and, per market, the sections it is built from."""
    names = {section_number(s): s for s in by_sec}
    core = ", ".join(str(n) for n in data.get("core_sections", []))
    lines = [
        "## How the sections fit together",
        "",
        f"Sections {core} are the shared core: one engine, one control plane, one plugin interface, one GPU interface and one event system. "
        "Every other section is a thin layer that reuses the core. A market is served by combining sections, not by building a separate product.",
        "",
        "| # | Market | Built from sections | Capabilities | Validated | Not started |",
        "| --- | --- | --- | ---: | ---: | ---: |",
    ]
    for m in data.get("markets", []):
        items = [c for n in m["sections"] for c in by_sec[names[n]]]
        done = sum(c["status"] == "Validated" for c in items)
        todo = sum(c["status"] == "Not Implemented" for c in items)
        lines.append(f"| {m['id']} | {m['name']} | {', '.join(str(n) for n in m['sections'])} | {len(items)} | {done} | {todo} |")
    return lines + [""]


STATUS_BADGE = {
    "Validated": "Validated",
    "Implemented": "Implemented",
    "Needs Fixing": "Needs Fixing",
    "Partially Implemented": "Partially Implemented",
    "Not Implemented": "Not Implemented",
}


def main():
    data = json.loads(CAP_JSON.read_text())
    caps = data["capabilities"]
    benches = data["benchmarks"]

    by_sec = collections.OrderedDict()
    status_counts = collections.Counter()
    sec_status = collections.defaultdict(collections.Counter)

    for c in caps:
        by_sec.setdefault(c["section"], []).append(c)
        status_counts[c["status"]] += 1
        sec_status[c["section"]][c["status"]] += 1

    # 1. Render SPECIFICATION.md
    spec_lines = [
        "# Wasmer 8 — Unified Execution Infrastructure Master Specification",
        "",
        f"**Total Capabilities Tracked:** `{len(caps)}` (`{BASELINE}` baseline + `{len(caps) - BASELINE}` extended, zero features cut) · **Benchmark Suites:** `{len(benches)}` · **Last Updated:** `{data['updated_at_utc']}`",
        "",
        "> Machine-readable source of truth: [`knowledge-base/data/capabilities.json`](knowledge-base/data/capabilities.json). Re-render with `python3 tools/render_gap_audit.py`.",
        "",
    ]
    if data.get("markets"):
        spec_lines += market_map(data, by_sec)
    for sec, items in by_sec.items():
        spec_lines.append(f"## {sec}")
        spec_lines.append("")
        spec_lines.append("| ID | Capability | Requirement | Priority | Tier | Current Status |")
        spec_lines.append("| --- | --- | --- | --- | --- | --- |")
        for c in items:
            spec_lines.append(
                f"| `{c['id']}` | **{c['title']}** | {c['description']} | `{c['priority']}` | `{c['tier']}` | **{c['status']}** |"
            )
        spec_lines.append("")

    spec_lines.append("## Benchmark & Validation Suites")
    spec_lines.append("")
    spec_lines.append("| ID | Benchmark | What It Proves | Competitors | Status | Path |")
    spec_lines.append("| --- | --- | --- | --- | --- | --- |")
    for b in benches:
        spec_lines.append(
            f"| `{b['id']}` | **{b['name']}** | {b['proves']} | {b['competitors']} | **{b['status']}** | `{b['path']}` |"
        )
    (ROOT / "SPECIFICATION.md").write_text("\n".join(spec_lines) + "\n")

    # 2. Render knowledge-base/repo-gap-audit.md
    statuses = ["Validated", "Implemented", "Needs Fixing", "Partially Implemented", "Not Implemented"]
    audit_lines = [
        "# Repository-Level 5-Status Gap Analysis (`vendor/wasmer-engine` + `vendor/wasmer-next`)",
        "",
        f"**Audited Baseline:** `wasmer-engine 17118add9a` + `wasmer-next c460f4a6c5` · **Updated:** `{data['updated_at_utc']}`",
        "",
        "## 1. Executive Summary by Status",
        "",
        "| Status | Count | Share | Meaning |",
        "| --- | ---: | ---: | --- |",
        f"| **Validated** | `{status_counts['Validated']}` | `{status_counts['Validated']*100/len(caps):.1f}%` | Implemented AND verified with reproducible measured benchmarks/parity tests in `benchmarks/` or `records/`. |",
        f"| **Implemented** | `{status_counts['Implemented']}` | `{status_counts['Implemented']*100/len(caps):.1f}%` | Present in `vendor/wasmer-engine` or `vendor/wasmer-next`, needs integration/benchmark validation. |",
        f"| **Needs Fixing** | `{status_counts['Needs Fixing']}` | `{status_counts['Needs Fixing']*100/len(caps):.1f}%` | Exists but hits a confirmed performance, scaling, or correctness bug documented in `blast-radius-and-edge-cases.md`. |",
        f"| **Partially Implemented** | `{status_counts['Partially Implemented']}` | `{status_counts['Partially Implemented']*100/len(caps):.1f}%` | Foundation exists (e.g., macOS-only or prototype-only), missing production cross-platform or dynamic-linking pieces. |",
        f"| **Not Implemented** | `{status_counts['Not Implemented']}` | `{status_counts['Not Implemented']*100/len(caps):.1f}%` | Clean-sheet engineering required via upcoming atomic sub-feature PRs. |",
        f"| **TOTAL** | **`{len(caps)}`** | `100.0%` | Complete unified roadmap (zero features cut). |",
        "",
        "## 2. Breakdown by Subsystem Section",
        "",
        "| Section | Total | Validated | Implemented | Needs Fixing | Partial | Not Impl |",
        "| --- | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for sec, items in by_sec.items():
        sc = sec_status[sec]
        audit_lines.append(
            f"| {sec} | **{len(items)}** | {sc['Validated']} | {sc['Implemented']} | {sc['Needs Fixing']} | {sc['Partially Implemented']} | {sc['Not Implemented']} |"
        )
    audit_lines.append("")
    audit_lines.append("## 3. Line-by-Line Repository Evidence & Remaining Gap Register")
    audit_lines.append("")

    for sec, items in by_sec.items():
        audit_lines.append(f"### {sec}")
        audit_lines.append("")
        audit_lines.append("| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |")
        audit_lines.append("| --- | --- | --- | --- | --- | --- |")
        for c in items:
            locs = ", ".join(f"`{x}`" for x in (c["code_locations"] + c["evidence"])[:3]) or "—"
            audit_lines.append(
                f"| `{c['id']}` | {c['title']} | `{c['tier']}` | **{c['status']}** | {locs} | {c['gaps']} |"
            )
        audit_lines.append("")

    (ROOT / "knowledge-base" / "repo-gap-audit.md").write_text("\n".join(audit_lines) + "\n")
    print(f"[render_gap_audit] Rendered {len(caps)} capabilities & {len(benches)} benchmarks -> SPECIFICATION.md + knowledge-base/repo-gap-audit.md")
    print("Status breakdown:", dict(status_counts))


if __name__ == "__main__":
    main()
