"""Prepare an isolated /wheels mount for the native OmniWorld bridge check."""

import io
import os
import tempfile
import zipfile
from pathlib import Path, PurePosixPath

from wheels import assets, verify


def install(cache, root):
    target = root / "bridge-wheels"
    if target.exists() or target.is_symlink():
        raise FileExistsError(target)
    with tempfile.TemporaryDirectory(dir=root) as folder:
        stage = Path(folder) / "files"
        stage.mkdir()
        for name, record in assets("bridge").items():
            if not name.endswith(".whl"):
                continue
            if Path(name).name != name:
                raise ValueError("invalid wheel filename")
            blob = verify(name, record, (cache / name).read_bytes())
            with zipfile.ZipFile(io.BytesIO(blob)) as wheel:
                for entry in wheel.namelist():
                    path = PurePosixPath(entry)
                    if path.is_absolute() or ".." in path.parts or "\\" in entry:
                        raise ValueError("invalid wheel member")
                wheel.extractall(stage)
        stage.rename(target)
    return target


if __name__ == "__main__":
    print(install(Path(os.environ["WASMER_RL_WHEELS"]), Path(os.environ["UNIFIED_OMNI_FIXTURES"])))
