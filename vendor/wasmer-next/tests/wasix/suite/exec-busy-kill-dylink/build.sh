# exec-busy-kill for code in a side module: a child that `dlopen`s `libside.so` and spins in it,
# on its main thread and on a second thread, dies of SIGKILL. Needs a wasixcc with `-pie` and
# `-shared` for wasm32-wasixv2.
##MappedDirectory: .:/t
##ExpectedStdout: side: signaled=1 sig=9
set -e
$CC -shared side.c -o libside.so
$CC -pie main.c -o main
