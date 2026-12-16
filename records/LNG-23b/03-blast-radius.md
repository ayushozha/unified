# LNG-23b · A digest-checked POSIX shell for WASIX

Build dash 0.5.13.5 from verified source. Opt in by name to add it to the private command workspace. Existing sessions keep their original packages.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Forking guest commands has significant overhead. | The dash process settled near 736 MB after 21 commands. Neither peak memory nor compression was measured. Final physical footprint and RSS were 761,103,968 and 1,063,763,968 bytes, then 736,364,104 and 939,999,232 bytes. |
| Determinism and branch isolation | Verify the input source and packaged output on every build. | Two clean builds produced the same module. Literal positional arguments remained data. A decoy file did not affect explicit pipe input. |
| Security and escape surface | Use a closed set of package names. Disable guest networking and host mounts. | Rejected duplicate, unknown and path-like names, an ungranted command and a one-byte archive change. |
| Cross platform parity | Use upstream source with native build tools and the WASIX C compiler. | Only macOS arm64 was tested. Other compiler versions can change output bytes and fail verification. |
| Compiler tier compatibility | Use the Asyncify build for fork and leave WebAssembly optimization enabled for the final link. | The default native compiler executed pipes, command substitution and here-documents. No other backends tested. |
| Api and abi stability | Add one optional keyword to shell_image. Keep the host ABI unchanged. | Existing callers still receive the base image and cannot directly launch dash. |
| Hot path latency impact | Compare the same data and commands in separate processes. | Dash improved median time but its slowest sample was about 243 ms versus 201 ms for Bash. Sixty warm trials per shell provide a coarse tail estimate. Warm p50 / p95 / p99 were 121,889,833 / 184,412,584 / 201,321,334 ns, then 102,548,500 / 148,781,250 / 242,832,375 ns. Throughput was 7.72 and 9.34 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 3 integration tests passed with the installed local SDK.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Both shells produced identical expected results across 122 executions. Dash also reported an upstream pipeline failure hidden by this Bash package.
- The clean source build matched the expected archive digest.
- Four existing pipeline and file workflow tests passed.

Use explicit stdin for ripgrep. The WASIX port can search unrelated files when it guesses its input. Only noninteractive shell behavior was tested. Git is pending and LNG-23 remains partial.
