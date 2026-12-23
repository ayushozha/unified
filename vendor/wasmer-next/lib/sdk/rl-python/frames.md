# Image, audio and tensor observations

A guest can publish an array instead of an integer. It writes a [frame header](../../../wlk/crates/observation-frames/README.md) and the data in its memory, then returns the header's address as its observation. NumPy is required.

```python
import numpy as np
from wasmer_rl import Pool, World, frames

world = World.create(source)
address, _ = world.reset(seed=0)
frame = frames.read(world, address)
print(frame.kind, frame.layout, frame.array.shape, frame.array.dtype, frame.sequence)

pool = Pool(world, 64)
rows = pool.step_batch([0] * 64)
views = frames.read_pool(pool, [row[0] for row in rows])
batch = frames.stack(views)  # one contiguous [64, ...] array
```

`frame.array` is read-only and reads the committed snapshot in place. It keeps the snapshot alive, so later steps, rewinds or deleting the world never change it. Keep only the frames you need: each one holds that world's changed pages. `frames.stack` makes the one copy into a batch, and accepts a reusable `out` array.

A malformed header raises `ValueError`. Pass `verify=True` to also check the guest's CRC-32. A PNG frame is a one-dimensional `uint8` array with the file's bytes; decode it with your image library.

The Gymnasium and OpenEnv adapters still describe integer observations only. Call `frames.read` or `frames.read_pool` yourself.
