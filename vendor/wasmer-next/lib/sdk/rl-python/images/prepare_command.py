"""Build offline commands from verified source releases using the WASIX C toolchain."""

import argparse
import io
import os
import subprocess
import tarfile
import tempfile
from pathlib import Path
from urllib.request import urlopen

from shell_image import BUILT
from wheels import verify


def extract(root, url, size, sha256):
    name = url.rsplit("/", 1)[-1]
    with urlopen(url, timeout=60) as response:
        data = verify(name, {"size": size, "sha256": sha256}, response.read(size + 1))
    with tarfile.open(fileobj=io.BytesIO(data)) as source:
        source.extractall(root, filter="data")


def build_dash(root, env):
    extract(
        root,
        "https://deb.debian.org/debian/pool/main/d/dash/dash_0.5.13.5.orig.tar.gz",
        261540,
        "40090101a2a491f13e901d3d48e90414f26634628b9bfff35ff540363c227a7d",
    )
    src = root / "dash-0.5.13.5"
    host = subprocess.check_output(["cc", "-dumpmachine"], env=env, text=True).strip()
    build = dict(env, CC_FOR_BUILD="cc", CFLAGS=f"-O2 -ffile-prefix-map={src}=.")
    # Link configure probes without optimizing their deliberately untyped calls.
    # WASIX declares memfd_create but lacks its implementation. Suppress dash's
    # duplicate declaration and use its pipe fallback for here-documents.
    subprocess.run(
        [
            "./configure",
            f"--build={host}",
            "--host=wasm32-unknown-wasi",
            "--disable-dependency-tracking",
            "--disable-memfd-create",
        ],
        cwd=src,
        env=dict(build, WASIXCC_RUN_WASM_OPT="no", ac_cv_func_memfd_create="yes"),
        check=True,
    )
    subprocess.run(["make", "-j1"], cwd=src, env=build, check=True)
    return src / "src/dash", "0.5.13-5", {"dash-COPYING": src / "COPYING"}


def adapt(path, original, replacement):
    text = path.read_text()
    if text.count(original) != 1:
        raise ValueError(f"unexpected source layout in {path.name}")
    notice = "/* Unified, 2026-12-16: adapted for WASIX. See prepare_command.py. */\n"
    path.write_text(text.replace(original, replacement + " " + notice.rstrip()))


def build_git(root, env):
    extract(
        root,
        "https://zlib.net/zlib-1.4.tar.gz",
        1507140,
        "02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584",
    )
    extract(
        root,
        "https://www.kernel.org/pub/software/scm/git/git-2.56.1.tar.xz",
        8494608,
        "f0b0bf89264b9bd2e1c640363e7529643989da76281600473c50745cd34a607f",
    )
    zlib = root / "zlib-1.4"
    git = root / "git-2.56.1"
    # Build just the static library. zlib configure otherwise adds -fPIC for the host.
    tools = [f"{key}={env[key]}" for key in ("CC", "AR", "RANLIB")]
    subprocess.run(
        [
            "make",
            "-f",
            "Makefile.in",
            "-j2",
            "libz.a",
            *tools,
            f"CFLAGS=-O2 -DHAVE_UNISTD_H=1 -ffile-prefix-map={zlib}=.",
        ],
        cwd=zlib,
        env=env,
        check=True,
    )
    # WASIX v1 reports pipes on fd 0 as zero-length regular files. Read stdin to EOF.
    adapt(
        git / "object-file.c",
        "else if (!S_ISREG(st->st_mode)) {",
        "else if (fd == STDIN_FILENO || !S_ISREG(st->st_mode)) {",
    )
    # The WASIX libc stat mode lacks the executable bit Git's PATH lookup requires.
    # Internal commands can call the known package location without that lookup.
    adapt(git / "exec-cmd.c", 'strvec_push(out, "git");', 'strvec_push(out, "/bin/git");')
    # Keep maintenance in the foreground. WASIX does not support setsid.
    disabled = (
        "RUST OPENSSL CURL EXPAT ICONV GETTEXT TCLTK PERL PYTHON MMAP PTHREADS "
        "UNIX_SOCKETS REGEX STRLCPY INSTALL_HARDLINKS GITWEB POSIX_GOODIES"
    )
    subprocess.run(
        [
            "make",
            "-j3",
            "git",
            "uname_S=WASIX",
            "uname_M=wasm32",
            "uname_O=WASIX",
            *tools,
            "prefix=/usr",
            *(f"NO_{key}=1" for key in disabled.split()),
            "CSPRNG_METHOD=getrandom",
            f"CFLAGS=-O2 -ffile-prefix-map={git}=. -I{zlib}",
            f"LDFLAGS=-L{zlib}",
        ],
        cwd=git,
        env=dict(env, GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull),
        check=True,
    )
    return git / "git", "2.56.1", {"git-COPYING": git / "COPYING", "zlib-LICENSE": zlib / "LICENSE"}


BUILDERS = {"dash": build_dash, "git": build_git}


def prepare(name, cache, wasmer):
    cache.mkdir(parents=True, exist_ok=True)
    # Disable exception handling for fork and let wasixcc transform the finished module.
    env = {key: os.environ[key] for key in ("HOME", "PATH", "TMPDIR") if key in os.environ}
    env.update(
        CC="wasixcc",
        AR="wasixar",
        RANLIB="wasixranlib",
        WASIXCC_WASM_EXCEPTIONS="no",
        LC_ALL="C",
        SOURCE_DATE_EPOCH="0",
    )
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        binary, version, licenses = BUILDERS[name](root, env)
        project = root / "package"
        project.mkdir()
        (project / f"{name}.wasm").write_bytes(binary.read_bytes())
        (project / "wasmer.toml").write_text(f'''[package]
name = "unified/{name}"
version = "{version}"

[[module]]
name = "{name}"
source = "{name}.wasm"
abi = "wasi"

[[command]]
name = "{name}"
module = "{name}"
runner = "wasi"
''')
        output = root / f"{name}.webc"
        subprocess.run([wasmer, "package", "build", "--quiet", project, "-o", output], check=True, env=env)
        data = verify(output.name, BUILT[name], output.read_bytes())
        with tempfile.TemporaryDirectory(dir=cache) as work:
            for filename, path in licenses.items():
                dest = Path(work) / filename
                dest.write_bytes(path.read_bytes())
                dest.replace(cache / filename)
            dest = Path(work) / output.name
            dest.write_bytes(data)
            dest.replace(cache / output.name)
        print(output.name, BUILT[name]["sha256"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=BUILDERS)
    parser.add_argument("cache", type=Path)
    parser.add_argument("--wasmer", default="wasmer")
    args = parser.parse_args()
    prepare(args.command, args.cache, args.wasmer)
