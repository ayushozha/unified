# INT-02p · Literal text and checked indexing

The parser admits at most 2,048 UTF-8 bytes. Non-ASCII characters belong in string tokens only. One literal occupies the beginning of a private Wasm page as little-endian UTF-32. The guest repeats its code points and checks each index. Normalize a negative index once before the unsigned comparison. Keep `ord`, `len` and `range` subject to ordinary shadowing rules. Defer an unpaired surrogate to WASIX.

One page holds 16,384 code points. The separate request limit applies to the complete escaped JSON payload. A large result can fit in the page while exceeding that limit when combined with existing values. Check each projected update while text remains live. If a future request itself is too large to transfer with the earlier state, raise `MessageLimitError` before execution. A smaller subsequent request can still use the earlier state. Never split the transfer into hidden feeds.
