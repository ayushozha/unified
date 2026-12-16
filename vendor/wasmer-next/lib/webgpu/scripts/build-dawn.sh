#!/bin/sh
# Builds the Dawn revision the `dawn` feature is written against, and installs
# its headers and monolithic static library where build.rs looks for them:
#
#   scripts/build-dawn.sh [prefix]    # default: third_party/dawn/install
#
# Then run cargo build. Set WASMER_WEBGPU_DAWN_DIR=prefix for a custom prefix.
#
# Needs git, cmake, ninja and a C++20 compiler; Dawn fetches the rest of its
# dependencies itself. DAWN_SOURCE and DAWN_BUILD override where the checkout
# and the build tree go. A DAWN_SOURCE that is not a git checkout is built as
# it is, without fetching anything: Dawn at DAWN_REVISION with its
# dependencies already in third_party/ (tools/fetch_dawn_dependencies.py), as
# a build without network (Nix) prepares it. DAWN_CMAKE_ARGS goes to CMake last and can override
# the options below; a headless server build, for instance, sets
# DAWN_CMAKE_ARGS="-DDAWN_USE_X11=OFF -DDAWN_USE_WAYLAND=OFF".
#
# The checkout's Abseil is edited in place to build in a namespace of its own
# (see ABSL_NAMESPACE). A prepared source tree has to carry that edit already,
# or be writable.
set -eu

# The revision whose webgpu.h is spec/webgpu.h: Dawn's own pin of
# webgpu-headers must be the commit spec/ was taken from (checked below).
DAWN_REVISION=432d5a4f703606c6a48b14fbae581bc04a089099
# Dawn's Abseil goes in an inline namespace of its own. Abseil from head puts
# its symbols in plain `absl::`, as does the Abseil in V8's prebuilt library,
# so a binary that links both (the CLI with webgpu and napi-v8) would resolve
# one library's calls to the other's copy, of another Abseil revision.
ABSL_NAMESPACE=wasmer_dawn

ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=${DAWN_SOURCE:-$ROOT/third_party/dawn/src}
OUT=${DAWN_BUILD:-$ROOT/third_party/dawn/out}
PREFIX=${1:-$ROOT/third_party/dawn/install}
STAMP=$PREFIX/.dawn-revision
# What the stamp says of an install of this script's making: its revision,
# the Abseil namespace it was built with and, on Linux, that it is sealed
# (below). An older install of the same revision is none of these.
INSTALLED="$DAWN_REVISION absl=$ABSL_NAMESPACE"
if [ "$(uname -s)" = Linux ]; then
    INSTALLED="$INSTALLED sealed"
fi

# An install of this revision is kept (a cache CI restores, for one).
if [ -f "$STAMP" ] && [ "$(cat "$STAMP")" = "$INSTALLED" ] && [ -f "$PREFIX/include/webgpu/webgpu.h" ]; then
    echo "Dawn $DAWN_REVISION is already installed in $PREFIX"
    exit 0
fi

FETCH_DEPENDENCIES=ON
if [ -e "$SRC" ] && [ ! -d "$SRC/.git" ]; then
    # A prepared source tree; the webgpu.h check below catches a wrong one.
    FETCH_DEPENDENCIES=OFF
else
    if [ ! -d "$SRC/.git" ]; then
        mkdir -p "$(dirname "$SRC")"
        git init -q "$SRC"
        git -C "$SRC" remote add origin https://dawn.googlesource.com/dawn
    fi
    if [ "$(git -C "$SRC" rev-parse -q --verify HEAD 2>/dev/null || true)" != "$DAWN_REVISION" ]; then
        # Undo the Abseil namespace (below) of an earlier build: Dawn's
        # dependency fetch cannot move a modified Abseil to another revision.
        git -C "$SRC/third_party/abseil-cpp" checkout -q -- absl/base/options.h 2>/dev/null || true
        git -C "$SRC" fetch -q --depth 1 origin "$DAWN_REVISION"
        git -C "$SRC" checkout -q --detach "$DAWN_REVISION"
    fi
fi

# A backend per platform, and only the shading-language writers it needs.
case "$(uname -s)" in
    Darwin)
        PLATFORM="-DDAWN_ENABLE_METAL=ON -DDAWN_ENABLE_VULKAN=OFF
                  -DTINT_BUILD_SPV_WRITER=OFF -DTINT_BUILD_HLSL_WRITER=OFF"
        ;;
    Linux)
        PLATFORM="-DDAWN_ENABLE_VULKAN=ON -DDAWN_USE_X11=ON -DDAWN_USE_WAYLAND=ON
                  -DTINT_BUILD_HLSL_WRITER=OFF"
        ;;
    MINGW* | MSYS* | CYGWIN*)
        PLATFORM="-DDAWN_ENABLE_D3D12=ON -DDAWN_ENABLE_VULKAN=OFF -DTINT_BUILD_SPV_WRITER=OFF"
        ;;
    *)
        echo "build-dawn.sh: no Dawn backend configured for $(uname -s)" >&2
        exit 1
        ;;
esac

# DAWN_SUPPORTS_CXX_MODULES=OFF: the bindings need no C++ module, and GCC 13
# cannot scan one (CMake refuses to generate the build).
# shellcheck disable=SC2086 # PLATFORM and DAWN_CMAKE_ARGS are lists of arguments
cmake -S "$SRC" -B "$OUT" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$PREFIX" \
    -DDAWN_FETCH_DEPENDENCIES=$FETCH_DEPENDENCIES \
    -DDAWN_ENABLE_INSTALL=ON \
    -DDAWN_BUILD_MONOLITHIC_LIBRARY=STATIC \
    -DDAWN_ENABLE_OPENGLES=OFF \
    -DDAWN_ENABLE_DESKTOP_GL=OFF \
    -DDAWN_ENABLE_NULL=OFF \
    -DDAWN_BUILD_SAMPLES=OFF \
    -DDAWN_BUILD_TESTS=OFF \
    -DDAWN_BUILD_BENCHMARKS=OFF \
    -DDAWN_BUILD_NODE_BINDINGS=OFF \
    -DDAWN_BUILD_PROTOBUF=OFF \
    -DDAWN_USE_GLFW=OFF \
    -DDAWN_SUPPORTS_CXX_MODULES=OFF \
    -DTINT_BUILD_TESTS=OFF \
    -DTINT_BUILD_CMD_TOOLS=OFF \
    -DTINT_BUILD_BENCHMARKS=OFF \
    -DTINT_BUILD_FUZZERS=OFF \
    -DTINT_BUILD_IR_BINARY=OFF \
    -DTINT_BUILD_SPV_READER=OFF \
    -DTINT_BUILD_GLSL_WRITER=OFF \
    -DTINT_BUILD_GLSL_VALIDATOR=OFF \
    $PLATFORM \
    ${DAWN_CMAKE_ARGS:-}

# Configuring fetched Abseil; set its namespace before anything is compiled,
# in the checkout's own options.h (Abseil's way: the file has no -D hooks).
# Ninja rebuilds what includes options.h when the lines change. A line may
# end in a carriage return (a checkout with core.autocrlf).
OPTIONS="$SRC/third_party/abseil-cpp/absl/base/options.h"
namespaced() {
    grep -q "^#define ABSL_OPTION_USE_INLINE_NAMESPACE 1[[:space:]]*\$" "$OPTIONS" &&
        grep -q "^#define ABSL_OPTION_INLINE_NAMESPACE_NAME $ABSL_NAMESPACE[[:space:]]*\$" "$OPTIONS"
}
if [ ! -f "$OPTIONS" ]; then
    echo "build-dawn.sh: Dawn has no Abseil options.h at $OPTIONS" >&2
    exit 1
fi
if ! namespaced; then
    # A prepared source tree may be read-only (Nix's store, which root can
    # write to but must not): it has to come with the namespace set. sed -i
    # writes a new file next to the old one, so the directory counts too.
    case "$OPTIONS" in
    /nix/store/*) WRITABLE=no ;;
    *) if [ -w "$OPTIONS" ] && [ -w "$(dirname "$OPTIONS")" ]; then WRITABLE=yes; else WRITABLE=no; fi ;;
    esac
    if [ "$WRITABLE" = no ]; then
        echo "build-dawn.sh: $OPTIONS is read-only and does not set Abseil's namespace;" \
            "a prepared source tree needs ABSL_OPTION_USE_INLINE_NAMESPACE 1 and" \
            "ABSL_OPTION_INLINE_NAMESPACE_NAME $ABSL_NAMESPACE there" >&2
        exit 1
    fi
    sed -i.orig \
        -e "s/^#define ABSL_OPTION_USE_INLINE_NAMESPACE 0[[:space:]]*\$/#define ABSL_OPTION_USE_INLINE_NAMESPACE 1/" \
        -e "s/^#define ABSL_OPTION_INLINE_NAMESPACE_NAME .*/#define ABSL_OPTION_INLINE_NAMESPACE_NAME $ABSL_NAMESPACE/" \
        "$OPTIONS"
    rm -f "$OPTIONS.orig"
fi
if ! namespaced; then
    echo "build-dawn.sh: could not set Abseil's namespace in $OPTIONS" >&2
    exit 1
fi

# Dawn implements the header it pins; the guest is built against spec/'s.
if ! cmp -s "$SRC/third_party/webgpu-headers/src/webgpu.h" "$ROOT/spec/webgpu.h"; then
    echo "build-dawn.sh: Dawn $DAWN_REVISION implements a webgpu.h other than spec/webgpu.h" >&2
    exit 1
fi

cmake --build "$OUT"
cmake --install "$OUT"

# Seal the static library: nothing but the C API (wgpu*) may meet the
# embedder's own symbols. Dawn bundles Abseil, Tint and SPIRV-Tools, and an
# embedder that links another library bundling one of them (V8 has Abseil)
# would otherwise get duplicate symbols, or share one copy's inline functions
# and COMDAT groups with the other, which need not match.
#
# The library is linked into one relocatable object. Every symbol it defines
# other than the C API, and every COMDAT group signature, gets the prefix
# wasmer_dawn_, and what can be local (all but GCC's STB_GNU_UNIQUE
# symbols) is made local. Renaming is what matters: the linker merges COMDAT
# groups by their signature's name, whatever the symbol's binding.
if [ "$(uname -s)" = Linux ]; then
    LIBRARY=$PREFIX/lib/libwebgpu_dawn.a
    SEAL=$(mktemp -d)
    ${LD:-ld} -r --whole-archive "$LIBRARY" -o "$SEAL/webgpu_dawn.o"
    nm --defined-only -g "$SEAL/webgpu_dawn.o" | awk 'NF == 3 && $3 ~ /^wgpu/ { print $3 }' > "$SEAL/api"
    {
        nm --defined-only -g "$SEAL/webgpu_dawn.o" | awk 'NF == 3 && $3 !~ /^wgpu/ { print $3 }'
        readelf -gW "$SEAL/webgpu_dawn.o" | sed -n 's/^COMDAT group section \[ *[0-9]*\] `\.group'"'"' \[\([^]]*\)\].*/\1/p' | grep -v '^wgpu'
    } | sort -u | awk '{ print $1 " wasmer_dawn_" $1 }' > "$SEAL/rename"
    objcopy --redefine-syms="$SEAL/rename" --keep-global-symbols="$SEAL/api" "$SEAL/webgpu_dawn.o"
    LEAKED=$(nm --defined-only -g "$SEAL/webgpu_dawn.o" | awk 'NF == 3 && $3 !~ /^(wgpu|wasmer_dawn_)/' | wc -l)
    UNRENAMED=$(readelf -gW "$SEAL/webgpu_dawn.o" | grep '^COMDAT group section' | grep -v '\[\(wgpu\|wasmer_dawn_\)' | wc -l)
    if [ "$LEAKED" -ne 0 ] || [ "$UNRENAMED" -ne 0 ]; then
        echo "build-dawn.sh: sealing left $LEAKED symbols and $UNRENAMED COMDAT groups under their own names" >&2
        exit 1
    fi
    rm -f "$LIBRARY"
    ar rcs "$LIBRARY" "$SEAL/webgpu_dawn.o"
    rm -rf "$SEAL"
fi

echo "$INSTALLED" > "$STAMP"
echo "Dawn $DAWN_REVISION installed in $PREFIX"
