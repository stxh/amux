#!/usr/bin/env bash
# Builds the Linux release artifact for one architecture (x64 or arm64):
#   dist/amux-<version>-linux-<arch>.tar.gz
#
# The tarball contains the statically linked amux binary (Ghostty engine, fonts
# and the icon are all inside it), a .desktop entry, the icon and a small
# install.sh that copies everything under ~/.local.
#
# Run from the repository root (the script also works from elsewhere):
#   bash installer/linux.sh                                  # host architecture
#   bash installer/linux.sh --target aarch64-unknown-linux-gnu
#   bash installer/linux.sh --no-build                       # reuse an existing release binary
#
# Needs: a Linux build host with Rust, Zig 0.15.2, and the development packages
# the wayland / xkbcommon / fontconfig link path needs:
#   sudo apt-get install libwayland-dev libxkbcommon-dev libfontconfig1-dev
#
# The binary is linked against the glibc of the machine that builds it: a
# tarball made on Ubuntu 24.04 needs glibc 2.39 or newer. Build on the oldest
# distribution you want to support.

set -euo pipefail

# --- Locations ---------------------------------------------------------------
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT"

# --- Arguments ---------------------------------------------------------------
SKIP_BUILD=0
TARGET=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-build) SKIP_BUILD=1; shift ;;
    --target)
      [[ $# -ge 2 ]] || { echo "--target needs a triple" >&2; exit 2; }
      TARGET="$2"; shift 2 ;;
    -h|--help)
      sed -n '2,24p' "$0"
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

# --- Platform guard ----------------------------------------------------------
if [[ "$(uname -s)" != "Linux" ]]; then
  echo "installer/linux.sh builds a Linux tarball and must run on Linux." >&2
  exit 1
fi

# --- Target / arch -----------------------------------------------------------
case "$(uname -m)" in
  x86_64)  HOST_TRIPLE=x86_64-unknown-linux-gnu ;;
  aarch64) HOST_TRIPLE=aarch64-unknown-linux-gnu ;;
  *)       HOST_TRIPLE="" ;;
esac
if [[ -z "$TARGET" ]]; then
  if [[ -z "$HOST_TRIPLE" ]]; then
    echo "unsupported host architecture: $(uname -m)" >&2
    exit 1
  fi
  TARGET="$HOST_TRIPLE"
fi
case "$TARGET" in
  x86_64-unknown-linux-gnu)  ARCH=x64 ;;
  aarch64-unknown-linux-gnu) ARCH=arm64 ;;
  *)
    echo "unsupported Linux target: $TARGET (expected x86_64-unknown-linux-gnu or aarch64-unknown-linux-gnu)" >&2
    exit 1
    ;;
esac
echo "building for $TARGET ($ARCH)"

# --- Version -----------------------------------------------------------------
VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
if [[ -z "$VERSION" ]]; then
  echo "could not read the version from Cargo.toml" >&2
  exit 1
fi
echo "amux version: $VERSION"

# --- Release binary ----------------------------------------------------------
# --target is always passed (even for the host) so the binary path is fixed.
if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "cargo build --release --target $TARGET …"
  cargo build --release --target "$TARGET"
fi
BIN="target/$TARGET/release/amux"
# A plain `cargo build --release` writes target/release/amux without a triple,
# which is what --no-build finds when the target is the host.
if [[ "$SKIP_BUILD" -eq 1 && "$TARGET" == "$HOST_TRIPLE" && ! -x "$BIN" && -x "target/release/amux" ]]; then
  BIN="target/release/amux"
fi
if [[ ! -x "$BIN" ]]; then
  echo "missing release binary: $BIN (run without --no-build)" >&2
  exit 1
fi

# --- Stage -------------------------------------------------------------------
ICON_PNG="assets/icon.png"
if [[ ! -f "$ICON_PNG" ]]; then
  echo "missing icon: $ICON_PNG" >&2
  exit 1
fi
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
NAME="amux-${VERSION}"
STAGE="$WORK/$NAME"
mkdir -p "$STAGE"

install -m 0755 "$BIN" "$STAGE/amux"
install -m 0644 "$ICON_PNG" "$STAGE/amux.png"

cat > "$STAGE/amux.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=amux
GenericName=Terminal Multiplexer
Comment=Terminal multiplexer built on the Ghostty engine
Exec=amux
Icon=amux
Terminal=false
Categories=System;TerminalEmulator;
Keywords=terminal;shell;tmux;multiplexer;
DESKTOP

cat > "$STAGE/install.sh" <<'INSTALL'
#!/usr/bin/env bash
# Installs amux for the current user. PREFIX defaults to ~/.local.
set -euo pipefail
PREFIX="${PREFIX:-$HOME/.local}"
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
install -Dm755 "$DIR/amux" "$PREFIX/bin/amux"
install -Dm644 "$DIR/amux.desktop" "$PREFIX/share/applications/amux.desktop"
install -Dm644 "$DIR/amux.png" "$PREFIX/share/icons/hicolor/256x256/apps/amux.png"
echo "installed $PREFIX/bin/amux"
echo "make sure $PREFIX/bin is on PATH"
INSTALL
chmod 0755 "$STAGE/install.sh"

cat > "$STAGE/README.txt" <<README
amux ${VERSION} (linux-${ARCH})

Contents:
  amux          the application (single binary: Ghostty engine, fonts and icon
                are linked in; no runtime dependencies beyond glibc/GPU drivers)
  install.sh    copies amux into ~/.local/bin with its .desktop entry and icon
  amux.desktop  desktop entry (skipped if you just run ./amux)
  amux.png      application icon

Quick start:
  ./install.sh
  amux            # then press Ctrl+B followed by ? for the shortcut help

Config lives in ~/.config/amux (see README.md for the settings window).
Built on a recent distribution: glibc must be at least as new as on the build host.
README

# --- Publish into dist/ ------------------------------------------------------
mkdir -p dist
TARBALL="dist/amux-${VERSION}-linux-${ARCH}.tar.gz"
rm -f "$TARBALL"
tar -czf "$TARBALL" -C "$WORK" "$NAME"

echo "built:"
echo "  $TARBALL ($(du -h "$TARBALL" | cut -f1 | tr -d ' '))"
