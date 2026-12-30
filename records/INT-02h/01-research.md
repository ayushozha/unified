# INT-02h · Reuse the WASIX compiler across independent Python sessions

## Baseline

The personal remote's main at 81d8d915 includes the native SDK. It has no rl-python MontySession. The local Python work up through a3302746 is unmerged. There are no matching open or merged Monty PRs, no Linear result for MontySession with WASIX, and no separate production branch. The SDK and integration domain and the crate indices cover the client, sandbox and command bridge. The existing Python snapshot note warns that restoring memory alone misses guest allocator state.

In the unmodified Monty 1.7.0 standalone program diagnostic, 41 scripts reached WASIX and took a median 2,454 ms per initial checkout including execution. This is a diagnostic, not a speed comparison. Session::_python wraps a new monty.Monty for every fallback. MontySession::_run goes through WorldConfig.sandbox, CommandWorld::open and Runner::new. It repeatedly reads or copies the same 43 MiB WebC and then makes and shuts down a runtime, offline Wasmer client, temporary module cache and sandbox.

## Reuse and isolation

Follow the existing SDK in vendor/wasmer-next/lib/sdk/native. In client.rs Wasmer::load_package accepts PackageSource::Webc. PackageSource::Package reuses resolved immutable code. In wasix/compiler.rs the loader checks the client's existing engines and module cache. SandboxBuilder::package creates a new namespace per sandbox and prunes dead weak registrations. Sandbox::close waits for live processes and cleanup. The default command environment API should keep its existing lifetime.

Keep the client and the verified Python package scoped to the Python pool, lazily initialized on first WASIX fallback. For each lease create a fresh sandbox and close that sandbox after its guest finishes. The last owner shuts down the client. No warming with test code. No guest memory, globals, host files, network, mutable filesystem or callbacks shared. No deserialization of external native artifacts. Reusing one live session, sharing a workspace or persisting an on-disk cache across callers would give weaker isolation.

## Verification plan

Run failure-first tests for separate workspaces and Python globals, overlapping checkouts, one-time package validation, exception cleanup and pool reentry. Verify deadlines, replay and cancellation, bounded output and tool exchanges, default sandbox behavior, and lazy operation for numeric-only callers. Run the Python suite and compare repeated fresh checkouts with the prior release on identical inputs. Report first use separately from steady state. Measure physical footprint and RSS and check for growth after releasing the client.
