# INT-02o · Keep small integer lists between feeds

The base is the private INT-02m branch at 7dcb2fcf, built on 2cff8de2. Local main and origin/main both point to 2cff8de2. I checked the SDK and its history, the INT-02e through INT-02n branches, the prior PR and Linear searches, the SDK chapter, EC-60, EC-127 to EC-130 and EC-149. This offline timing window excludes new network checks. The compact interpreter is a separate dialect. INT-02m stores temporary comprehensions but discards the guest at the end of each feed. The default WASIX adapter already supports mutable lists.

For 32 concurrent mutable-list sessions, the three-run median dirty footprint and RSS in density-joint.csv are 982.50 and 1,184.59 MiB on jointfinal and 96.98 and 237.55 MiB on Monty 1.7. The hypothesis is that keeping bounded list values in the existing checkout state avoids a full WASIX interpreter per session. New programs still pay compilation and every update pays for a complete transfer and any requested reduction. Measure both costs separately.

## Source and mechanism

Under vendor/wasmer-next/lib/sdk/rl-python, python/wasmer_rl/compiled.py lines 67–125 and 156–221 keep JSON globals, enforce deadlines and exchange limits and switch to WASIX before effects. _numeric.py lines 94–134 and 247–424 implement checked arithmetic, temporary list storage and the bounded frontend. _records.py lines 10–58 use 64 numeric parameters, an active count and padding. src/lib.rs lines 88–160 and 251–311 expose Program.create, World.call and read-only snapshots. The world library in lib/sdk/world/src/lib.rs lines 378–500 discards failed state and meters each call. CPython 3.13.0rc2 Objects/listobject.c lines 503–527 and 630–635 and Python/bltinmodule.c lines 1763 and 2534 onward describe append, length and ordered sum semantics.

Reuse the compiler's checked integer expressions. In one feed allow one named list, literal creation, append and explicit length or full sum. Reserve room under the existing 64-argument limit for 32 scalar names and one count. The remaining 31 cells form the capacity. The guest owns the live length and rows in one private page. Pass the entire previous list on each update. Return a private copy of the live rows from a successful guest. Never cache answers, reuse a mutable world, re-run a previous feed or evaluate guest expressions in the host.

## Boundaries

Reject aliases, ambiguous type changes, mixed host calls, shadowed reductions, unsupported shapes, excessive state and arithmetic traps before publishing any update. Preserve the normal WASIX fallback, including Python's partial assignments when a later operation fails. Returning a list must not expose checkout state. The same source, syntax, fuel, global, transcript and message budgets apply. Verify exact capacity, zero length, signed overflow, shadowing, cancellation, distinct sessions, changed inputs and separate held-out workloads. The experiment is opt-in and unapproved.
