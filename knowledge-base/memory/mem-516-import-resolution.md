# RT-01f · Borrowed import lookup

Native resolution can use both name slices without allocating owned lookup keys. Preserve exact tuple hashing and the first missing import error. Imports still own names after registration. A lookup by borrowed tuple must keep module and field boundaries intact. On a missing import, keep the full expected signature in the error. The benchmark includes name formatting, definition, linking and dropping the instance.

Borrowing import names cut setup time by 28.47%, 30.19% and 29.39% against main at 10, 100 and 1,000 imports. All three sizes beat alpha 5 by 4.19%, 13.66% and 11.18%. The highest sampled process footprint was 63.47 MiB against 58.09 MiB on main. Criterion adjusts the iteration count, so this difference cannot establish memory use per link.

The macOS arm64 build passed 87 release tests. Three cases cover this change.

- `entities::imports::test::registration_moves_owned_import_names`
- `first_missing_import_preserves_its_signature`
- `resolving_native_imports_allocates_only_the_result`

See the [two-order experiment](../../records/RT-01f/02-experiment-and-benchmark.json) and [limitations](../../records/RT-01f/03-blast-radius.md). The result applies to the local branch `feat/rt-01f-import-resolution` at `27bc66fa67`. Linux remains untested.
