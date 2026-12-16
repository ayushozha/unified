#!/usr/bin/env python3
"""Release tooling for the Wasmer and WLK crate families.

Two families are released independently:

- `wasmer`: the root workspace and the submodule crates (`lib/gui`, `lib/media`,
  `lib/napi`, and the `lib/webgpu` workspace), one lockstep version
  (`[workspace.package] version`, tags `vX.Y.Z`). Crates still on 0.x use the
  derived version `0.<major * 100 + minor>.<patch>`.
- `wlk`: the sealed `wlk/` workspace, its own lockstep version (tags `wlk-vX.Y.Z`).

A submodule can instead be released from its own repository: mark it EXTERNAL in
SUBMODULES. Like the engine, its crates are then never edited, versioned or
published here.

Subcommands (see docs/workflows/release.md):

    plan     print versions, publish order and what blocks publishing
    trusted-publishing
             list the crates not on crates.io yet and the Trusted Publishing config
    sync     write version requirements on internal path dependencies, and with
             --engine-version on the engine's Git dependencies
    prepare  bump versions, changelog and lockfiles; open the release PR
    tag      tag a merged release commit
    publish  publish the family's crates to crates.io in dependency order

Nothing is pushed, tagged or published without the explicit flag that asks for it.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import datetime
import io
import difflib
import json
import math
import os
import re
import subprocess
import sys
import tarfile
import time
import tomllib
import urllib.error
import urllib.request
from collections import deque
from dataclasses import dataclass, field
from email.utils import parsedate_to_datetime
from graphlib import TopologicalSorter
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
USER_AGENT = "wasmer-release-script (https://github.com/wasmerio)"

# Engine crates come from wasmerio/wasmer-engine (formerly wasmer-runtime) as Git
# dependencies. Their caret requirement starts at a published version: `sync --engine-version`
# sets it after checking crates.io, because old wasmerio/wasmer releases own the
# same crate names (`wasmer-types` 7.5.0 exists).
ENGINE_SOURCES = ("github.com/wasmerio/wasmer-runtime", "github.com/wasmerio/wasmer-engine")
ENGINE_API_CRATE = "wasmer-engine"

# Trusted Publishing: what a crate's crates.io config must name (besides the repository).
TRUSTED_WORKFLOW = "release-crates.yml"
TRUSTED_ENVIRONMENT = "crates-io"

# Extra features a crate needs to build standalone during `cargo publish` verification.
PUBLISH_FEATURES = {
    "wasmer-cli": ["cranelift"],
}

DEP_SECTION = re.compile(r"^\[(?:.*\.)?(dependencies|dev-dependencies|build-dependencies)\]\s*$")
DEP_LINE = re.compile(r"^(\s*)([A-Za-z0-9_-]+)(\s*=\s*)(.*)$")
VERSION_KEY = re.compile(r'version\s*=\s*"[^"]*"')
PACKAGE_KEY = re.compile(r'package\s*=\s*"([^"]+)"')
SEMVER = re.compile(r"^(\d+)\.(\d+)\.(\d+)(-[0-9A-Za-z.-]+)?$")


@dataclass
class Family:
    name: str
    workspaces: list[str]  # publish order between workspaces
    version_manifest: str  # holds [workspace.package] version
    tag_prefix: str
    branch_prefix: str
    changelog: str
    changelog_paths: list[str]
    derived_versions: bool
    title: str


FAMILIES = {
    "wasmer": Family(
        name="wasmer",
        workspaces=["."],
        version_manifest="Cargo.toml",
        tag_prefix="v",
        branch_prefix="release-",
        changelog="CHANGELOG.md",
        changelog_paths=[],
        derived_versions=True,
        title="Wasmer",
    ),
    "wlk": Family(
        name="wlk",
        workspaces=["wlk"],
        version_manifest="wlk/Cargo.toml",
        tag_prefix="wlk-v",
        # Not `release-*`: build.yml runs the full release matrix for those branches.
        branch_prefix="wlk-release-",
        changelog="wlk/CHANGELOG.md",
        changelog_paths=["wlk"],
        derived_versions=False,
        title="WLK",
    ),
}

EXTERNAL = "external"  # Crate.family of an externally released crate

# Submodules that Cargo needs to load the root workspace, and who releases their
# crates: a family (versioned, committed on a release branch in the submodule's
# repository, and published with it), or EXTERNAL (released from its own repository;
# never edited here, and its dependents wait for it on crates.io).
SUBMODULES = {
    "lib/gui": "wasmer",
    "lib/media": "wasmer",
    "lib/napi": "wasmer",
    "lib/webgpu": "wasmer",
}
# Submodules that are a Cargo workspace of their own rather than root members.
SUBMODULE_WORKSPACES = ("lib/webgpu",)
REQUIRED_SUBMODULES = tuple(SUBMODULES)
EXTERNAL_DIRS = tuple(d for d, owner in SUBMODULES.items() if owner == EXTERNAL)
EXTERNAL_WORKSPACES = tuple(ws for ws in SUBMODULE_WORKSPACES if SUBMODULES[ws] == EXTERNAL)
for _ws in SUBMODULE_WORKSPACES:
    if SUBMODULES[_ws] != EXTERNAL:
        FAMILIES[SUBMODULES[_ws]].workspaces.append(_ws)
# Crates whose verification build cannot run in a plain checkout (Dawn).
NO_VERIFY = {"wasmer-webgpu"}


@dataclass
class Crate:
    name: str
    version: str
    manifest: Path
    publishable: bool
    workspace: str
    family: str  # a FAMILIES key, or EXTERNAL
    deps: list[dict] = field(default_factory=list)
    missing_metadata: list[str] = field(default_factory=list)  # crates.io rejects these


# --------------------------------------------------------------------------- helpers


def log(msg: str = "") -> None:
    print(msg, flush=True)


def die(msg: str) -> None:
    print(f"error: {msg}", file=sys.stderr)
    sys.exit(1)


def run(cmd: list[str], cwd: Path = ROOT, check: bool = True, capture: bool = True, env=None) -> str:
    log(f"$ {' '.join(cmd)}" + (f"   (in {cwd.relative_to(ROOT) or '.'})" if cwd != ROOT else ""))
    res = subprocess.run(cmd, cwd=cwd, text=True, capture_output=capture, env=env)
    if check and res.returncode != 0:
        if capture:
            sys.stderr.write(res.stdout + res.stderr)
        die(f"command failed ({res.returncode}): {' '.join(cmd)}")
    return (res.stdout or "") if capture else ""


def git(*args: str, cwd: Path = ROOT, check: bool = True) -> str:
    res = subprocess.run(["git", *args], cwd=cwd, text=True, capture_output=True)
    if check and res.returncode != 0:
        die(f"git {' '.join(args)} failed: {res.stderr.strip()}")
    return res.stdout.strip()


def derived(version: str) -> str:
    m = SEMVER.match(version)
    if not m:
        die(f"not a semver version: {version}")
    major, minor, patch, pre = m.groups()
    return f"0.{int(major) * 100 + int(minor)}.{patch}{pre or ''}"


def is_prerelease(version: str) -> bool:
    return "-" in version


def repo_slug() -> str:
    """The GitHub repository releases go to; never hard-coded."""
    if os.environ.get("GITHUB_REPOSITORY"):
        return os.environ["GITHUB_REPOSITORY"]
    out = subprocess.run(
        ["gh", "repo", "view", "--json", "nameWithOwner", "-q", ".nameWithOwner"],
        cwd=ROOT, text=True, capture_output=True,
    )
    if out.returncode == 0 and out.stdout.strip():
        return out.stdout.strip()
    url = git("remote", "get-url", "origin")
    m = re.search(r"github\.com[:/]([^/]+/[^/.]+?)(?:\.git)?$", url)
    if not m:
        die(f"cannot derive the GitHub repository from origin {url}")
    return m.group(1)


_crates_io_cache: dict[tuple[str, str], bool] = {}


def on_crates_io(name: str, version: str, *, refresh: bool = False) -> bool:
    key = (name, version)
    if refresh or key not in _crates_io_cache:
        req = urllib.request.Request(
            f"https://crates.io/api/v1/crates/{name}/{version}", headers={"User-Agent": USER_AGENT}
        )
        try:
            with urllib.request.urlopen(req, timeout=30) as resp:
                _crates_io_cache[key] = resp.status == 200
        except urllib.error.HTTPError as err:
            if err.code != 404:
                die(f"crates.io lookup of {name}@{version} failed: {err}")
            _crates_io_cache[key] = False
    return _crates_io_cache[key]


def prefetch(pairs) -> None:
    """Look up many crate versions on crates.io concurrently (fills the cache)."""
    todo = sorted({p for p in pairs if p not in _crates_io_cache})
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        list(pool.map(lambda p: on_crates_io(*p), todo))


_tags: set[str] | None = None


def released_here(fam: Family, version: str) -> bool:
    """Whether this repository released `version` of the family (its tag exists).
    A version on crates.io without that tag belongs to an older wasmerio/wasmer
    release of the same crate name and must never be required."""
    global _tags
    if _tags is None:
        _tags = set(git("tag", "--list").split())
    return fam.tag_prefix + version in _tags


def ours(c: "Crate") -> bool:
    """Whether a requirement may name `c`'s version: it is not on crates.io, or this
    repository released it."""
    return c.family in FAMILIES and (
        not on_crates_io(c.name, c.version) or released_here(FAMILIES[c.family], c.version))


def published_engine_rev(version: str) -> str:
    """The wasmer-engine commit crates.io's `wasmer-engine` `version` was packaged from."""
    url = f"https://static.crates.io/crates/{ENGINE_API_CRATE}/{ENGINE_API_CRATE}-{version}.crate"
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(req, timeout=60) as resp:
        data = resp.read()
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        member = tar.extractfile(f"{ENGINE_API_CRATE}-{version}/.cargo_vcs_info.json")
        if member is None:
            die(f"{ENGINE_API_CRATE} {version} has no .cargo_vcs_info.json")
        return json.load(member)["git"]["sha1"]


def crates_io_get(path: str) -> tuple[int, dict]:
    """GET from the public crates.io API, without credentials."""
    req = urllib.request.Request(f"https://crates.io/api/v1/{path}", headers={"User-Agent": USER_AGENT})
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return resp.status, json.load(resp)
    except urllib.error.HTTPError as err:
        try:
            return err.code, json.load(err)
        except ValueError:
            return err.code, {}


def crate_exists(name: str) -> bool:
    status, _ = crates_io_get(f"crates/{name}")
    if status not in (200, 404):
        die(f"crates.io lookup of {name} failed: HTTP {status}")
    return status == 200


def prerelease_key(pre: str | None) -> tuple:
    """Compare numeric SemVer pre-release identifiers numerically."""
    return tuple((0, int(part)) if part.isdigit() else (1, part)
                 for part in pre.split(".")) if pre else ()


def matches(req: str, version: str) -> bool:
    """Whether `version` satisfies a Cargo requirement (the comparators Cargo
    manifests use; a pre-release matches only a comparator on the same x.y.z)."""
    m = SEMVER.match(version)
    if not m:
        return False
    v = tuple(int(x) for x in m.groups()[:3])
    pre = m.group(4)[1:] if m.group(4) else None
    pre_ok = pre is None
    for comp in filter(None, (c.strip() for c in req.split(","))):
        if comp == "*":
            continue
        op, raw = re.match(r"^(=|\^|~|>=|<=|>|<)?\s*(.*)$", comp).groups()
        parts = raw.split("-", 1)[0].split(".")
        nums = [int(x) for x in parts if x not in ("*", "x")]
        b = tuple(nums + [0] * (3 - len(nums)))
        bpre = raw.split("-", 1)[1] if "-" in raw else None
        if pre and bpre and b == v:
            pre_ok = True
        key = (v, pre is None, prerelease_key(pre))
        bkey = (b, bpre is None, prerelease_key(bpre))
        if op in (None, "^"):
            n = len(nums)
            upper = ((b[0] + 1, 0, 0) if b[0] or n == 1 else
                     (0, b[1] + 1, 0) if b[1] or n == 2 else (0, 0, b[2] + 1))
            ok = key >= bkey and v < upper
        elif op == "~":
            upper = (b[0] + 1, 0, 0) if len(nums) == 1 else (b[0], b[1] + 1, 0)
            ok = key >= bkey and v < upper
        elif op == "=":
            ok = v[:len(nums)] == b[:len(nums)] and (len(nums) < 3 or pre == bpre)
        else:
            ok = {">=": key >= bkey, ">": key > bkey, "<=": key <= bkey, "<": key < bkey}[op]
        if not ok:
            return False
    return pre_ok


def req_version(req: str) -> str:
    """The lowest version an exact or caret requirement names (`0.705` -> `0.705.0`),
    for availability checks."""
    v = req.split(",")[0].strip().lstrip("=^~ ")
    core, sep, pre = v.partition("-")
    parts = core.split(".")
    return ".".join(parts + ["0"] * (3 - len(parts))) + sep + pre


# --------------------------------------------------------------------------- discovery


def check_submodules() -> None:
    missing = [p for p in REQUIRED_SUBMODULES if not (ROOT / p / "Cargo.toml").exists()]
    if missing:
        die(
            "submodules not checked out: "
            + ", ".join(missing)
            + "\n  git submodule update --init -- " + " ".join(REQUIRED_SUBMODULES)
        )


def cargo_metadata(workspace: str) -> dict:
    out = run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=ROOT / workspace,
    )
    return json.loads(out)


def is_external(path: Path) -> bool:
    try:
        rel = path.resolve().relative_to(ROOT).as_posix()
    except ValueError:
        return False
    return any(rel == d or rel.startswith(d + "/") for d in EXTERNAL_DIRS)


def discover(family_names=("wasmer", "wlk")) -> dict[str, Crate]:
    """The families' crates, plus (with `wasmer`) the crates of EXTERNAL submodules."""
    workspaces = [(ws, name) for name in family_names for ws in FAMILIES[name].workspaces]
    if "wasmer" in family_names:
        check_submodules()
        workspaces += [(ws, EXTERNAL) for ws in EXTERNAL_WORKSPACES]
    crates: dict[str, Crate] = {}
    for ws, fam_name in workspaces:
        meta = cargo_metadata(ws)
        members = set(meta["workspace_members"])
        for pkg in meta["packages"]:
            if pkg["id"] not in members or pkg["name"] in crates:
                continue
            manifest = Path(pkg["manifest_path"])
            crates[pkg["name"]] = Crate(
                name=pkg["name"],
                version=pkg["version"],
                manifest=manifest,
                publishable=pkg["publish"] != [],
                workspace=ws,
                family=EXTERNAL if is_external(manifest) else fam_name,
                deps=pkg["dependencies"],
                missing_metadata=[
                    key for key, present in (
                        ("license", pkg.get("license") or pkg.get("license_file")),
                        ("description", pkg.get("description")),
                    ) if not present
                ],
            )
    return crates


def locked_engine() -> tuple[str, str] | None:
    """(version, Git revision) of the engine in Cargo.lock. Only checked, never used
    as a requirement."""
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    for pkg in lock["package"]:
        src = pkg.get("source", "")
        if pkg["name"] == ENGINE_API_CRATE and any(s in src for s in ENGINE_SOURCES):
            return pkg["version"], src.split("#")[-1]
    return None


def root_engine_requirement() -> str | None:
    """The engine requirement the root manifest names (`8.0.0-alpha.1`), which `sync`
    carries to the engine dependencies of the other manifests (lib/webgpu)."""
    deps = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["dependencies"]
    spec = deps.get(ENGINE_API_CRATE)
    return spec.get("version") if isinstance(spec, dict) else None


def is_engine(dep: dict) -> bool:
    return any(s in (dep.get("source") or "") for s in ENGINE_SOURCES)


def engine_crates() -> set[str]:
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    return {
        p["name"] for p in lock["package"] if any(s in p.get("source", "") for s in ENGINE_SOURCES)
    }


def engine_rev(lockfile: Path) -> str | None:
    if not lockfile.exists():
        return None
    for pkg in tomllib.loads(lockfile.read_text())["package"]:
        src = pkg.get("source", "")
        if pkg["name"] == ENGINE_API_CRATE and any(s in src for s in ENGINE_SOURCES):
            return src.split("#")[-1]
    return None


def align_engine(ws: str) -> None:
    """Lock a secondary workspace (lib/webgpu) to the engine revision the root
    workspace builds, so every Wasmer crate is built against one engine."""
    want = engine_rev(ROOT / "Cargo.lock")
    have = engine_rev(ROOT / ws / "Cargo.lock")
    if want and have and want != have:
        run(["cargo", "update", "-p", ENGINE_API_CRATE, "--precise", want], cwd=ROOT / ws, capture=False)


def family_version(fam: Family) -> str:
    data = tomllib.loads((ROOT / fam.version_manifest).read_text())
    return data["workspace"]["package"]["version"]


def manifests() -> list[Path]:
    """Every manifest whose dependency requirements the release keeps in sync: all
    but the EXTERNAL submodules', which their own repositories maintain."""
    skip = {"target", "node_modules", ".git", "upstream", "wasmer-test-files", "quickjs", "v8"}
    found = []
    for dirpath, dirnames, filenames in os.walk(ROOT):
        dirnames[:] = [
            d for d in dirnames
            if d not in skip and not d.startswith(".") and not is_external(Path(dirpath) / d)
        ]
        for f in filenames:
            if f in ("Cargo.toml", "Cargo.standalone.toml"):
                found.append(Path(dirpath) / f)
    return sorted(found)


# --------------------------------------------------------------------------- editing


def requirements(crates: dict[str, Crate], file_family: str | None,
                 everything: bool = False) -> dict[str, str]:
    """Version requirement for every family crate a manifest of `file_family` may
    require: exact within a family, caret across families. A version that crates.io
    has from an older wasmerio/wasmer release is left out (see `ours`). `everything`
    (dry runs only) includes those and the external crates, which are patched in from
    this checkout. The engine is never included: see `sync --engine-version`."""
    mine = [c for c in crates.values() if c.publishable and c.family in FAMILIES]
    prefetch((c.name, c.version) for c in mine)
    reqs = {}
    for c in crates.values():
        if c.family == EXTERNAL:
            if everything:
                reqs[c.name] = c.version
        elif c.publishable and (everything or ours(c)):
            reqs[c.name] = f"={c.version}" if c.family == file_family else c.version
    return reqs


def family_of(path: Path) -> str | None:
    rel = path.relative_to(ROOT).as_posix()
    if rel.startswith("wlk/"):
        return "wlk"
    return "wasmer"


def sync_text(text: str, reqs: dict[str, str]) -> str:
    """Set `version` on every local (path/git) dependency of a managed crate.

    Dev-dependencies are left alone unless they already carry a version: Cargo
    strips path-only dev-dependencies on publish, which keeps dev cycles legal.
    """
    out = []
    section = None
    for line in text.splitlines(keepends=True):
        stripped = line.strip()
        if stripped.startswith("["):
            m = DEP_SECTION.match(stripped)
            section = m.group(1) if m else None
            out.append(line)
            continue
        m = DEP_LINE.match(line.rstrip("\n"))
        if section is None or not m or stripped.startswith("#"):
            out.append(line)
            continue
        indent, key, eq, value = m.groups()
        if key.endswith(".workspace") or "." in key:
            out.append(line)
            continue
        newline = "\n" if line.endswith("\n") else ""
        if value.startswith("{"):
            pm = PACKAGE_KEY.search(value)
            name = pm.group(1) if pm else key
            if name not in reqs or re.search(r"workspace\s*=\s*true", value):
                out.append(line)
                continue
            local = re.search(r"\b(path|git)\s*=", value)
            has_version = VERSION_KEY.search(value)
            if section == "dev-dependencies" and not has_version:
                out.append(line)
                continue
            if not local and not has_version:
                out.append(line)
                continue
            new = f'version = "{reqs[name]}"'
            if has_version:
                value = VERSION_KEY.sub(new, value, count=1)
            else:
                value = re.sub(r"^\{\s*", "{ " + new + ", ", value, count=1)
            out.append(f"{indent}{key}{eq}{value}{newline}")
        elif value.startswith('"') and key in reqs:
            out.append(f'{indent}{key}{eq}"{reqs[key]}"{newline}')
        else:
            out.append(line)
    return "".join(out)


def set_package_version(text: str, old_new: dict[str, str]) -> str:
    """Rewrite `version = "OLD"` in [package] / [workspace.package] sections."""
    out = []
    section = None
    for line in text.splitlines(keepends=True):
        stripped = line.strip()
        if stripped.startswith("["):
            section = stripped
        m = re.match(r'^(version\s*=\s*")([^"]+)(".*)$', stripped)
        if m and section in ("[package]", "[workspace.package]") and m.group(2) in old_new:
            line = line.replace(f'"{m.group(2)}"', f'"{old_new[m.group(2)]}"', 1)
        out.append(line)
    return "".join(out)


def plan_bump(fam: Family, crates: dict[str, Crate], new: str) -> dict[Path, str]:
    """New contents of every manifest whose package or workspace version changes."""
    old = family_version(fam)
    mapping = {old: new}
    if fam.derived_versions:
        mapping[derived(old)] = derived(new)
    changes: dict[Path, str] = {}

    def edit(path: Path, local_map: dict[str, str]) -> None:
        text = changes.get(path, path.read_text())
        changes[path] = set_package_version(text, local_map)

    edit(ROOT / fam.version_manifest, {old: new})
    for c in crates.values():
        if c.family != fam.name:
            continue
        text = c.manifest.read_text()
        explicit = re.search(r'^\[package\][^\[]*?^version\s*=\s*"([^"]+)"', text, re.M | re.S)
        if not explicit:
            continue  # inherits [workspace.package] version
        cur = explicit.group(1)
        if cur in mapping:
            edit(c.manifest, {cur: mapping[cur]})
        elif c.publishable:
            target = derived(new) if fam.derived_versions else new
            log(f"warning: {c.name} {cur} is outside the {fam.name} version scheme; setting {target}")
            edit(c.manifest, {cur: target})
    # Standalone manifests (lib/napi) mirror a member's package version.
    for path in manifests():
        if path.name == "Cargo.standalone.toml" and family_of(path) == fam.name:
            edit(path, mapping)
    # Windows installer.
    if fam.name == "wasmer":
        iss = ROOT / "scripts/windows-installer/wasmer.iss"
        changes[iss] = re.sub(r"(?m)^AppVersion=.*$", f"AppVersion={new}", iss.read_text())
    return {p: t for p, t in changes.items() if t != p.read_text()}


def plan_sync(crates: dict[str, Crate], only: str | None = None,
              everything: bool = False) -> dict[Path, str]:
    """Requirement updates for every manifest; `only` limits them to dependencies on
    one family's crates."""
    changes = {}
    req_cache: dict[str | None, dict[str, str]] = {}
    for path in manifests():
        if path.name == "Cargo.standalone.toml":
            continue  # standalone builds pin Git revisions; they are not published
        fam = family_of(path)
        if fam not in req_cache:
            reqs = requirements(crates, fam, everything)
            if only:
                reqs = {n: r for n, r in reqs.items() if crates[n].family == only}
            if only in (None, "wasmer") and (engine := root_engine_requirement()):
                reqs |= {n: engine for n in engine_crates()}
            req_cache[fam] = reqs
        text = path.read_text()
        new = sync_text(text, req_cache[fam])
        if new != text:
            changes[path] = new
    return changes


def show_diff(changes: dict[Path, str]) -> None:
    for path, new in sorted(changes.items()):
        old = path.read_text()
        rel = path.relative_to(ROOT).as_posix()
        sys.stdout.writelines(
            difflib.unified_diff(old.splitlines(True), new.splitlines(True), f"a/{rel}", f"b/{rel}", n=0)
        )


def write(changes: dict[Path, str]) -> None:
    for path, text in changes.items():
        path.write_text(text)
        log(f"wrote {path.relative_to(ROOT)}")


# --------------------------------------------------------------------------- planning


def topo_order(graph: dict[str, set[str]], workspace: dict[str, str]) -> list[str]:
    """Dependency order that keeps crates of one workspace together where it can,
    so that `cargo publish` runs as few invocations as possible."""
    sorter = TopologicalSorter(graph)
    sorter.prepare()
    order: list[str] = []
    current = None
    pending: list[str] = []
    while sorter.is_active():
        pending += [n for n in sorter.get_ready() if n not in pending]
        pending.sort(key=lambda n: (workspace[n] != current, workspace[n], n))
        name = pending.pop(0)
        current = workspace[name]
        order.append(name)
        sorter.done(name)
    return order


def workspace_runs(names: list[str], crates: dict[str, Crate]) -> list[list[str]]:
    runs: list[list[str]] = []
    for n in names:
        if runs and crates[runs[-1][-1]].workspace == crates[n].workspace:
            runs[-1].append(n)
        else:
            runs.append([n])
    return runs


@dataclass
class PublishPlan:
    order: list[str]
    blocked: dict[str, str]
    errors: list[str]
    published: set[str]
    unpackable: set[str]


def make_plan(fam: Family, crates: dict[str, Crate], query_registry: bool = True) -> PublishPlan:
    mine = {n: c for n, c in crates.items() if c.family == fam.name and c.publishable}
    errors: list[str] = []
    blocked: dict[str, str] = {}
    unpackable: set[str] = set()  # cannot even be packaged by a dry run
    graph: dict[str, set[str]] = {}
    blocked_by: dict[str, dict[str, str]] = {}

    def block(name: str, reason: str, kind: str) -> None:
        """Record every kind of blocker (engine, external crate, ...) once per crate."""
        blocked_by.setdefault(name, {}).setdefault(kind, reason)
        blocked[name] = "; ".join(blocked_by[name].values())

    if query_registry:
        prefetch([(c.name, c.version) for c in crates.values() if c.family in FAMILIES]
                 + [(d["name"], req_version(d["req"])) for c in mine.values() for d in c.deps
                    if d["req"] != "*" and (is_engine(d) or d["name"] in crates)])
    if query_registry and any(is_engine(d) for c in mine.values() for d in c.deps):
        errors += engine_lock_errors(mine)

    for c in mine.values():
        graph[c.name] = set()
        if c.missing_metadata:
            fields = " and ".join(f"`{k}`" for k in c.missing_metadata)
            block(c.name, f"no {fields} in {c.manifest.relative_to(ROOT)}; crates.io rejects it",
                  "metadata")
        for d in c.deps:
            if d["kind"] == "dev":
                continue
            dep, req = d["name"], d["req"]
            if is_engine(d):
                if req == "*":
                    block(c.name, "git dependency on the engine without a published version "
                          "(`sync --engine-version`)", "engine")
                    unpackable.add(c.name)
                elif query_registry and not (on_crates_io(ENGINE_API_CRATE, req_version(req))
                                             and on_crates_io(dep, req_version(req))):
                    block(c.name, f"engine {dep} {req_version(req)} is not on crates.io", "engine")
                continue
            if dep not in crates:
                continue  # a registry dependency
            other = crates[dep]
            if other.family == EXTERNAL:
                # Released from its own repository, like the engine.
                where = other.manifest.parent.relative_to(ROOT)
                if req == "*":
                    block(c.name, f"path dependency on {dep} ({where}, released separately) "
                          "without a published version", dep)
                elif query_registry and not on_crates_io(dep, req_version(req)):
                    block(c.name, f"{dep} {req_version(req)} is not on crates.io "
                          f"(released from {where}'s own repository)", dep)
                if not other.publishable or req == "*":
                    unpackable.add(c.name)  # a dry run cannot package it against this checkout
                continue
            if not other.publishable:
                # Not a script error: whoever owns that crate has to publish it first.
                blocked[c.name] = f"depends on {dep}, which is `publish = false`"  # overrides
                unpackable.add(c.name)
                continue
            if req == "*":
                if query_registry and not ours(other):
                    block(c.name, f"{dep} {other.version} is on crates.io but was not released "
                          "from this repository, so it cannot be required", "old")
                else:
                    # `prepare` writes these; outside a release commit they may be missing.
                    block(c.name, f"path dependency on {dep} without a version requirement "
                          "(`prepare` writes it)", f"sync-{dep}")
            if dep in mine:
                graph[c.name].add(dep)
            elif query_registry and req != "*" and not on_crates_io(dep, req_version(req)):
                block(c.name, f"{dep} {req_version(req)} is not on crates.io", other.family)

    order = topo_order(graph, {n: c.workspace for n, c in mine.items()})
    for n in order:  # blocked propagates to dependents
        for dep in graph[n]:
            if dep in blocked and n not in blocked:
                blocked[n] = f"depends on blocked {dep}"
            if dep in unpackable:
                unpackable.add(n)
    published = set()
    if query_registry:
        for n in order:
            if on_crates_io(n, mine[n].version):
                if released_here(fam, mine[n].version):
                    published.add(n)
                else:
                    block(n, f"{n} {mine[n].version} is already on crates.io but was not released "
                          "from this repository", "taken")
    return PublishPlan(order=order, blocked=blocked, errors=errors, published=published,
                       unpackable=unpackable)


def engine_lock_errors(mine: dict[str, Crate]) -> list[str]:
    """The resolved engine must satisfy the requirement and match a published crate."""
    reqs = {d["req"] for c in mine.values() for d in c.deps
            if is_engine(d) and d["req"] != "*"}
    if not reqs:
        return []
    if len(reqs) > 1:
        return [f"engine requirements disagree: {', '.join(sorted(reqs))} (run sync --engine-version)"]
    req = reqs.pop()
    if not on_crates_io(ENGINE_API_CRATE, req_version(req)):
        return []  # reported as blocked
    locked = locked_engine()
    if not locked or not matches(req, locked[0]):
        return [f"Cargo.lock has engine {locked}, which does not satisfy {req}"]
    version, locked_rev = locked
    if not on_crates_io(ENGINE_API_CRATE, version):
        return [f"Cargo.lock has engine {version}, which is not on crates.io yet"]
    published_rev = published_engine_rev(version)
    if locked_rev != published_rev:
        return [f"Cargo.lock has engine {version} at {locked_rev}, but crates.io packaged "
                f"that version from {published_rev}"]
    return []


def print_plan(fam: Family, crates: dict[str, Crate], plan: PublishPlan) -> None:
    log(f"\n{fam.title} {family_version(fam)} (tag {fam.tag_prefix}{family_version(fam)})")
    if fam.name == "wasmer":
        locked = locked_engine()
        reqs = sorted({d["req"] for n in plan.order for d in crates[n].deps if is_engine(d)})
        log(f"engine: requirement {', '.join(reqs) or 'none'}; Cargo.lock has "
            f"{locked[0] + ' at ' + locked[1][:12] if locked else 'none'}")
    log(f"{'crate':36} {'version':22} status")
    for n in plan.order:
        c = crates[n]
        if n in plan.published:
            status = "already published"
        elif n in plan.blocked:
            status = f"BLOCKED: {plan.blocked[n]}"
        else:
            status = "will publish"
        log(f"{n:36} {c.version:22} {status}")
    skipped = sorted(n for n, c in crates.items() if c.family == fam.name and not c.publishable)
    log(f"not published (publish = false): {', '.join(skipped)}")
    used = {d["name"] for n in plan.order for d in crates[n].deps}
    external = sorted(n for n, c in crates.items() if c.family == EXTERNAL and n in used)
    if external:
        log("released from their own repositories: " + ", ".join(
            f"{n} {crates[n].version}" for n in external))
    for e in plan.errors:
        log(f"ERROR: {e}")


# --------------------------------------------------------------------------- publish


DEFAULT_MAX_WAIT = 4 * 60 * 60
PUBLISH_RETRY_FALLBACK = 10 * 60
PUBLISH_RETRY_MARGIN = 5


def publish_retry_at(stderr: str) -> datetime.datetime | None:
    match = re.search(r"\btry again after ([^\r\n]*?\bGMT)\b", stderr, re.IGNORECASE)
    if not match:
        return None
    try:
        return parsedate_to_datetime(match[1])
    except (ValueError, OverflowError):
        return None


def run_cargo_publish(cmd: list[str], cwd: Path, env: dict[str, str]) -> tuple[int, str]:
    stderr = []
    with subprocess.Popen(cmd, cwd=cwd, env=env, stderr=subprocess.PIPE,
                          text=True, errors="replace") as proc:
        assert proc.stderr is not None
        for line in proc.stderr:
            print(line, end="", file=sys.stderr, flush=True)
            stderr.append(line)
        return proc.wait(), "".join(stderr)


def cargo_publish(fam: Family, crates: dict[str, Crate], names: list[str], dry_run: bool,
                  verify: bool, max_wait: int = DEFAULT_MAX_WAIT) -> bool:
    """Publish `names` in dependency order, batching crates from the same workspace
    and retrying remaining crates on a rate limit. A dry run packages each workspace
    in one invocation and resolves unpublished crates from this checkout or the
    engine's Git repository."""
    env = dict(os.environ, WASMER_PUBLISH_SCRIPT_IS_RUNNING="1")
    if dry_run:
        batches = [[n for n in names if crates[n].workspace == ws] for ws in fam.workspaces]
        extra = patch_args(fam, crates)
    else:
        batches = workspace_runs(names, crates)
        extra = []
    ok = True
    remaining_wait = max_wait
    pending = deque(filter(None, batches))
    while pending:
        batch = pending.popleft()
        ws = crates[batch[0]].workspace
        # A dry run's patches enter the lockfile, so it runs unlocked and restores it.
        cmd = ["cargo", "publish"] + ([] if dry_run else ["--locked"])
        for n in batch:
            cmd += ["-p", n]
        if dry_run:
            cmd += ["--dry-run", "--allow-dirty"]
        if not verify or NO_VERIFY.intersection(batch):
            cmd.append("--no-verify")
        feats = [f"{n}/{f}" for n in batch for f in PUBLISH_FEATURES.get(n, [])]
        if feats:
            cmd += ["--features", ",".join(feats)]
        for value in extra:
            if not any(value.startswith(f"patch.crates-io.{n}.") for n in batch):
                cmd += ["--config", value]
        log(f"$ {' '.join(cmd)}   (in {ws})")
        if dry_run:
            lockfile = ROOT / ws / "Cargo.lock"
            saved = lockfile.read_bytes() if lockfile.exists() else None
            try:
                if ws != ".":
                    align_engine(ws)
                res = subprocess.run(cmd, cwd=ROOT / ws, env=env)
                ok &= res.returncode == 0
            finally:
                if saved is not None:
                    lockfile.write_bytes(saved)
            continue

        status, stderr = run_cargo_publish(cmd, ROOT / ws, env)
        if status == 0:
            continue
        if not re.search(r"\bstatus 429\b", stderr):
            log("stopping: a crate failed to publish; rerun to resume")
            return False
        retry_at = publish_retry_at(stderr)
        if retry_at is None:
            delay = PUBLISH_RETRY_FALLBACK
            reason = "no valid retry time from crates.io"
        else:
            until_retry = (retry_at - datetime.datetime.now(datetime.UTC)).total_seconds()
            delay = max(0, math.ceil(until_retry)) + PUBLISH_RETRY_MARGIN
            reason = f"crates.io retry time {retry_at.isoformat()} plus {PUBLISH_RETRY_MARGIN}s margin"
        if delay > remaining_wait:
            log(f"stopping: crates.io returned HTTP 429; {delay}s wait exceeds the "
                f"remaining --max-wait budget ({remaining_wait}s); rerun to resume")
            return False
        log(f"crates.io returned HTTP 429 in {ws}; waiting {delay}s before retrying ({reason})")
        time.sleep(delay)
        remaining_wait -= delay
        # The plan cached these versions as absent before Cargo started the batch.
        retry = [n for n in batch if not on_crates_io(n, crates[n].version, refresh=True)]
        if retry:
            pending.appendleft(retry)
    return ok


def patch_args(fam: Family, crates: dict[str, Crate]) -> list[str]:
    """`--config` values for a dry run: resolve crates that are not on crates.io yet
    from this checkout or from the engine's Git repository."""
    args = []
    for c in crates.values():
        # The family's own crates always come from this checkout: a version that is
        # already taken on crates.io (by an old wasmerio/wasmer release) is not ours.
        # External crates too: crates.io may hold old wasmerio/wasmer versions of them.
        if c.family == fam.name or c.family == EXTERNAL:
            patch = c.publishable or c.family == EXTERNAL
        else:  # the other family
            patch = c.publishable and not on_crates_io(c.name, c.version)
        if patch:
            args.append(f'patch.crates-io.{c.name}.path="{c.manifest.parent}"')
    if fam.name == "wasmer":
        locked = locked_engine()
        if locked and not on_crates_io(ENGINE_API_CRATE, locked[0]):
            lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
            for p in lock["package"]:
                src = p.get("source", "")
                if any(s in src for s in ENGINE_SOURCES):
                    url = src.removeprefix("git+").split("?")[0].split("#")[0]
                    args += [f'patch.crates-io.{p["name"]}.git="{url}"',
                             f'patch.crates-io.{p["name"]}.rev="{locked[1]}"']
    return args


def scope(fam: Family) -> tuple[str, ...]:
    """Families to load: Wasmer crates depend on WLK crates, not the other way round."""
    return ("wasmer", "wlk") if fam.name == "wasmer" else ("wlk",)


def cmd_publish(fam: Family, args) -> int:
    crates = discover(scope(fam))
    plan = make_plan(fam, crates)
    print_plan(fam, crates, plan)
    if not args.dry_run:
        if plan.errors:
            die("fix the errors above first")
        return publish(fam, crates, plan, args)
    # A dry run packages what a release would publish, so it gives every family and
    # external crate a requirement for its duration (patched in from this checkout).
    # Engine requirements stay as they are.
    pending = plan_sync(discover(scope(fam)), everything=True)
    saved = {path: path.read_text() for path in pending}
    if pending:
        log(f"Dry run: syncing {len(pending)} manifests for the duration of the run")
    try:
        write(pending)
        return publish(fam, discover(scope(fam)), plan, args)
    finally:
        for path, text in saved.items():
            path.write_text(text)


def publish(fam: Family, crates: dict[str, Crate], plan: PublishPlan, args) -> int:
    version = family_version(fam)
    tag = fam.tag_prefix + version
    if not args.dry_run:
        if git("status", "--porcelain", "--ignore-submodules=none"):
            die("working tree is not clean")
        tags = git("tag", "--points-at", "HEAD").split()
        if tag not in tags:
            die(f"HEAD is not tagged {tag}; check out the release tag first")
    todo = [n for n in plan.order if n not in plan.published]
    ready = [n for n in todo if n not in plan.blocked]
    blocked = [n for n in todo if n in plan.blocked]
    if getattr(args, "trusted_publishing", False):
        new = [n for n in ready if not crate_exists(n)]
        if new:
            die(
                "Trusted Publishing cannot create crates; publish the first version of "
                + ", ".join(new) + " with a token (docs/workflows/release.md#trusted-publishing)"
            )
    if args.dry_run:
        # A dry run packages everything, blocked crates included, with unpublished
        # dependencies patched in from this checkout or the engine's Git repository.
        packable = [n for n in todo if n not in plan.unpackable]
        log(f"\nDry run: packaging {len(packable)} crates (nothing is uploaded)")
        skipped = [n for n in todo if n in plan.unpackable]
        if skipped:
            log("not packaged (an engine dependency without a version, or a `publish = false` "
                "dependency): "
                + ", ".join(skipped))
        ok = cargo_publish(fam, crates, packable, dry_run=True, verify=args.verify)
    else:
        log(f"\nPublishing {len(ready)} crates")
        ok = cargo_publish(fam, crates, ready, dry_run=False, verify=args.verify,
                           max_wait=args.max_wait)
    if blocked:
        log(f"\n{len(blocked)} crates {'would be' if args.dry_run else 'were'} skipped because they are blocked:")
        for n in blocked:
            log(f"  {n}: {plan.blocked[n]}")
        if args.strict:
            return 1
    return 0 if ok else 1


# --------------------------------------------------------------------------- prepare / tag


def previous_tag(fam: Family) -> str | None:
    # versionsort.suffix puts v8.0.0-alpha.1 below v8.0.0.
    tags = git("-c", "versionsort.suffix=-", "tag", "--list", "--merged", "HEAD",
               f"{fam.tag_prefix}[0-9]*", "--sort=-v:refname").split()
    return tags[0] if tags else None


def changelog_section(fam: Family, version: str, slug: str) -> str:
    prev = previous_tag(fam)
    today = datetime.date.today().strftime("%d/%m/%Y")
    lines = [f"## {version} - {today}", ""]
    if prev is None:
        lines += ["First release from this repository.", ""]
        return "\n".join(lines)
    log_out = git("log", "--first-parent", "--format=%s", f"{prev}..HEAD", "--", *fam.changelog_paths)
    groups: dict[str, list[str]] = {"Added": [], "Fixed": [], "Changed": []}
    for subject in log_out.splitlines():
        kind = subject.split(":", 1)[0].split("(", 1)[0].rstrip("!")
        group = {"feat": "Added", "fix": "Fixed"}.get(kind, "Changed")
        subject = re.sub(r"\(#(\d+)\)$", rf"([#\1](https://github.com/{slug}/pull/\1))", subject)
        groups[group].append(f"  - {subject}")
    for group, items in groups.items():
        if items:
            lines += [f"### {group}", "", *items, ""]
    return "\n".join(lines)


def updated_changelog(fam: Family, version: str, slug: str) -> tuple[Path, str]:
    path = ROOT / fam.changelog
    text = path.read_text() if path.exists() else f"# Changelog\n\n## **Unreleased**\n"
    marker = "## **Unreleased**"
    if marker not in text:
        die(f"{fam.changelog} has no `{marker}` heading")
    section = changelog_section(fam, version, slug)
    return path, text.replace(marker, f"{marker}\n\n{section}", 1)


def changed_submodules() -> list[str]:
    out = git("submodule", "status")
    paths = [line.split()[1] for line in out.splitlines() if line.strip()]
    return [p for p in paths if (ROOT / p / ".git").exists() and git("status", "--porcelain", cwd=ROOT / p)]


def engine_version_changes(version: str, base: dict[Path, str] | None = None) -> dict[Path, str]:
    """Set a published engine version as the lower bound of a caret requirement."""
    if not on_crates_io(ENGINE_API_CRATE, version):
        die(f"{ENGINE_API_CRATE} {version} is not on crates.io; release the engine first")
    reqs = {name: version for name in engine_crates()}
    base = base or {}
    changes = {}
    for path in manifests():
        if path.name == "Cargo.standalone.toml":
            continue  # standalone builds are not published
        text = base[path] if path in base else path.read_text()
        new = sync_text(text, reqs)
        if new != text:
            changes[path] = new
    return changes


def set_engine_version(version: str, dry_run: bool) -> None:
    changes = engine_version_changes(version)
    workspaces = FAMILIES["wasmer"].workspaces
    if dry_run:
        show_diff(changes)
        log(f"Dry run: then cargo update -p {ENGINE_API_CRATE} in {', '.join(workspaces)}.")
        return

    locks = [ROOT / ws / "Cargo.lock" for ws in workspaces]
    saved = {path: path.read_bytes() for path in [*changes, *locks]}
    updated = False
    try:
        write(changes)
        for ws in workspaces:
            run(["cargo", "update", "-p", ENGINE_API_CRATE], cwd=ROOT / ws, capture=False)
        locked = locked_engine()
        if not locked or not matches(version, locked[0]):
            die(f"Cargo.lock has engine {locked}, which does not satisfy {version}")
        if any(engine_rev(lock) != locked[1] for lock in locks[1:]):
            die("engine main advanced between workspace updates; retry sync --engine-version")
        updated = True
    finally:
        if not updated:
            for path, data in saved.items():
                path.write_bytes(data)


def new_versions(fam: Family, crates: dict[str, Crate], new: str) -> dict[str, str]:
    """The version every crate of `fam` gets when the family moves to `new`."""
    old = family_version(fam)
    mapping = {old: new}
    if fam.derived_versions:
        mapping[derived(old)] = derived(new)
    return {
        n: mapping.get(c.version, derived(new) if fam.derived_versions else new)
        for n, c in crates.items() if c.family == fam.name
    }


def external_conflicts(fam: Family, crates: dict[str, Crate], new: str) -> list[str]:
    """Requirements in external (submodule) manifests that the new versions break.
    Those manifests belong to their own repositories, so the release cannot fix them;
    Cargo would fail to resolve the workspace."""
    versions = new_versions(fam, crates, new)
    found = []
    for c in crates.values():
        if c.family != EXTERNAL:
            continue
        for d in c.deps:
            dep, req = d["name"], d["req"]
            if dep in versions and req != "*" and not matches(req, versions[dep]):
                found.append(f"{c.manifest.relative_to(ROOT)}: {dep} {req} does not match {versions[dep]}")
    return found


def cmd_prepare(fam: Family, args) -> int:
    new = args.version.removeprefix(fam.tag_prefix).removeprefix("v")
    if not SEMVER.match(new):
        die(f"not a semver version: {new}")
    old = family_version(fam)
    slug = repo_slug()
    log(f"Preparing {fam.title} {old} -> {new} in {slug}")
    if not args.dry_run and git("status", "--porcelain"):
        die("working tree is not clean")
    branch = f"{fam.branch_prefix}{new}"
    if args.engine_version and fam.name != "wasmer":
        die("--engine-version applies to the wasmer family")

    crates = discover()
    conflicts = external_conflicts(fam, crates, new)
    if conflicts:
        die(
            "external crates (released from their own repositories) pin versions this release changes:\n  "
            + "\n  ".join(conflicts)
            + "\nRelease those crates with a compatible requirement and update the submodules first "
            "(docs/workflows/release.md#submodule-crates)."
        )
    bump = plan_bump(fam, crates, new)
    if args.engine_version:
        bump.update(engine_version_changes(args.engine_version, bump))
    path, changelog = updated_changelog(fam, new, slug)
    if args.dry_run:
        show_diff(bump)
        log(f"\n--- {fam.changelog} (new section)\n{changelog_section(fam, new, slug)}")
        log("\nDry run: then `sync` requirements, `cargo update --workspace` in "
            f"{', '.join(FAMILIES['wlk'].workspaces + FAMILIES['wasmer'].workspaces)}, "
            f"commit on {branch}, push and open a PR. Nothing was written.")
        return 0

    git("checkout", "-b", branch)
    write(bump)
    path.write_text(changelog)
    if args.engine_version:
        set_engine_version(args.engine_version, dry_run=False)
    crates = discover()  # re-read the bumped versions
    write(plan_sync(crates, only=fam.name))
    run(["cargo", "update", "--workspace"], cwd=ROOT / "wlk", capture=False)
    run(["cargo", "update", "--workspace"], cwd=ROOT, capture=False)
    for ws in fam.workspaces:
        if ws != ".":  # lib/webgpu has its own lockfile; keep it on the root's engine
            align_engine(ws)
            run(["cargo", "update", "--workspace"], cwd=ROOT / ws, capture=False)
    touched = changed_submodules()
    foreign = [p for p in touched if SUBMODULES.get(p, EXTERNAL) == EXTERNAL]
    if foreign:
        die(f"the release changed {', '.join(foreign)}, which are released from their own "
            "repositories; revert them and report the bug in scripts/release.py")
    plan = make_plan(fam, discover(scope(fam)), query_registry=False)
    for e in plan.errors:  # `publish` refuses to run until these are fixed
        log(f"warning: {e}")

    title = f"chore(release): {fam.title} {new}"
    sub_branch = f"release-{fam.name}-{new}"
    # Commit as the release's author, whose identity may be configured only here.
    ident = [f"user.{k}={git('config', f'user.{k}', check=False)}" for k in ("name", "email")]
    ident_args = [a for i in ident if not i.endswith("=") for a in ("-c", i)]
    for sub in touched:
        git("checkout", "-B", sub_branch, cwd=ROOT / sub)
        git(*ident_args, "commit", "-am", title, cwd=ROOT / sub)
        if args.push:
            git("push", "-u", "origin", sub_branch, cwd=ROOT / sub)
        git("add", sub)
    git("add", "-A")
    git("commit", "-m", title)
    if not args.push:
        log(f"Committed on {branch}" + (f" and on {sub_branch} in {', '.join(touched)}" if touched else "")
            + ". Push them and open the PR yourself.")
        return 0
    git("push", "-u", "origin", branch)
    body = (
        f"Release {fam.title} {new}.\n\nGenerated by `scripts/release.py {fam.name} prepare`. "
        "Edit the changelog section before merging; see docs/workflows/release.md."
    )
    if touched:
        body += (f"\n\nThe submodules {', '.join(touched)} point at `{sub_branch}` in their "
                 "repositories; merge those branches there too.")
    run(["gh", "pr", "create", "--repo", slug, "--base", "main", "--head", branch,
         "--title", title, "--body", body], capture=False)
    return 0


def cmd_tag(fam: Family, args) -> int:
    ref = args.ref
    data = tomllib.loads(git("show", f"{ref}:{fam.version_manifest}"))
    version = data["workspace"]["package"]["version"]
    tag = fam.tag_prefix + version
    commit = git("rev-parse", f"{ref}^{{commit}}")
    if git("tag", "--list", tag):
        die(f"tag {tag} already exists locally; releases never move a tag")
    if git("ls-remote", "--tags", "origin", f"refs/tags/{tag}"):
        die(f"tag {tag} already exists on origin; releases never move a tag")
    log(f"{tag} -> {commit} ({git('log', '-1', '--format=%s', commit)})")
    if args.dry_run:
        log("Dry run: no tag created.")
        return 0
    git("tag", "-a", tag, "-m", f"{fam.title} {version}", commit)
    if args.push:
        git("push", "origin", f"refs/tags/{tag}")
        log(f"Pushed {tag}." + (" build.yml builds the release from it." if fam.name == "wasmer" else ""))
    else:
        log(f"Created {tag} locally. Push it with: git push origin refs/tags/{tag}")
    return 0


def cmd_sync(fam: Family, args) -> int:
    if args.engine_version:
        if fam.name != "wasmer":
            die("--engine-version applies to the wasmer family")
        set_engine_version(args.engine_version, args.dry_run)
    changes = plan_sync(discover(), only=fam.name)
    if args.dry_run:
        show_diff(changes)
    else:
        write(changes)
    if not changes:
        log("requirements already in sync")
    return 0


def cmd_trusted_publishing(fam: Family, args) -> int:
    """List the family's crates that are not on crates.io yet (their first publish
    needs a token) and the config every crate needs. Uses only the public API, so it
    cannot tell which configs exist; check them on each crate's settings page."""
    slug = args.repo or repo_slug()
    owner, repo = slug.split("/", 1)
    crates = discover(scope(fam))
    names = sorted(n for n, c in crates.items() if c.family == fam.name and c.publishable)
    new = [n for n in names if not crate_exists(n)]
    log(f"{len(new)} of {len(names)} {fam.title} crates are not on crates.io; "
        "their first publish needs a token:")
    for n in new:
        log(f"  {n}")
    log(f"\nEvery crate needs a GitHub Trusted Publishing config: owner {owner}, "
        f"repository {repo}, workflow {TRUSTED_WORKFLOW}, environment {TRUSTED_ENVIRONMENT}.")
    log("Settings pages:")
    for n in names:
        log(f"  https://crates.io/crates/{n}/settings" + ("   (after its first publish)" if n in new else ""))
    return 0


def cmd_plan(fam: Family, _args) -> int:
    crates = discover(scope(fam))
    plan = make_plan(fam, crates)
    print_plan(fam, crates, plan)
    return 1 if plan.errors else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("family", choices=sorted(FAMILIES))
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("plan", help="print versions, publish order and blockers")
    p = sub.add_parser("sync", help="write version requirements on the family's local dependencies")
    p.add_argument("--dry-run", action="store_true", help="print the diff only")
    p.add_argument("--engine-version", metavar="X",
                   help="wasmer: use published engine version X as the caret requirement")
    p = sub.add_parser("prepare", help="bump the version and open the release PR")
    p.add_argument("version", help="new version, for example 8.0.0-alpha.1")
    p.add_argument("--engine-version", metavar="X",
                   help="wasmer: use published engine version X as the caret requirement")
    p.add_argument("--dry-run", action="store_true", help="print what would change; write nothing")
    p.add_argument("--push", action="store_true", help="push the branches and open the PR")
    p = sub.add_parser("tag", help="tag the merged release commit")
    p.add_argument("--ref", default="origin/main", help="commit to tag (default origin/main)")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--push", action="store_true", help="push the tag")
    p = sub.add_parser("publish", help="publish to crates.io in dependency order")
    p.add_argument("--dry-run", action="store_true", help="package only; upload nothing")
    p.add_argument("--no-verify", dest="verify", action="store_false", help="skip verification builds")
    p.add_argument("--strict", action="store_true", help="fail when a crate is blocked")
    p.add_argument("--max-wait", type=int, default=DEFAULT_MAX_WAIT, metavar="SECONDS",
                   help="total rate-limit wait budget in seconds (default: %(default)s)")
    p.add_argument("--trusted-publishing", action="store_true",
                   help="the token is a Trusted Publishing token: refuse crates never published")
    p = sub.add_parser("trusted-publishing",
                       help="list crates not on crates.io yet and the Trusted Publishing config")
    p.add_argument("--repo", help="OWNER/NAME the config must name (default: this repository)")
    args = parser.parse_args()
    if args.command == "publish" and args.max_wait < 0:
        parser.error("--max-wait must be non-negative")
    fam = FAMILIES[args.family]
    handler = {"plan": cmd_plan, "sync": cmd_sync, "prepare": cmd_prepare,
               "tag": cmd_tag, "publish": cmd_publish,
               "trusted-publishing": cmd_trusted_publishing}[args.command]
    return handler(fam, args)


if __name__ == "__main__":
    sys.exit(main())
