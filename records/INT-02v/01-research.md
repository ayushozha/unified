# INT-02v · Index dense exported function names by local number

## Current path

Personal main `2cff8de29af3993493ab646fd029f4b62b29ae37` has no separate production branch. The loader metadata file is unchanged since the vendor import and matches both jointfinal and shared. I checked its history, the loader and execution docs, local branches, Unified PRs and Linear. PRs 2 and 8 concern snapshots. ENG-16c covers guest callback handles. None provides this metadata lookup.

In `vendor/wasmer-next/lib/wasix/dylink/src/metadata.rs`, both raw and compiled modules flow through the same validated metadata construction. The first declaration of an exported function chooses its lookup name, even if a later alias sorts first alphabetically. `runtime/graph.rs::Graph::function` asks `Module::function_name` for that name and then asks the current instance for the typed function. It must still handle missing indices and exports.

In the shared loader profile, 248 of 5,447 sampled launch stacks included `Graph::function`. Of those, 132 stopped in that frame and 116 descended to the engine export lookup. This is a small possible gain. The profile SHA-256 is `778f4e91cceb3435633efde40624f3e3a069f3307d45b7a1bef3dde69144090a`. A static inspection of the export sections in the pinned Python WebC found four large function ranges with 54–77 percent of indices exported and a smaller range at 41 percent. These are package observations only.

## Trial

Keep the ordered map while collecting first aliases. After validation, use a boxed slice of optional boxed names only if its entire payload fits in the map's original key and string storage. Subtract the first index to avoid paying for a missing prefix. Keep the existing tree for sparse or empty inputs and when reservation fails. Preserve the original conservative tree charge, even for compact ranges, and include the new metadata representation in the enclosing size calculation. The cache limits stay fixed.

A second live-handle cache would require store-specific ownership and invalidation. This change holds only immutable names and leaves the final type and instance lookup untouched. Test first aliases, gaps, empty names, missing indices, extreme sparse ranges and allocation accounting. Verify the isolated patch on the profiled source before comparing equal warm checkouts, tails and memory. The extra conversion can increase initial preparation cost.
