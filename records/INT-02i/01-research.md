# INT-02i · Reuse compiled Python across separate checkouts

## Baseline and scope

At `2cff8de2` in ayushozha/unified, the only release line is main. The repository has no production or integration branch. No matching GitHub PR or Linear task covered sharing the client in the Monty adapter. INT-02 already supports interactive sessions. The unmerged INT-02h branch (`1d04a24a`) shares a client and a resolved WebC but also depends on the compact interpreter and predates the effect ledger. This change brings the client reuse alone onto main.

In `vendor/wasmer-next/lib/sdk/rl-python`, `python/wasmer_rl/compiled.py::Session._python` (100–119) makes a fresh pool on each fallback. `python/wasmer_rl/monty.py::Monty.__init__` (89–95) reads and hashes the same 44,680,028-byte package. `MontySession._run` (140–151) opens a new command environment. `src/commands.rs::Runner::new` (61–129) recreates the runtime, private cache, client, sandbox and package. The `src/commands/rpc.rs::execute` path (192–321) must continue enforcing each call's grants, deadline, cancellation, recording and optional host-effect ledger. Earlier INT-02h phase measurements show that even with a shared compiler each guest still has material startup cost. The new build needs separate measurements.

## Design and alternatives

Follow the native SDK's existing `client.rs::Wasmer::packages` and `Packages::load`, `package.rs::Package`, `wasix/compiler.rs::ClientState` and `sandbox.rs::Sandbox::close`. The resolved package is immutable and the client already shares its compilation cache across sandboxes. Create them once on demand for a pool. Give each checkout a separate workspace, interpreter, process, callback table and bounded tape. Close its sandbox on every exit. Keep the shared owner alive until the last checkout ends. Continue to use the normal private client for general command environments.

Reusing live Python globals or a writable workspace would let one checkout see another's changes. A global cache or an on-disk artifact shared by independent callers would extend the trust and lifetime of code beyond the pool. Neither is needed. No new compiler, ABI, runtime dependency or alternate interpreter.

## Checks planned

Check overlapping and repeated checkouts, faults and cancellation, private files and module state, pool reentry, a checkout that outlives its pool, one package read, and numeric-only operation without fixtures. Check existing RPC, effect-ledger, interactive Python and compiled adapter tests. Compare cold and warm execution including checkout and release on identical programs. Measure physical footprint and resident memory separately, and retain failed and unmatched cases.
