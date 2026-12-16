#!/usr/bin/env python3
from __future__ import annotations
"""
Auto-generates `knowledge-base/index/` across `vendor/wasmer-engine` and `vendor/wasmer-next`.
Maps every crate, Rust source file, line count, function count, and blast-radius hazard flags.
"""

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
INDEX_DIR = ROOT / "knowledge-base" / "index"

FN_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?(?:async\s+)?(?:const\s+)?fn\s+([a-zA-Z0-9_]+)", re.MULTILINE)
PUB_FN_RE = re.compile(r"^\s*pub(?:\([^)]*\))?\s+(?:unsafe\s+)?(?:async\s+)?(?:const\s+)?fn\s+([a-zA-Z0-9_]+)", re.MULTILINE)

FLAG_RULES = [
    ("unsafe", re.compile(r"\bunsafe\b")),
    ("mmap-cow", re.compile(r"\b(?:mmap|mach_vm_remap|mach_vm_allocate|memfd_create|mprotect|vm_protect|UFFDIO)\b")),
    ("globals", re.compile(r"\b(?:VMGlobal|Global::new|as_u128_globals|set_global)\b")),
    ("tables", re.compile(r"\b(?:VMTable|TableElementBudget|max_table_elements|Table::new)\b")),
    ("dlopen", re.compile(r"\b(?:dl_open|dl_sym|DynamicLinker)\b")),
    ("asyncify", re.compile(r"\b(?:asyncify|stack_save|stack_restore)\b")),
    ("locks", re.compile(r"\b(?:Mutex|RwLock|parking_lot)\b")),
    ("panics", re.compile(r"\b(?:unwrap\(\)|expect\(|panic!\(|todo!\(|unimplemented!\()")),
]


def parse_crate_name(cargo_toml: Path) -> str | None:
    txt = cargo_toml.read_text(errors="replace")
    in_pkg = False
    for line in txt.splitlines():
        s = line.strip()
        if s.startswith("["):
            in_pkg = (s == "[package]")
            continue
        if in_pkg and s.startswith("name"):
            m = re.match(r'name\s*=\s*"([^"]+)"', s)
            if m:
                return m.group(1)
    return None


def first_doc_line(txt: str) -> str:
    for line in txt.splitlines()[:25]:
        s = line.strip()
        if s.startswith("//!") or s.startswith("///"):
            cleaned = s.lstrip("/!").strip()
            if cleaned:
                return cleaned[:110]
    return "—"


def discover_crates():
    crates = []
    for sub in ["vendor/wasmer-engine", "vendor/wasmer-next"]:
        base = ROOT / sub
        if not base.exists():
            continue
        for toml in sorted(base.rglob("Cargo.toml")):
            if "target/" in toml.as_posix() or "/tests/packages/" in toml.as_posix():
                continue
            name = parse_crate_name(toml)
            if not name or name == "wasmer-workspace":
                continue
            cdir = toml.parent
            src_dir = cdir / "src"
            rs_files = sorted(src_dir.rglob("*.rs")) if src_dir.exists() else sorted(cdir.glob("*.rs"))
            if not rs_files:
                continue
            crates.append((name, sub.split("/")[1], cdir, rs_files))
    return crates


def main():
    INDEX_DIR.mkdir(parents=True, exist_ok=True)
    crates = discover_crates()
    summary = []

    for crate_name, tree_name, cdir, rs_files in crates:
        slug = f"{tree_name}__{crate_name}"
        c_out_dir = INDEX_DIR / slug
        c_out_dir.mkdir(parents=True, exist_ok=True)

        tot_lines = 0
        tot_fns = 0
        tot_pub_fns = 0
        crate_flag_counts = {k: 0 for k, _ in FLAG_RULES}
        file_rows = []

        for rf in rs_files:
            txt = rf.read_text(errors="replace")
            lines = txt.count("\n") + 1
            fns = len(FN_RE.findall(txt))
            pub_fns = len(PUB_FN_RE.findall(txt))
            tot_lines += lines
            tot_fns += fns
            tot_pub_fns += pub_fns

            f_flags = []
            for fname, rx in FLAG_RULES:
                if rx.search(txt):
                    f_flags.append(fname)
                    crate_flag_counts[fname] += 1

            rel = rf.relative_to(cdir).as_posix()
            file_rows.append({
                "file": rel,
                "lines": lines,
                "fns": fns,
                "pub_fns": pub_fns,
                "flags": f_flags,
                "doc": first_doc_line(txt),
            })

        md = [
            f"# Crate Index: `{crate_name}` (`{cdir.relative_to(ROOT).as_posix()}`)",
            "",
            f"- **Source tree:** `{tree_name}` · **Files:** `{len(rs_files)}` · **Lines:** `{tot_lines}` · **Functions:** `{tot_fns}` (`{tot_pub_fns}` public)",
            "",
            "| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |",
            "| --- | ---: | ---: | --- | --- |",
        ]
        for r in file_rows:
            fl = ", ".join(f"`{x}`" for x in r["flags"]) if r["flags"] else "—"
            doc_safe = r["doc"].replace("|", "\\|")
            md.append(f"| `{r['file']}` | {r['lines']} | {r['fns']} ({r['pub_fns']}) | {fl} | {doc_safe} |")
        (c_out_dir / "README.md").write_text("\n".join(md) + "\n")

        summary.append({
            "slug": slug,
            "crate": crate_name,
            "tree": tree_name,
            "path": cdir.relative_to(ROOT).as_posix(),
            "files": len(rs_files),
            "lines": tot_lines,
            "fns": tot_fns,
            "pub_fns": tot_pub_fns,
            "flag_file_counts": crate_flag_counts,
        })

    top_md = [
        "# Generated Crate & Blast-Radius Flag Index",
        "",
        "> Auto-generated by `python3 tools/gen_index.py`. Do not edit by hand.",
        "",
        f"**Indexed Crates:** `{len(summary)}` · **Total Rust Lines:** `{sum(x['lines'] for x in summary):,}` · **Total Functions:** `{sum(x['fns'] for x in summary):,}`",
        "",
        "| Crate | Tree | Path | Files | Lines | Fns (`pub`) | `unsafe` files | `mmap-cow` | `globals` | `tables` | `dlopen` |",
        "| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |",
    ]
    for s in summary:
        fc = s["flag_file_counts"]
        top_md.append(
            f"| [{s['crate']}]({s['slug']}/README.md) | `{s['tree']}` | `{s['path']}` | {s['files']} | {s['lines']:,} | {s['fns']} ({s['pub_fns']}) | {fc['unsafe']} | {fc['mmap-cow']} | {fc['globals']} | {fc['tables']} | {fc['dlopen']} |"
        )
    (INDEX_DIR / "crates.md").write_text("\n".join(top_md) + "\n")
    (INDEX_DIR / "index.json").write_text(json.dumps({"crates": summary}, indent=2) + "\n")
    print(f"[gen_index] Indexed {len(summary)} crates ({sum(x['lines'] for x in summary):,} lines) -> {INDEX_DIR}")


if __name__ == "__main__":
    main()
