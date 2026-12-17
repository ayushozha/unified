"""Boot one disposable, network-free ARM Linux process under Apple Hypervisor."""

import json
import os
import shutil
import subprocess
import tempfile
import threading
from pathlib import Path

from live_density import pressure
from wasix_imports import memory


def test_executable(root, package, *, binary=False):
    build = subprocess.run(
        [
            "cargo",
            "+nightly",
            "test",
            "-p",
            package,
            *(["--bin", package] if binary else ["--lib"]),
            "--target",
            "aarch64-unknown-linux-gnu",
            "--locked",
            "--release",
            "--no-run",
            "--message-format=json",
        ],
        cwd=root,
        check=True,
        stdout=subprocess.PIPE,
        text=True,
        timeout=1800,
    )
    items = (json.loads(line) for line in build.stdout.splitlines())
    [exe] = [
        obj["executable"]
        for obj in items
        if obj.get("executable")
        and obj["target"]["name"].replace("-", "_") == package.replace("-", "_")
        and obj["profile"]["test"]
    ]
    return exe


def guest(binary, command, *, markers, timeout=180, fixtures=None, ram_mib=1024):
    """Run a fixed test command and sample the host at guest serial markers."""
    qemu = Path(os.environ["UNIFIED_QEMU"]).resolve()
    kernel, base = (
        Path(os.environ[key]).resolve() for key in ("UNIFIED_LINUX_KERNEL", "UNIFIED_LINUX_INITRD")
    )
    env = {"PATH": "/usr/bin:/bin"}
    if libs := os.environ.get("UNIFIED_QEMU_LIBS"):
        env["DYLD_LIBRARY_PATH"] = libs
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        shutil.copy(binary, work / "probe")
        init = work / "init"
        init.write_text(
            "#!/bin/busybox sh\n"
            "/bin/busybox mount -t proc proc /proc || /bin/busybox poweroff -f\n"
            "/bin/busybox mount -t devtmpfs devtmpfs /dev\n"
            "/bin/busybox uname -srmo\n"
            f"{command}\n"
            'echo "IMAGE_EXIT=$?"\n'
            "/bin/busybox poweroff -f\n"
        )
        init.chmod(0o755)
        image = work / "guest.cpio"
        shutil.copyfile(base, image)
        entries = [Path("init"), Path("probe")]
        if fixtures is not None:
            root = work / "fixtures"
            shutil.copytree(fixtures, root, symlinks=True)
            entries.append(Path("fixtures"))
            entries.extend(path.relative_to(work) for path in sorted(root.rglob("*")))
        with image.open("ab") as target:
            subprocess.run(
                ["cpio", "-o", "-0", "-H", "newc"],
                input=b"".join(os.fsencode(item) + b"\0" for item in entries),
                cwd=work,
                stdout=target,
                check=True,
            )
        args = [
            qemu,
            "-L",
            qemu.parent.parent / "share/qemu",
            "-machine",
            "virt,highmem=off",
            "-accel",
            "hvf",
            "-cpu",
            "host",
            "-m",
            str(ram_mib),
            "-smp",
            "2",
            "-nic",
            "none",
            "-nodefaults",
            "-serial",
            "stdio",
            "-display",
            "none",
            "-no-reboot",
            "-kernel",
            kernel,
            "-initrd",
            image,
            "-append",
            "console=ttyAMA0 panic=-1 quiet",
        ]
        captured, host = [], {}
        before = pressure()
        with subprocess.Popen(
            args,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            env=env,
            text=True,
            errors="replace",
        ) as proc:
            timer = threading.Timer(timeout, proc.kill)
            timer.start()
            try:
                for line in proc.stdout:
                    captured.append(line)
                    for tag in markers:
                        if tag in line:
                            if tag in host:
                                raise ValueError(f"Duplicate marker {tag}")
                            host[tag] = memory(proc.pid)
                proc.wait()
            finally:
                timer.cancel()
                if proc.poll() is None:
                    proc.kill()
        after = pressure()
        output = "".join(captured)
        if proc.returncode or set(host) != set(markers) or "IMAGE_EXIT=0" not in output.splitlines():
            raise RuntimeError(output[-1800:])
        return output, host, {key: value - before[key] for key, value in after.items()}
