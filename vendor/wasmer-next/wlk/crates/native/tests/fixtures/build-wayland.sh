#!/usr/bin/env bash
# Builds the Wayland acceptance fixtures: a native wl_shm server and the client the test runs
# under wlk-native. Needs pkg-config's wayland-client and wayland-server.
set -euo pipefail

here="$(cd -- "$(dirname -- "$0")" && pwd)"
src="$here/src"
out="${WAYLAND_OUT:-$here/wayland}"
cc="${CC:-gcc}"
mkdir -p "$out"

# shellcheck disable=SC2046
"$cc" -O2 -Wall -Wextra "$src/wl_server.c" -o "$out/wl_server" $(pkg-config --cflags --libs wayland-server)
# shellcheck disable=SC2046
"$cc" -O2 -Wall -Wextra "$src/wl_shm_client.c" -o "$out/wl_shm_client" $(pkg-config --cflags --libs wayland-client)
