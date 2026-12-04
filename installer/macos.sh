#!/usr/bin/env bash
# Builds the macOS release artifacts:
#   dist/amux.app                       .app bundle (ad-hoc signed)
#   dist/amux-<version>-macos.dmg        drag-to-Applications disk image
#   dist/amux-<version>-macos.zip        the .app as a zip (keeps the signature)
#
# Run from the repository root (the script also works from elsewhere):
#   bash installer/macos.sh             # build + package
#   bash installer/macos.sh --no-build  # reuse target/release/amux
#
# Needs: macOS with Xcode Command Line Tools (sips / iconutil / hdiutil),
# Rust, and Zig 0.15.2 — libghostty-vt-sys compiles the Ghostty engine with it.
#
# The bundle is ad-hoc signed (`codesign -s -`) by default: enough to run it
# locally, but Gatekeeper shows the usual "unidentified developer" prompt.
# For a distributable build set CODESIGN_IDENTITY to a "Developer ID
# Application" certificate and notarize the result with `notarytool` yourself.
#
# BUNDLE_ID overrides the default `com.stxh.amux`.

set -euo pipefail

# --- Locations ---------------------------------------------------------------
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT"

# --- Arguments ---------------------------------------------------------------
SKIP_BUILD=0
for arg in "$@"; do
  case "$arg" in
    --no-build) SKIP_BUILD=1 ;;
    -h|--help)
      sed -n '2,25p' "$0"
      exit 0
      ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done

# --- Platform guard ----------------------------------------------------------
if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "installer/macos.sh builds a macOS .app/.dmg and must run on macOS." >&2
  exit 1
fi

# --- Version -----------------------------------------------------------------
VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
if [[ -z "$VERSION" ]]; then
  echo "could not read the version from Cargo.toml" >&2
  exit 1
fi
echo "amux version: $VERSION"

# --- Release binary ----------------------------------------------------------
if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "cargo build --release …"
  cargo build --release
fi
BIN="target/release/amux"
if [[ ! -x "$BIN" ]]; then
  echo "missing release binary: $BIN (run without --no-build)" >&2
  exit 1
fi

# --- App icon ----------------------------------------------------------------
# assets/icon.png is a 1024×1024 RGBA master. macOS wants an .iconset with a
# fixed set of sizes (each plus its @2x variant); iconutil folds it into .icns.
ICON_PNG="assets/icon.png"
if [[ ! -f "$ICON_PNG" ]]; then
  echo "missing icon: $ICON_PNG" >&2
  exit 1
fi
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
ICONSET="$WORK/amux.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$ICON_PNG" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) "$ICON_PNG" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$WORK/amux.icns"

# --- Bundle layout -----------------------------------------------------------
APP="$WORK/amux.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/amux"
cp "$WORK/amux.icns" "$APP/Contents/Resources/amux.icns"

# Info.plist: the minimum macOS needs to launch the bundle. amux keeps its
# config under ~/Library/Application Support (dirs crate) and has no document
# types, so nothing here references a data directory.
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>               <string>amux</string>
    <key>CFBundleDisplayName</key>        <string>amux</string>
    <key>CFBundleIdentifier</key>         <string>${BUNDLE_ID:-com.stxh.amux}</string>
    <key>CFBundleVersion</key>            <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key> <string>${VERSION}</string>
    <key>CFBundlePackageType</key>        <string>APPL</string>
    <key>CFBundleExecutable</key>         <string>amux</string>
    <key>CFBundleIconFile</key>           <string>amux.icns</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>LSMinimumSystemVersion</key>     <string>11.0</string>
    <key>LSApplicationCategoryType</key>  <string>public.app-category.developer-tools</string>
    <key>NSHighResolutionCapable</key>    <true/>
    <key>NSRequiresAquaSystemAppearance</key><false/>
</dict>
</plist>
PLIST

# --- Code signing ------------------------------------------------------------
ADHOC_IDENTITY="-"
CODESIGN_IDENTITY="${CODESIGN_IDENTITY:-$ADHOC_IDENTITY}"
echo "codesign (identity: $CODESIGN_IDENTITY) …"
if [[ "$CODESIGN_IDENTITY" == "$ADHOC_IDENTITY" ]]; then
  codesign --force --deep -s - "$APP"
else
  codesign --force --deep --options runtime --timestamp -s "$CODESIGN_IDENTITY" "$APP"
fi

# --- Publish into dist/ ------------------------------------------------------
mkdir -p dist
rm -rf dist/amux.app
cp -R "$APP" "dist/amux.app"
# ditto (not zip) keeps the code signature and resource forks intact.
ditto -c -k --sequesterRsrc --keepParent "dist/amux.app" "dist/amux-${VERSION}-macos.zip"

# --- Disk image --------------------------------------------------------------
STAGE="$WORK/dmg"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
# Symlink so the mounted image offers a drag-and-drop install into /Applications.
ln -s /Applications "$STAGE/Applications"
DMG="dist/amux-${VERSION}-macos.dmg"
rm -f "$DMG"
hdiutil create -volname amux -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null

echo "built:"
ls -1 dist/amux.app >/dev/null && echo "  dist/amux.app"
echo "  $DMG ($(du -h "$DMG" | cut -f1 | tr -d ' '))"
echo "  dist/amux-${VERSION}-macos.zip"
