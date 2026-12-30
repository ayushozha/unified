# INT-02o · Lists and session state

Use a scalar count and the existing numeric argument budget. Reserve 32 arguments for scalar inputs and one for the count, leaving 31 elements. The first feed materializes a literal. A later feed restores each active row, executes checked appends and recomputes any requested sum from all live values. Publish only the live rows when execution succeeds.

The host keeps JSON state for WASIX transfer. A failed assertion or overflow can occur after an append. Do not publish the speculative list before transferring the prior state to Python. Assigning an append result requires binding `None` and uses WASIX. Direct list inputs, ambiguous reassignments, aliases and mixed effects also use WASIX.
