# Host symlinks in a mapped directory whose targets lie outside it. `root/` is mapped to /data;
# `outside-dir/` and `outside-secret.txt` next to it are not mapped, and links in root/d1 point
# at them with relative (`..`) and absolute host targets. root/d1/d2l stays inside.
# See <https://github.com/wasmerio/wasmer/pull/6731>.
##MappedDirectory: root:/data
##MappedDirectory: $temp:/outside-dir
##CurrentDirectory: /data
##ExpectedFile: outside-dir/secret.txt:outside-secret
##ExpectedFile: outside-secret.txt:outside-secret
##ExpectedStdout: PASS
set -eu
$CC main.c -o main

here="$(pwd)"
rm -rf root outside-dir outside-secret.txt
mkdir -p root/d1 root/d2 outside-dir
printf 'Symlink test' > root/d2/test.txt
printf 'outside-secret' > outside-dir/secret.txt
printf 'outside-secret' > outside-secret.txt
ln -s ../d2 root/d1/d2l
ln -s ../../outside-dir root/d1/outside
ln -s ../../../../../../../../outside-dir root/d1/up
ln -s outside root/d1/chain
ln -s ../../outside-secret.txt root/d1/outside-file
ln -s "$here/outside-dir" root/d1/abs-dir
ln -s "$here/outside-secret.txt" root/d1/abs-file
