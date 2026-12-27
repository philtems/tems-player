#!/usr/bin/env bash
# Build the TeMS Player Windows executable, compress it with lxp, and create
# an English NSIS installer.
set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="TeMS Player"
APP_ID="tems-player"
APP_PUBLISHER="Philippe TEMESI"
APP_EXE="tems-player.exe"
APP_HELPER_EXE="ytdl-login.exe"
APP_TARGET="${WINDOWS_TARGET:-x86_64-pc-windows-gnu}"
DIST_DIR="${DIST_DIR:-$ROOT_DIR/dist/windows}"
PAYLOAD_DIR="$DIST_DIR/payload"
ICON_SOURCE="${APP_ICON_SOURCE:-$ROOT_DIR/icon/be.tems.tems-player.png}"
SF2_DIR="$ROOT_DIR/sf2"

fail() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

need_command() {
    command -v "$1" >/dev/null 2>&1 || fail "required command not found: $1"
}

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
    cat <<'EOF'
Usage: scripts/build-windows.sh

Environment variables:
  WINDOWS_TARGET   Rust target to build (default: x86_64-pc-windows-gnu)
  WIN_EXE          Use an existing Windows executable instead of building it
  WIN_YTDL_LOGIN_EXE
                   Use an existing YouTube login helper instead of building it
                   (defaults to ytdl-login.exe next to WIN_EXE when WIN_EXE is set)
  DIST_DIR         Output directory (default: dist/windows)
  APP_ICON_SOURCE  Source icon PNG (default: icon/be.tems.tems-player.png)
  MAKENSIS         Path to the makensis launcher (auto-detected otherwise)
EOF
    exit 0
fi

APP_VERSION="$(awk -F'"' '/^version = / { print $2; exit }' "$ROOT_DIR/Cargo.toml")"
[[ -n "$APP_VERSION" ]] || fail "unable to read the package version from Cargo.toml"
APP_VERSION_QUAD="$(awk -F'[.-]' '{
    gsub(/[^0-9]/, "", $1); gsub(/[^0-9]/, "", $2);
    gsub(/[^0-9]/, "", $3); gsub(/[^0-9]/, "", $4);
    printf "%s.%s.%s.%s", ($1 == "" ? 0 : $1), ($2 == "" ? 0 : $2), ($3 == "" ? 0 : $3), ($4 == "" ? 0 : $4)
}' <<< "$APP_VERSION")"

need_command lxp
need_command convert

if [[ -n "${WIN_EXE:-}" ]]; then
    [[ -f "$WIN_EXE" ]] || fail "WIN_EXE does not exist: $WIN_EXE"
    BUILT_EXE="$WIN_EXE"
    printf 'Using existing Windows executable: %s\n' "$BUILT_EXE"
    if [[ -z "${WIN_YTDL_LOGIN_EXE:-}" ]]; then
        WIN_DIR="$(dirname -- "$WIN_EXE")"
        if [[ -f "$WIN_DIR/$APP_HELPER_EXE" ]]; then
            WIN_YTDL_LOGIN_EXE="$WIN_DIR/$APP_HELPER_EXE"
        else
            fail "YouTube login helper not found: $WIN_DIR/$APP_HELPER_EXE (build it or set WIN_YTDL_LOGIN_EXE)"
        fi
    fi
else
    need_command cargo
    printf 'Building %s and %s for target %s...\n' "$APP_NAME" "$APP_HELPER_EXE" "$APP_TARGET"
    (cd "$ROOT_DIR" && cargo build --release --target "$APP_TARGET" --bin tems-player --bin ytdl-login)
    BUILT_EXE="$ROOT_DIR/target/$APP_TARGET/release/$APP_EXE"
    WIN_YTDL_LOGIN_EXE="$ROOT_DIR/target/$APP_TARGET/release/$APP_HELPER_EXE"
fi

[[ -f "$BUILT_EXE" ]] || fail "Windows executable not found: $BUILT_EXE"
[[ -f "$WIN_YTDL_LOGIN_EXE" ]] || fail "YouTube login helper not found: $WIN_YTDL_LOGIN_EXE"
[[ -f "$ICON_SOURCE" ]] || fail "application icon not found: $ICON_SOURCE"

MAKENSIS_BIN="${MAKENSIS:-}"
if [[ -z "$MAKENSIS_BIN" ]]; then
    if command -v makensis >/dev/null 2>&1; then
        MAKENSIS_BIN="$(command -v makensis)"
    elif command -v nsis-linux-makensis >/dev/null 2>&1; then
        MAKENSIS_BIN="$(command -v nsis-linux-makensis)"
    else
        fail "makensis not found; install nsis-linux-x64 or set MAKENSIS"
    fi
fi

printf 'Preparing payload in %s...\n' "$PAYLOAD_DIR"
rm -rf "$PAYLOAD_DIR"
mkdir -p "$PAYLOAD_DIR"

cp -f "$BUILT_EXE" "$PAYLOAD_DIR/$APP_EXE"
cp -f "$WIN_YTDL_LOGIN_EXE" "$PAYLOAD_DIR/$APP_HELPER_EXE"

if [[ -d "$SF2_DIR" ]]; then
    mkdir -p "$PAYLOAD_DIR/sf2"
    while IFS= read -r -d '' bank; do
        cp -f "$bank" "$PAYLOAD_DIR/sf2/"
    done < <(find "$SF2_DIR" -maxdepth 1 -type f -iname '*.sf2' -print0)
fi

mkdir -p "$DIST_DIR"
INSTALLER_ICON="$DIST_DIR/tems-player.ico"
printf 'Generating Windows icon from %s...\n' "$ICON_SOURCE"
convert "$ICON_SOURCE" -define icon:auto-resize=256,128,64,48,32,16 "$INSTALLER_ICON"

EXE_SIZE_BEFORE="$(stat -c '%s' "$PAYLOAD_DIR/$APP_EXE")"
printf 'Compressing %s with lxp --good...\n' "$PAYLOAD_DIR/$APP_EXE"
lxp --good "$PAYLOAD_DIR/$APP_EXE"
EXE_SIZE_AFTER="$(stat -c '%s' "$PAYLOAD_DIR/$APP_EXE")"
lxp -t "$PAYLOAD_DIR/$APP_EXE" >/dev/null
printf 'Compressed executable: %s -> %s bytes\n' "$EXE_SIZE_BEFORE" "$EXE_SIZE_AFTER"

HELPER_SIZE_BEFORE="$(stat -c '%s' "$PAYLOAD_DIR/$APP_HELPER_EXE")"
printf 'Compressing %s with lxp --good...\n' "$PAYLOAD_DIR/$APP_HELPER_EXE"
lxp --good "$PAYLOAD_DIR/$APP_HELPER_EXE"
HELPER_SIZE_AFTER="$(stat -c '%s' "$PAYLOAD_DIR/$APP_HELPER_EXE")"
lxp -t "$PAYLOAD_DIR/$APP_HELPER_EXE" >/dev/null
printf 'Compressed helper: %s -> %s bytes\n' "$HELPER_SIZE_BEFORE" "$HELPER_SIZE_AFTER"

OUTFILE="$DIST_DIR/TeMS-Player-Setup-$APP_VERSION.exe"
printf 'Building installer with %s...\n' "$MAKENSIS_BIN"
"$MAKENSIS_BIN" -WX -V2 \
    -DAPP_NAME="$APP_NAME" \
    -DAPP_ID="$APP_ID" \
    -DAPP_VERSION="$APP_VERSION" \
    -DAPP_VERSION_QUAD="$APP_VERSION_QUAD" \
    -DAPP_PUBLISHER="$APP_PUBLISHER" \
    -DAPP_COPYRIGHT="Copyright (c) $APP_PUBLISHER" \
    -DAPP_EXE="$APP_EXE" \
    -DAPP_ICON="$INSTALLER_ICON" \
    -DPAYLOAD_DIR="$PAYLOAD_DIR" \
    -DOUTFILE="$OUTFILE" \
    -DAPP_LANGUAGE="English" \
    "$ROOT_DIR/packaging/installer.nsi"

[[ -s "$OUTFILE" ]] || fail "installer was not produced: $OUTFILE"
MAGIC="$(od -An -tx1 -N2 "$OUTFILE" | tr -d ' \n')"
[[ "$MAGIC" == "4d5a" ]] || fail "installer is not a Windows PE file (magic: $MAGIC)"

printf '\nInstaller created: %s\n' "$OUTFILE"
printf 'Size: %s bytes\n' "$(stat -c '%s' "$OUTFILE")"
if command -v file >/dev/null 2>&1; then
    file "$OUTFILE"
fi
sha256sum "$OUTFILE"
