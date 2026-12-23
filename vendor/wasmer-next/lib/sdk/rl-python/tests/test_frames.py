"""Read observation frames that a real guest wrote."""

import gc
from pathlib import Path

import pytest

np = pytest.importorskip("numpy")

from wasmer_rl import Pool, World, frames

SOURCE = Path(__file__).resolve().parents[2] / "world/tests/fixtures/frames.wat"


@pytest.fixture(scope="module")
def world():
    return World.builder(SOURCE.read_bytes()).fuel(100_000_000).create()


def words(first, count):
    return np.arange(first, first + count, dtype="<u4")


@pytest.mark.parametrize(
    "seed, dtype, shape, about",
    [
        (0, "u1", (84, 84, 4), ("image", "HWC", None, None)),
        (1, "u1", (224, 224, 3), ("image", "HWC", "RGB", None)),
        (2, "u1", (1080, 1920, 3), ("image", "HWC", "RGB", None)),
        (3, "<i2", (48000, 2), ("audio", "interleaved", None, 48000)),
        (4, "<f4", (4, 256), ("tensor", None, None, None)),
    ],
)
def test_views_share_snapshot_memory(world, seed, dtype, shape, about):
    env = world.fork()
    env.reset(seed=seed)
    observation = env.step(2)[0]
    state = env.snapshot()
    frame = frames.read(state, observation)
    assert (frame.array.dtype, frame.array.shape, frame[1:5]) == (np.dtype(dtype), shape, about)
    assert (frame.sequence, frame.timestamp_ns) == (1, 16_666_667)
    base = np.frombuffer(state, dtype=np.uint8)
    assert frame.array.ctypes.data == base.ctypes.data + 65536
    assert not frame.array.flags.writeable and not frame.array.flags.owndata
    expected = words(3, frame.array.nbytes // 4)
    if seed == 4:
        expected = expected.astype("<f4")
    assert frame.array.tobytes() == expected.tobytes()


def test_array_outlives_the_world(world):
    env = world.fork()
    observation, _ = env.reset(seed=0)
    array = frames.read(env, observation).array
    env.step(9)
    del env
    gc.collect()
    assert array.tobytes() == words(0, 84 * 84).tobytes()
    with pytest.raises(ValueError):
        array[0, 0, 0] = 1


def test_png_and_invalid_frames(world):
    env = world.fork()
    observation, _ = env.reset(seed=5)
    png = frames.read(env, observation)
    assert png.kind == "png" and png.array.tobytes().startswith(b"\x89PNG")
    with pytest.raises(ValueError, match="PNG"):
        frames.stack([png])
    with pytest.raises(ValueError, match="no checksum"):
        frames.read(env, observation, verify=True)
    with pytest.raises(ValueError, match="does not fit"):
        frames.read(env, env.step(-2)[0])
    with pytest.raises(ValueError, match="32 bits"):
        frames.read(env, 2**32)
    env.call("poke", 1080, -1)
    with pytest.raises(ValueError, match="does not match"):
        frames.read(env, observation)


def test_pool_batch(world):
    pool = Pool(world, 8, workers=2)
    pool.reset_batch([0] * 8)
    rows = pool.step_batch([100 * lane for lane in range(8)])
    views = frames.read_pool(pool, [row[0] for row in rows])
    out = np.empty((8, 84, 84, 4), np.uint8)
    assert frames.stack(views, out) is out and out.flags.c_contiguous
    for lane, image in enumerate(out):
        assert image.tobytes() == words(100 * lane + 1, 84 * 84).tobytes()
    other = world.fork()
    observation, _ = other.reset(seed=1)
    with pytest.raises(ValueError, match="differ"):
        frames.stack([views[0], frames.read(other, observation)])
    with pytest.raises(ValueError):
        frames.stack([])
