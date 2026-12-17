# RL-12e · Apply checkout, pricing and risk changes inside the live guest

## Existing state

The frontier design on private main 81d8d91 specifies three application files in the guest. The only occurrences of these paths in the benchmark and SDK were in the design. No matching private PR, Linear issue or local implementation supplies service repairs. `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs::CowOverlayVfs` already supports writing, renaming and restoring files. `benchmarks/omniworld/engine/src/py_vm.rs` supplies those callbacks. The SDK's `images/guest_pytest.py` already collects results inside WASIX. The RL chapter requires that private grades stay outside the agent. The new scenario generator selects one service in half of each split. The numerical world uses risk and sales logic in `ChronoLab._arrivals` and `_deliver`.

## Plan

Keep the real operating loop. Give it two small override points and load three actual guest files for the service tasks. Each service has a documented call signature. Select a different broken calculation per template on the trusted side. Only the current sources enter the guest. Never mount the host's task generator. Accept small, pure single-return Python functions, with a checked syntax and fixed paths. Cache a function only after the validated source reaches the guest filesystem. Replace each file via a sibling temporary file and rename, following Python's `Path.replace` pattern. Exercise live model decisions and sales after a repair.

Reuse the SDK's pytest collection, explicit plugin list and importlib mode for public examples in a disposable working directory. Keep the original stdin contract. Private tests, hidden labels, scoring and inferred repair choices do not belong in this interpreter. Test malformed updates, file and function consistency, three bad services, before and after public checks, retained parents, rewind and repeated actions. Compare cached dispatch with reading the identical files each turn. Verify the complete book, fitted model and file hashes. The scope is bounded guest service edits, not an unrestricted host code runner.
