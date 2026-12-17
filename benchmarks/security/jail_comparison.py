"""SEC-22: score other Linux jails on the same escape probes and startup cost.

Runs the outer-jail escape matrix in one ARM64 guest under each of:

- no jail (what an unprotected worker can do),
- the Wasmer outer jail (the probe applies it to itself),
- bubblewrap and firejail, launching the unjailed probe through each tool.

Each jail gets the configuration a careful operator would use for the same
job: read-only fixtures, one writable scratch directory, no network, no extra
privileges. Every mode runs as root and as uid 65534. Startup is the wall time
to launch a probe that does nothing, taken in mirrored order before any probe.

Two limits of the comparison. With no jail, the four probes that would kill or
trace the matrix itself are not run, and the unjailed root matrix runs last
because its successful mount calls damage the guest. Under a namespace jail, an
attempt such as `kill(-1)` or `mount` can succeed harmlessly inside the jail's
own namespaces; the matrix reports it as not blocked, so read the list, not
only the count.

The competitor packages are Debian bookworm .deb files that the caller has
already downloaded and checked. Point UNIFIED_JAIL_COMPETITOR_DEBS at them.
Results are merged into records/SEC-22/02-experiment-and-benchmark.json.
"""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import linux_guest
from outer_jail import JAIL, ROOT, build, distribution, rows

DEBS = Path(os.environ.get("UNIFIED_JAIL_COMPETITOR_DEBS")
            or Path.home() / ".local/share/unified-ci/sec-2026-12-17/competitors/debs")
STARTUPS = int(os.environ.get("UNIFIED_JAIL_STARTUPS", "100"))
NOBODY = 65534
SHARED = ("--ro-bind {base}/ro {base}/ro --bind {base}/rw {base}/rw --ro-bind /sec /sec "
          "--proc /proc --dev /dev")
FIREJAIL = ("/usr/bin/firejail --quiet --noprofile --net=none --caps.drop=all --seccomp --nonewprivs "
            "--private-dev --whitelist={base}/ro --whitelist={base}/rw --read-only={base}/ro")
# bubblewrap cannot pivot_root on the boot image's rootfs, and a chroot may not
# create user namespaces, so every mode runs after a real switch to a tmpfs root.
SWITCH = ("mkdir /nr; mount -t tmpfs -o size=1g tmpfs /nr; cp -a /bin /lib /usr /etc /sec /nr/; "
          "mkdir -p /nr/proc /nr/sys /nr/dev /nr/run /nr/tmp /nr/root /nr/var/tmp; chmod 1777 /nr/tmp; "
          "mount -t proc proc /nr/proc; mount -t sysfs sysfs /nr/sys; mount -t devtmpfs devtmpfs /nr/dev; "
          "mount -t tmpfs tmpfs /nr/run; exec switch_root /nr /bin/sh /sec/modes.sh")
SETUP = ("printf 'UID_MIN 1000\\nGID_MIN 1000\\n' > /etc/login.defs; "
         "printf 'root:x:0:\\nnogroup:x:65534:\\n' > /etc/group; chmod u+s /usr/bin/firejail")
# label -> {uid: wrapper command, or None when the probe needs no wrapper}
JAILS = {
    "none": {0: None, NOBODY: None},
    "wasmer-outer-jail": {0: None, NOBODY: None},
    "bubblewrap": {
        0: f"/usr/bin/bwrap --unshare-all --die-with-parent --new-session --cap-drop ALL {SHARED}",
        NOBODY: f"/usr/bin/bwrap --unshare-all --die-with-parent --new-session {SHARED}",
    },
    # firejail 0.9.72 refuses uid 65534 in this minimal guest ("the user is not
    # allowed to use Firejail") even when listed in firejail.users, so only its
    # root launch is measured.
    "firejail": {0: FIREJAIL},
}


def unpack(folder):
    """Unpack every .deb into one tree and return {package: version}."""
    listed = json.loads((DEBS / "verified-debs.json").read_text())
    for entry in listed:
        part = Path(tempfile.mkdtemp(dir=folder))
        subprocess.run(["ar", "x", str(DEBS / f"{entry['Package']}.deb")], cwd=part, check=True)
        data = next(part.glob("data.tar.*"))
        subprocess.run(["tar", "-xf", str(data), "-C", str(folder / "root")], check=True)
    return {entry["Package"]: entry["Version"] for entry in listed}


def invocation(label, uid, startup):
    wrap = JAILS[label][uid]
    env = f"OUTER_JAIL_LABEL={label} " + (f"OUTER_JAIL_ONLY_STARTUP=1 OUTER_JAIL_STARTUP={STARTUPS}" if startup else "")
    if uid:
        env += f" OUTER_JAIL_DROP_TO={uid}"
    if label != "wasmer-outer-jail":
        env += " OUTER_JAIL_NOAPPLY=1"
    if wrap:
        env += f' OUTER_JAIL_WRAP="{wrap}"'
    return f"echo MODE {label} {uid}; {env} /sec/matrix 2>&1; echo MODE_EXIT=$?; echo LOAD $(cat /proc/loadavg)"


def main():
    matrix = next(path for name, path in build(JAIL, "aarch64-unknown-linux-gnu", "test", "--no-run").items()
                  if name == "jail_matrix")
    order = [(label, uid) for uid in (0, NOBODY) for label in JAILS if uid in JAILS[label]]
    with tempfile.TemporaryDirectory(prefix="sec22-jails-") as folder:
        folder = Path(folder)
        (folder / "root").mkdir()
        versions = unpack(folder)
        trees = {name: folder / "root" / name for name in ("usr", "lib", "etc") if (folder / "root" / name).is_dir()}
        script = folder / "modes.sh"
        script.write_text("\n".join([
            "export PATH=/bin:/sbin:/usr/bin:/usr/sbin HOME=/root", "cd /", SETUP,
            "echo LOAD $(cat /proc/loadavg)",
            *(invocation(label, uid, True) for label, uid in order + order[::-1]),
            *(invocation(label, uid, False) for label, uid in sorted(order, key=lambda m: (m[0] == "none", -m[1]))),
            "echo IMAGE_EXIT=0", "/bin/busybox poweroff -f", "",
        ]))
        log = os.environ.get("UNIFIED_JAIL_LOG")
        with open(log or os.devnull, "w") as sink:
            output = linux_guest.boot(
                "arm64", SWITCH, files={"/sec/matrix": matrix, "/sec/modes.sh": script}, trees=trees,
                timeout=1800, on_line=lambda line, _pid: print(line, file=sink, flush=True))
    results, mode = {}, None
    for line in output.splitlines():
        if line.startswith("MODE "):
            _, label, uid = line.split()
            mode = results.setdefault((label, int(uid)), {"rows": [], "startup_ns": [], "summary": None})
        elif mode is None:
            continue
        elif line.startswith("MATRIX_ROW "):
            mode["rows"].append(json.loads(line[len("MATRIX_ROW "):]))
        elif line.startswith("MATRIX_SUMMARY ") and mode["rows"]:
            mode["summary"] = json.loads(line[len("MATRIX_SUMMARY "):])
        elif line.startswith("STARTUP_NS "):
            mode["startup_ns"] += json.loads(line[len("STARTUP_NS "):])
    missing = [key for key in order if not results.get(key, {}).get("summary")]
    if missing:
        print(output[-6000:])
        raise SystemExit(f"no result for {missing}")
    comparisons = []
    for (label, uid), mode in results.items():
        summary = mode["summary"]
        comparisons.append({
            "jail": label, "version": versions.get(label, "this branch" if label != "none" else None),
            "command": JAILS[label][uid] or ("apply() inside the probe" if label != "none" else "no jail"),
            "uid": uid, "started": bool(mode["startup_ns"]),
            "escape_attempts": summary["escapes"], "blocked": summary["blocked"],
            "attempts_not_run": sorted({r["probe"] for r in results[("wasmer-outer-jail", uid)]["rows"] if r["escape"]}
                                       - {r["probe"] for r in mode["rows"]}),
            "not_blocked": [r["probe"] for r in mode["rows"] if r["escape"] and r["observed"] == "ok"],
            "controls": summary["controls"], "controls_working": summary["controls_ok"],
            "hung": [r["probe"] for r in mode["rows"] if r["observed"] == "hung"],
            "controls_broken": [f"{r['probe']}: {r['observed']}" for r in mode["rows"]
                                if not r["escape"] and not r["passed"]],
            "startup_ns": distribution(mode["startup_ns"]) if mode["startup_ns"] else None,
            "startup_samples": len(mode["startup_ns"]),
        })
    failed = [f"{row['jail']} uid {row['uid']}" for row in comparisons if not row["started"]]
    if failed:
        print(output[-3000:])
        raise SystemExit(f"these jails did not start, so their rows mean nothing: {failed}")
    path = ROOT / "records/SEC-22/02-experiment-and-benchmark.json"
    record = json.loads(path.read_text())
    record["competitor_comparisons"] = comparisons
    record["competitor_method"] = {
        "reproduce_command": "python3 benchmarks/security/jail_comparison.py",
        "guest": linux_guest.field(output, "GUEST_KERNEL")[0],
        "guest_load_average_first_and_last": [linux_guest.field(output, "LOAD")[0], linux_guest.field(output, "LOAD")[-1]],
        "host_load_average": os.getloadavg(),
        "packages": versions,
        "rule": "An escape attempt counts as blocked under another jail when it does not succeed, however it fails.",
        "not_measured": ["firejail as an unprivileged user (it refused to start)", "nsjail", "minijail",
                         "Firecracker jailer", "gVisor"],
    }
    path.write_text(json.dumps(record, indent=2) + "\n")
    for row in comparisons:
        start = row["startup_ns"]["p50"] if row["startup_ns"] else None
        print(row["jail"], "uid", row["uid"], f"blocked {row['blocked']}/{row['escape_attempts']}",
              f"controls {row['controls_working']}/{row['controls']}", "startup p50", start,
              "open:", row["not_blocked"][:6], "broken:", row["controls_broken"][:4])


if __name__ == "__main__":
    sys.exit(main())
