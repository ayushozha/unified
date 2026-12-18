"""Boot a disposable, network-free Linux guest and run fixed commands.

Used by the SEC-22 outer jail checks. Two guests are supported:

- ``arm64``: Debian 6.1 ARM64 kernel under Apple's hypervisor (near native).
- ``x86_64``: Debian 6.1 x86-64 kernel under QEMU TCG emulation (slow, used
  only to check the second system call table).

The kernel, base initramfs and QEMU come from the prepared local CI folder and
are only read. Override them with UNIFIED_JAIL_<ARCH>_{QEMU,KERNEL,INITRD} and
UNIFIED_QEMU_LIBS. The guest has no network and no host shares. Files are
copied into a private initramfs owned by uid 0.
"""

import os
import shutil
import stat
import subprocess
import tempfile
import threading
import time
from pathlib import Path, PurePosixPath

CI = Path.home() / ".local/share/unified-ci"
DEFAULTS = {
    "arm64": {
        "qemu": CI / "linux-arm64/dependencies/qemu/11.1.4/bin/qemu-system-aarch64",
        "kernel": CI / "linux-arm64/vmlinuz",
        "initrd": CI / "linux-arm64/base.cpio",
    },
    "x86_64": {
        "qemu": next((CI / "linux/dependencies/qemu").glob("*/bin/qemu-system-x86_64"), None),
        "kernel": CI / "linux/vmlinuz",
        "initrd": CI / "linux/base.cpio",
    },
}
LIBS = CI / "linux/dependencies/lib"
# Debian's default LSM list without landlock (CONFIG_LSM of 6.1.0-50).
LSM_WITHOUT_LANDLOCK = "lockdown,yama,loadpin,safesetid,integrity,apparmor,selinux,smack,tomoyo,bpf"


def setting(arch, key):
    value = os.environ.get(f"UNIFIED_JAIL_{arch.upper()}_{key.upper()}") or DEFAULTS[arch][key]
    if value is None or not Path(value).exists():
        raise FileNotFoundError(f"{arch} {key}: {value}")
    return Path(value).resolve()


def newc(entries, out):
    """Write a newc cpio archive. entries maps guest path -> (mode, bytes)."""

    def record(f, ino, path, mode, data):
        name = path.encode() + b"\0"
        fields = (ino, mode, 0, 0, 1, 1750000000, len(data), 0, 0, 0, 0, len(name), 0)
        head = b"070701" + b"".join(f"{x:08x}".encode() for x in fields) + name
        f.write(head)
        f.write(b"\0" * (-len(head) % 4))
        f.write(data)
        f.write(b"\0" * (-len(data) % 4))

    dirs = set()
    for path in entries:
        dirs.update(str(p) for p in PurePosixPath(path).parents if str(p) != ".")
    with out.open("wb") as f:
        ino = 1
        for path in sorted(dirs - set(entries)):
            record(f, ino, path, stat.S_IFDIR | 0o755, b"")
            ino += 1
        for path, (mode, data) in sorted(entries.items()):
            record(f, ino, path, mode, data)
            ino += 1
        record(f, ino, "TRAILER!!!", 0, b"")


def add_tree(entries, source, guest_root):
    source = Path(source).resolve(strict=True)
    for path in sorted(source.rglob("*")):
        rel = path.relative_to(source)
        if any(part == "__pycache__" for part in rel.parts) or path.suffix == ".wasmu":
            continue
        dest = f"{guest_root.strip('/')}/{rel.as_posix()}"
        if path.is_symlink():
            entries[dest] = (stat.S_IFLNK | 0o777, os.readlink(path).encode())
        elif path.is_dir():
            entries[dest] = (stat.S_IFDIR | 0o755, b"")
        elif path.is_file():
            entries[dest] = (stat.S_IFREG | (path.stat().st_mode & 0o777), path.read_bytes())


INIT = """#!/bin/busybox sh
/bin/busybox --install -s /bin 2>/dev/null
export PATH=/bin:/sbin:/usr/bin:/usr/sbin HOME=/root
mount -t proc proc /proc
mount -t sysfs sysfs /sys
mount -t devtmpfs devtmpfs /dev
mount -t securityfs securityfs /sys/kernel/security 2>/dev/null
mkdir -p /etc /tmp /dev/shm
mount -t tmpfs tmpfs /dev/shm
echo 'root:x:0:0:root:/root:/bin/sh' > /etc/passwd
echo 'nobody:x:65534:65534:nobody:/:/bin/false' >> /etc/passwd
echo 'root:$6$guestonly$notarealhash:19000:0:99999:7:::' > /etc/shadow
chmod 600 /etc/shadow
chmod 1777 /tmp
echo "GUEST_KERNEL $(uname -srm)"
echo "GUEST_LSM $(cat /sys/kernel/security/lsm 2>/dev/null)"
echo "GUEST_CPUS $(grep -c ^processor /proc/cpuinfo)"
cd /
{command}
echo "IMAGE_EXIT=$?"
poweroff -f
"""


def boot(arch, command, *, files=None, trees=None, cpus=2, ram_mib=2048, timeout=900,
         landlock=True, on_line=None):
    """Boot one guest, run ``command`` in /bin/sh and return the serial log.

    ``files`` maps guest paths to host files. ``trees`` maps guest directories
    to host directories copied recursively. ``on_line(line, qemu_pid)`` is
    called for every serial line (used to sample host memory at markers).
    """
    qemu = setting(arch, "qemu")
    kernel = setting(arch, "kernel")
    base = setting(arch, "initrd")
    entries = {"init": (stat.S_IFREG | 0o755, INIT.format(command=command).encode())}
    for guest, host in (files or {}).items():
        mode = Path(host).stat().st_mode & 0o777
        entries[guest.strip("/")] = (stat.S_IFREG | mode, Path(host).read_bytes())
    for guest, host in (trees or {}).items():
        add_tree(entries, host, guest)
    append = "panic=-1 quiet"
    if arch == "arm64":
        append += " console=ttyAMA0"
        machine = ["-machine", "virt,highmem=off", "-accel", "hvf", "-cpu", "host"]
    else:
        append += " console=ttyS0 nokaslr"
        machine = ["-accel", "tcg,thread=multi", "-cpu", "max"]
    if not landlock:
        append += f" lsm={LSM_WITHOUT_LANDLOCK}"
    env = {"PATH": "/usr/bin:/bin"}
    libs = os.environ.get("UNIFIED_QEMU_LIBS") or str(LIBS)
    env["DYLD_LIBRARY_PATH"] = libs
    with tempfile.TemporaryDirectory(prefix="sec22-guest-") as folder:
        image = Path(folder) / "guest.cpio"
        extra = Path(folder) / "extra.cpio"
        newc(entries, extra)
        with image.open("wb") as out:
            for part in (base, extra):
                with part.open("rb") as inp:
                    shutil.copyfileobj(inp, out)
        extra.unlink()
        args = [
            str(qemu), "-L", str(qemu.parent.parent / "share/qemu"), *machine,
            "-m", str(ram_mib), "-smp", str(cpus), "-nic", "none", "-nodefaults",
            "-serial", "stdio", "-display", "none", "-no-reboot",
            "-kernel", str(kernel), "-initrd", str(image), "-append", append,
        ]
        lines = []
        started = time.monotonic()
        with subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, env=env, text=True, errors="replace") as proc:
            timer = threading.Timer(timeout, proc.kill)
            timer.start()
            try:
                for line in proc.stdout:
                    line = line.rstrip("\r\n")
                    lines.append(line)
                    if on_line:
                        on_line(line, proc.pid)
                proc.wait()
            finally:
                timer.cancel()
                if proc.poll() is None:
                    proc.kill()
        output = "\n".join(lines)
        if "IMAGE_EXIT=" not in output:
            raise RuntimeError(f"guest did not finish (rc={proc.returncode}, {time.monotonic() - started:.0f}s):\n" + output[-4000:])
        return output


def field(output, prefix):
    return [line[len(prefix):].strip() for line in output.splitlines() if line.startswith(prefix)]
