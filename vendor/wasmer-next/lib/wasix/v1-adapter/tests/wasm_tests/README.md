# WASIX v1 C and C++ guest fixtures

These sources come from the C/C++ guest suite of the former WASIX v1 runtime.
The adapter crate's `c_suite` integration test builds each case with the v1
compiler and runs it through `wasix_runtime::Machine`. See the [test guide](../../../../../docs/workflows/testing.md#wasix-v1-adapter)
for the compiler, filter and bless commands.

A fixture uses its shell build scripts, or a standalone `main.c` or
`main.cpp`. Build scripts must produce an executable named `main`. Cases live
in temporary directories so they can build and modify files without changing
the checkout. Arguments, environment, stdin and expected output use the
original suite's directive format. The runner checks the default exit status of zero unless the
fixture specifies `ExpectedExitCode` or `MustFail`.

Case names are the directory and configuration joined by `/`. A shell script
other than `build.sh` adds its stem between them. Keep one reason per entry in
`expected-failures.txt` and `excluded.txt`. Build failures always fail the
suite. Keep compiler artifacts out of the repository.
