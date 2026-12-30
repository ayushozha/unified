# INT-02o · Lists and session state

Use a scalar count and the existing numeric argument budget. Reserve 32 arguments for scalar inputs and one for the count, leaving 31 elements. The first feed materializes a literal. A later feed restores each active row, executes checked appends and recomputes any requested sum from all live values. Publish only the live rows when execution succeeds.

The host keeps JSON state for WASIX transfer. A failed assertion or overflow can occur after an append. Do not publish the speculative list before transferring the prior state to Python. Assigning an append result requires binding `None` and uses WASIX. Direct list inputs, ambiguous reassignments, aliases and mixed effects also use WASIX.

[The local trial](../../records/INT-02o/03-blast-radius.md) measured 23.34 MiB of physical memory and 45.73 MiB of RSS after eight sweeps over 32 live checkouts. Separate held-out updates were faster than both Monty versions across six cases. First use and checkout p95 still favored Monty. Keep these cases outside the regular suite score.
