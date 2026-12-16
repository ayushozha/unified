#!/bin/sh
# Force the host registration result while exercising the real crt and libc paths.
set -eu
$CC main.c -Wl,--wrap=__wasixv2_ext_signal_callback_register -o main
