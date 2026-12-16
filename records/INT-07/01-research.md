# Gymnasium adapters for metered environments

The older benchmarks/omniworld/omniworld_core.py::OmniWorldEnv.step returns four fields, with one combined done flag and no declared Gymnasium spaces. The host package now has World.step, World.reset, Pool.step_batch and Pool.reset_batch in lib/sdk/rl-python/src/lib.rs. Keep the existing benchmark intact and expose these newer calls through an optional wasmer_rl.gymnasium module.

Follow the official [Env contract](https://gymnasium.farama.org/api/env/) and [VectorEnv contract](https://gymnasium.farama.org/api/vector/). The local Gymnasium 1.4.0 SyncVectorEnv.reset implementation provides the reference for integer seed expansion, selective reset and mask validation. Expose disabled autoreset in metadata. Accept discrete actions within the signed 32-bit guest range and every signed 32-bit observation. Validate actions and masks before executing a guest. Keep returned arrays independent of live environment state.

Use the upstream [environment checker](https://gymnasium.farama.org/api/utils/) and a standard time-limit wrapper. Exercise invalid actions, seeding, masked reset, traps after writes, termination and truncation, close, isolated installation with no Gymnasium dependency and an ordered comparison against Gymnasium's built-in synchronous runner. Only the Python distribution and its optional extras should change.
