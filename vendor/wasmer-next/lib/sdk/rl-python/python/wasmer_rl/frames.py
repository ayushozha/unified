"""Read image, audio and tensor observations from guest memory as NumPy arrays."""

from typing import NamedTuple, Optional

import numpy as np

from ._native import Pool, Snapshot, describe_frame, pool_snapshots


class Frame(NamedTuple):
    """A read-only array and its description. The array keeps its snapshot alive."""

    array: np.ndarray
    kind: str
    layout: Optional[str]
    colour: Optional[str]
    sample_rate: Optional[int]
    sequence: int
    timestamp_ns: int


def read(state, observation, *, verify=False):
    """View the frame at the address a guest returned, without copying it.

    Pass a World or a Snapshot. Set verify to check the guest's CRC-32.
    """
    snapshot = state if isinstance(state, Snapshot) else state.snapshot()
    about = describe_frame(snapshot, observation, verify)
    array = np.ndarray(
        about.pop("shape"),
        about.pop("dtype"),
        buffer=memoryview(snapshot),
        offset=about.pop("offset"),
        strides=about.pop("strides"),
    )
    return Frame(array, **about)


def read_pool(pool: Pool, observations):
    """View one frame per lane, in lane order."""
    return [read(s, o) for s, o in zip(pool_snapshots(pool), observations, strict=True)]


def stack(frames, out=None):
    """Copy frames of one kind, type and shape into a contiguous [frames, ...] array."""
    if not frames:
        raise ValueError("expected at least one frame")
    first = frames[0]
    key = (first.array.dtype, first.array.shape, *first[1:5])
    if first.kind == "png" or any((f.array.dtype, f.array.shape, *f[1:5]) != key for f in frames):
        raise ValueError("frames differ in kind, type or shape, or are PNG files")
    return np.stack([f.array for f in frames], out=out)
