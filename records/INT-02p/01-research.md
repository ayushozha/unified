# INT-02p · Check Unicode indexing inside integer loops

The base is INT-02o at 2d6c1d82. Local main and origin/main are at 2cff8de2. I checked the SDK and its history, the INT-02e through INT-02o branches, previous local PR and Linear research, the SDK chapter, the generated crate index and EC-127 through EC-130, EC-149 and EC-151. Fresh network checks are outside this offline experiment. The optional compiler can transfer small integer lists. It cannot yet index text. The existing interpreter handles strings through WASIX.

The pinned Monty source at 46a2daa8 has small ASCII and Unicode programs using indexed characters in integer loops. Its separate large literal and seeded offset programs require other features or exceed the current parser bounds. Keep those exclusions. The hypothesis is that one metered loop over a fixed-width code-point array can avoid repeated interpreter dispatch without changing or removing the indexing work. First-use compilation cost may dominate short jobs.

## Source and design

Under vendor/wasmer-next/lib/sdk/rl-python, python/wasmer_rl/_numeric.py lines 93–164 copy successful guest array results. Lines 188–264 and 438–550 restrict names, expressions, statements, checked arithmetic, effects and parser limits. compiled.py lines 101–124 and 166–196 transfer JSON state and check the combined request before publishing updates. src/lib.rs lines 88–160 and 251–311 expose import-free Program calls and read-only snapshots.

CPython 3.13.0rc2 Objects/unicodeobject.c lines 11429, 11993, 12265 and 13724 implement indexing, length, repetition and negative-index adjustment. Python/bltinmodule.c line 1977 reads a single Unicode code point for ord. Use Python's standard UTF-32 little-endian codec for literal bytes and decoding the final guest memory. Only the guest computes repetition, normalizes indexes, checks bounds and loads characters.

Accept one literal-derived string per feed. Keep the 2,048-byte source bound. Only string tokens may contain non-ASCII text. Keep the syntax, name, fuel and message budgets. Use one private page, four bytes per code point. This avoids UTF-8 byte indexing and an unbounded offset table. The existing request check includes previous globals, current inputs, source, bindings and all updated state. Oversized, shadowed, ambiguous or effectful cases must take the ordinary WASIX route before publishing any update. A later feed that reads the saved string can transfer it to WASIX without evaluating earlier source again.

Verify the entire guest memory prefix and final globals, positive and negative indexes, empty strings, non-ASCII characters, combining marks, changed repetition counts, shorter replacement values, arithmetic failure, unbound and shadowed builtins, capacity and prior state near the wire limit. Never change the input programs, bypass their assertions or cache results.
