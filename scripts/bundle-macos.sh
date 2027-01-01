#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="TermEmu"
BIN_NAME="term-emu"
DIST_DIR="$ROOT_DIR/dist"
APP_BUNDLE="$DIST_DIR/$APP_NAME.app"
ICON_PNG="$ROOT_DIR/assets/icons/AppIcon-1024.png"
ICON_ICNS="$ROOT_DIR/assets/icons/AppIcon.icns"
INFO_PLIST="$ROOT_DIR/macos/Info.plist"
VERSION_FILE="$ROOT_DIR/VERSION"

SKIP_BUILD=0
INSTALL_APP=0
OPEN_APP=0
BUILD_DMG=0

for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --install) INSTALL_APP=1 ;;
    --open) OPEN_APP=1 ;;
    --dmg) BUILD_DMG=1 ;;
    -h|--help)
      cat <<EOF
Usage: $(basename "$0") [--skip-build] [--install] [--dmg] [--open]

  --skip-build  Reuse existing target/release/$BIN_NAME instead of rebuilding
  --install     Copy the bundled $APP_NAME.app into /Applications/$APP_NAME.app
  --dmg         Build a compressed drag-to-Applications DMG in dist/
  --open        Launch the bundled app after packaging
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  echo "Building release binary ($BIN_NAME)..."
  cargo build --manifest-path "$ROOT_DIR/Cargo.toml" --release --workspace --offline
fi

BIN_PATH="$ROOT_DIR/target/release/$BIN_NAME"
if [[ ! -x "$BIN_PATH" ]]; then
  echo "Release binary not found at $BIN_PATH" >&2
  exit 1
fi

EMU_BIN_PATH="$ROOT_DIR/target/release/emu"
if [[ ! -x "$EMU_BIN_PATH" ]]; then
  echo "Release emu binary not found at $EMU_BIN_PATH" >&2
  exit 1
fi

if [[ ! -f "$ICON_ICNS" || ( -f "$ICON_PNG" && "$ICON_PNG" -nt "$ICON_ICNS" ) ]]; then
  echo "Generating $ICON_ICNS from $ICON_PNG..."
  ICONSET_DIR="$(mktemp -d /tmp/TermEmu.XXXXXX.iconset)"
  trap 'rm -rf "$ICONSET_DIR"' EXIT
  sips -z 16 16     "$ICON_PNG" --out "$ICONSET_DIR/icon_16x16.png" >/dev/null
  sips -z 32 32     "$ICON_PNG" --out "$ICONSET_DIR/icon_16x16@2x.png" >/dev/null
  sips -z 32 32     "$ICON_PNG" --out "$ICONSET_DIR/icon_32x32.png" >/dev/null
  sips -z 64 64     "$ICON_PNG" --out "$ICONSET_DIR/icon_32x32@2x.png" >/dev/null
  sips -z 128 128   "$ICON_PNG" --out "$ICONSET_DIR/icon_128x128.png" >/dev/null
  sips -z 256 256   "$ICON_PNG" --out "$ICONSET_DIR/icon_128x128@2x.png" >/dev/null
  sips -z 256 256   "$ICON_PNG" --out "$ICONSET_DIR/icon_256x256.png" >/dev/null
  sips -z 512 512   "$ICON_PNG" --out "$ICONSET_DIR/icon_256x256@2x.png" >/dev/null
  sips -z 512 512   "$ICON_PNG" --out "$ICONSET_DIR/icon_512x512.png" >/dev/null
  cp "$ICON_PNG" "$ICONSET_DIR/icon_512x512@2x.png"
  iconutil -c icns "$ICONSET_DIR" -o "$ICON_ICNS"
fi

echo "Packaging $APP_BUNDLE..."
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"
cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/$BIN_NAME"
chmod +x "$APP_BUNDLE/Contents/MacOS/$BIN_NAME"
cp "$EMU_BIN_PATH" "$APP_BUNDLE/Contents/MacOS/emu"
chmod +x "$APP_BUNDLE/Contents/MacOS/emu"
cp "$INFO_PLIST" "$APP_BUNDLE/Contents/Info.plist"
printf 'APPL????' > "$APP_BUNDLE/Contents/PkgInfo"
cp "$ICON_ICNS" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"

echo "Ad-hoc signing $APP_BUNDLE..."
codesign --force --deep --sign - "$APP_BUNDLE"
touch "$APP_BUNDLE"

echo "Bundled: $APP_BUNDLE"

PLIST_VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$INFO_PLIST" 2>/dev/null || echo "")"
if [[ -f "$VERSION_FILE" ]]; then
  FILE_VERSION="$(tr -d '[:space:]' < "$VERSION_FILE")"
  if [[ -n "$PLIST_VERSION" && "$FILE_VERSION" != "$PLIST_VERSION" ]]; then
    echo "Version mismatch: VERSION ($FILE_VERSION) != macos/Info.plist ($PLIST_VERSION). Run scripts/bump-version.sh." >&2
    exit 1
  fi
fi

if [[ "$BUILD_DMG" -eq 1 ]]; then
  VERSION="${PLIST_VERSION:-0.1.0}"
  ARCH="$(uname -m)"
  DMG_PATH="$DIST_DIR/$APP_NAME-$VERSION-$ARCH.dmg"
  DMG_STAGE="$(mktemp -d /tmp/TermEmu-dmg.XXXXXX)"
  trap 'rm -rf "$DMG_STAGE"' EXIT
  echo "Staging DMG contents..."
  ditto "$APP_BUNDLE" "$DMG_STAGE/$APP_NAME.app"
  ln -s /Applications "$DMG_STAGE/Applications"
  if [[ -f "$ICON_ICNS" ]]; then
    cp "$ICON_ICNS" "$DMG_STAGE/.VolumeIcon.icns"
  fi
  STAGE_MB="$(du -sm "$DMG_STAGE" | awk '{print $1 + 64}')"
  echo "Creating compressed DMG at $DMG_PATH (${STAGE_MB}m headroom)..."
  rm -f "$DMG_PATH"
  if ! hdiutil create \
    -volname "$APP_NAME" \
    -srcfolder "$DMG_STAGE" \
    -fs HFS+ \
    -size "${STAGE_MB}m" \
    -ov \
    -format UDZO \
    -imagekey zlib-level=9 \
    "$DMG_PATH" >/dev/null 2>&1; then
    echo "hdiutil create unavailable in this environment; using userspace makehybrid + UDZO convert..."
    RAW_HYBRID="$DIST_DIR/.${APP_NAME}-${VERSION}-${ARCH}.hybrid"
    rm -f "$RAW_HYBRID" "${RAW_HYBRID}.dmg"
    hdiutil makehybrid \
      -hfs \
      -hfs-volume-name "$APP_NAME" \
      -o "$RAW_HYBRID" \
      "$DMG_STAGE" >/dev/null
    hdiutil convert \
      "${RAW_HYBRID}.dmg" \
      -format UDZO \
      -imagekey zlib-level=9 \
      -o "$DMG_PATH" >/dev/null
    rm -f "$RAW_HYBRID" "${RAW_HYBRID}.dmg"
  fi
  rm -rf "$DMG_STAGE"
  echo "Created DMG: $DMG_PATH"
fi

LAUNCH_TARGET="$APP_BUNDLE"
if [[ "$INSTALL_APP" -eq 1 ]]; then
  echo "Installing to /Applications/$APP_NAME.app..."
  rm -rf "/Applications/$APP_NAME.app"
  ditto "$APP_BUNDLE" "/Applications/$APP_NAME.app"
  touch "/Applications/$APP_NAME.app"
  LAUNCH_TARGET="/Applications/$APP_NAME.app"
  echo "Installed: /Applications/$APP_NAME.app"
fi

if [[ "$OPEN_APP" -eq 1 ]]; then
  echo "Launching $LAUNCH_TARGET..."
  open -a "$LAUNCH_TARGET"
fi
