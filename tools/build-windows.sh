#!/usr/bin/env bash
# Cross-builds the Windows executable from WSL (or any Linux with access to a
# Visual Studio + Windows SDK installation), using the LLD linker that ships
# with Rust. On Windows itself, a plain `cargo build --release` is enough.
#
#   tools/build-windows.sh            release build
#   tools/build-windows.sh --debug    debug build (keeps the console window)
#
# Override discovery with MSVC_LIB, SDK_UM_LIB and SDK_UCRT_LIB if needed.
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=x86_64-pc-windows-msvc
PROFILE_ARGS=(--release)
PROFILE_DIR=release
if [[ "${1:-}" == "--debug" ]]; then
    PROFILE_ARGS=()
    PROFILE_DIR=debug
fi

newest() { # newest <glob>: the last match in version order
    local matches
    matches=$(compgen -G "$1" | sort -V | tail -n 1) || true
    printf '%s' "$matches"
}

VS_ROOTS="/mnt/c/Program Files/Microsoft Visual Studio/*/*/VC/Tools/MSVC/*/lib/x64"
VS_ROOTS_X86="/mnt/c/Program Files (x86)/Microsoft Visual Studio/*/*/VC/Tools/MSVC/*/lib/x64"
MSVC_LIB=${MSVC_LIB:-$(newest "$VS_ROOTS")}
MSVC_LIB=${MSVC_LIB:-$(newest "$VS_ROOTS_X86")}
SDK_UM_LIB=${SDK_UM_LIB:-$(newest "/mnt/c/Program Files (x86)/Windows Kits/10/Lib/*/um/x64")}
SDK_UCRT_LIB=${SDK_UCRT_LIB:-$(newest "/mnt/c/Program Files (x86)/Windows Kits/10/Lib/*/ucrt/x64")}

for dir in "$MSVC_LIB" "$SDK_UM_LIB" "$SDK_UCRT_LIB"; do
    if [[ -z "$dir" || ! -d "$dir" ]]; then
        echo "error: could not find the MSVC or Windows SDK libraries." >&2
        echo "Install the 'Desktop development with C++' workload in Visual Studio," >&2
        echo "or set MSVC_LIB, SDK_UM_LIB and SDK_UCRT_LIB." >&2
        exit 1
    fi
done

if ! rustup target list --installed | grep -qx "$TARGET"; then
    rustup target add "$TARGET"
fi

# Flags are separated by the unit separator so paths may contain spaces.
# They replace the ones in .cargo/config.toml, hence the static C runtime
# is asked for again here.
SEP=$'\x1f'
export CARGO_ENCODED_RUSTFLAGS="-Ctarget-feature=+crt-static${SEP}-Clinker=rust-lld${SEP}-Clinker-flavor=lld-link${SEP}-Lnative=${MSVC_LIB}${SEP}-Lnative=${SDK_UM_LIB}${SEP}-Lnative=${SDK_UCRT_LIB}"

cargo build --target "$TARGET" "${PROFILE_ARGS[@]}"
echo "built target/$TARGET/$PROFILE_DIR/super-v-manager.exe"
