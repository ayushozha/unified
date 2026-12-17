"""Run the AGT-21 hibernation tests and benchmark inside a Linux guest.

The guest boot follows the SEC-22 helper (feat/sec-22-linux-outer-jail,
benchmarks/security/linux_guest.py): a Debian kernel and read-only base
initramfs from the local CI folder, QEMU with no network and no host shares,
and an extra newc archive holding the files to run. ARM64 runs under Apple's
hypervisor; x86-64 runs under TCG emulation and is only used for correctness.

    python3.14 agt21_linux.py tests arm64 VM_TEST ENGINE_TEST
    python3.14 agt21_linux.py bench arm64 BENCH_BIN FIXTURES OUT.json
"""

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
from pathlib import Path, PurePosixPath

CI = Path.home() / ".local/share/unified-ci"
GUEST = {
    "arm64": {
        "qemu": CI / "linux-arm64/dependencies/qemu/11.1.4/bin/qemu-system-aarch64",
        "kernel": CI / "linux-arm64/vmlinuz",
        "initrd": CI / "linux-arm64/base.cpio",
        "machine": ["-machine", "virt,highmem=off", "-accel", "hvf", "-cpu", "host"],
        "console": "ttyAMA0",
    },
    "x86_64": {
        "qemu": next((CI / "linux/dependencies/qemu").glob("*/bin/qemu-system-x86_64"), None),
        "kernel": CI / "linux/vmlinuz",
        "initrd": CI / "linux/base.cpio",
        "machine": ["-accel", "tcg,thread=multi", "-cpu", "max"],
        "console": "ttyS0",
    },
}

INIT = """#!/bin/busybox sh
/bin/busybox --install -s /bin 2>/dev/null
export PATH=/bin:/sbin:/usr/bin:/usr/sbin HOME=/root
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
mkdir -p /tmp && chmod 1777 /tmp
echo "GUEST_KERNEL $(uname -srm)"
echo "GUEST_CPUS $(grep -c ^processor /proc/cpuinfo) PAGE $(getconf PAGESIZE 2>/dev/null)"
cd /
{command}
echo "IMAGE_EXIT=$?"
poweroff -f
"""


def newc(entries, out):
    """Write a newc cpio archive; entries maps guest path -> (mode, bytes)."""

    def record(f, ino, path, mode, data):
        name = path.encode() + b"\0"
        fields = (ino, mode, 0, 0, 1, 1750000000, len(data), 0, 0, 0, 0, len(name), 0)
        head = b"070701" + b"".join(f"{x:08x}".encode() for x in fields) + name
        f.write(head + b"\0" * (-len(head) % 4) + data + b"\0" * (-len(data) % 4))

    dirs = {str(p) for path in entries for p in PurePosixPath(path).parents if str(p) != "."}
    with out.open("wb") as f:
        ino = 1
        for path in sorted(dirs - set(entries)):
            record(f, ino, path, stat.S_IFDIR | 0o755, b"")
            ino += 1
        for path, (mode, data) in sorted(entries.items()):
            record(f, ino, path, mode, data)
            ino += 1
        record(f, ino, "TRAILER!!!", 0, b"")


def add_tree(entries, source, guest_root, skip=()):
    source = Path(source).resolve(strict=True)
    for path in sorted(source.rglob("*")):
        rel = path.relative_to(source)
        if any(part == "__pycache__" for part in rel.parts) or path.name in skip:
            continue
        dest = f"{guest_root.strip('/')}/{rel.as_posix()}"
        if path.is_symlink():
            entries[dest] = (stat.S_IFLNK | 0o777, os.readlink(path).encode())
        elif path.is_dir():
            entries[dest] = (stat.S_IFDIR | 0o755, b"")
        elif path.is_file():
            entries[dest] = (stat.S_IFREG | (path.stat().st_mode & 0o777), path.read_bytes())


def boot(arch, command, *, files=(), trees=(), cpus=2, ram_mib=2048, timeout=1800):
    g = GUEST[arch]
    qemu = Path(g["qemu"]).resolve(strict=True)
    entries = {"init": (stat.S_IFREG | 0o755, INIT.format(command=command).encode())}
    for guest, host in files:
        entries[guest.strip("/")] = (stat.S_IFREG | 0o755, Path(host).read_bytes())
    for guest, host, skip in trees:
        add_tree(entries, host, guest, skip)
    env = {"PATH": "/usr/bin:/bin", "DYLD_LIBRARY_PATH": os.environ.get("UNIFIED_QEMU_LIBS", str(CI / "linux/dependencies/lib"))}
    with tempfile.TemporaryDirectory(prefix="agt21-guest-") as folder:
        image, extra = Path(folder) / "guest.cpio", Path(folder) / "extra.cpio"
        newc(entries, extra)
        with image.open("wb") as out:
            for part in (g["initrd"], extra):
                with open(part, "rb") as inp:
                    shutil.copyfileobj(inp, out)
        args = [str(qemu), "-L", str(qemu.parent.parent / "share/qemu"), *g["machine"],
                "-m", str(ram_mib), "-smp", str(cpus), "-nic", "none", "-nodefaults",
                "-serial", "stdio", "-display", "none", "-no-reboot",
                "-kernel", str(g["kernel"]), "-initrd", str(image),
                "-append", f"panic=-1 quiet console={g['console']}"]
        lines = []
        with subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, env=env, text=True, errors="replace") as proc:
            timer = threading.Timer(timeout, proc.kill)
            timer.start()
            try:
                for line in proc.stdout:
                    lines.append(line.rstrip("\r\n"))
                    print(lines[-1], file=sys.stderr, flush=True)
                proc.wait()
            finally:
                timer.cancel()
    output = "\n".join(lines)
    if "IMAGE_EXIT=0" not in output:
        raise SystemExit(f"guest failed:\n{output[-3000:]}")
    return output


def main():
    mode, arch = sys.argv[1], sys.argv[2]
    if mode == "tests":
        vm, engine = sys.argv[3], sys.argv[4]
        out = boot(arch, "/vm --test-threads=1 cow_memory && /engine --test-threads=1",
                   files=[("vm", vm), ("engine", engine)], ram_mib=2048)
        print("\n".join(l for l in out.splitlines() if "test result" in l or l.startswith("GUEST_")))
    elif mode == "bench":
        binary, fixtures, result = sys.argv[3], sys.argv[4], Path(sys.argv[5])
        command = ("mkdir -p /images && mount -t tmpfs -o size=1600m tmpfs /images && UNIFIED_OMNI_FIXTURES=/fixtures AGT21_IMAGE_DIR=/images "
                   "/bench --agt21-bench /result.json >/dev/null && echo AGT21_JSON_BEGIN && "
                   "cat /result.json && echo && echo AGT21_JSON_END")
        out = boot(arch, command, files=[("bench", binary)],
                   trees=[("fixtures", fixtures, ())], cpus=4, ram_mib=3072)
        body = out.split("AGT21_JSON_BEGIN", 1)[1].split("AGT21_JSON_END", 1)[0]
        data = json.loads(body)
        data["guest"] = [l for l in out.splitlines() if l.startswith("GUEST_")]
        result.write_text(json.dumps(data, indent=2))
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main()
