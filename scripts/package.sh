#!/bin/bash
# Build fan.app, the CLI binary, and the distributable ARM64 archive.
set -euo pipefail
export COPYFILE_DISABLE=1
export MACOSX_DEPLOYMENT_TARGET=13.0
if [[ "$(id -u)" == 0 || "$(uname -sm)" != "Darwin arm64" ]]; then
  echo "Build as an unprivileged user in a native Apple silicon macOS terminal." >&2
  exit 1
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

cargo test --locked
./scripts/check-panel.sh
cargo build --release --locked

DIST="$ROOT/dist"
APP="$DIST/fan.app"
rm -rf "$DIST"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp -R "$ROOT/packaging/fonts" "$APP/Contents/Resources/Fonts"
cp "$ROOT/packaging/fan.icns" "$APP/Contents/Resources/"
cp "$ROOT/LICENSE" "$ROOT/THIRD-PARTY-NOTICES.txt" "$APP/Contents/Resources/"
cp "$ROOT/packaging/Info.plist" "$APP/Contents/Info.plist"
cp "$ROOT/target/release/fanbar" "$APP/Contents/MacOS/fan"
chmod 0755 "$APP/Contents/MacOS/fan"

# Ad-hoc signing is for local builds. It does not provide notarization.
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"

STAGE="$(mktemp -d /tmp/fanbar-dist.XXXXXX)"
mkdir -p "$STAGE/fan-macos-arm64/scripts"
cp -R "$APP" "$STAGE/fan-macos-arm64/fan.app"
cp "$ROOT/target/release/fanbar" "$STAGE/fan-macos-arm64/fanbar"
cp "$ROOT/scripts/install-helper.sh" "$STAGE/fan-macos-arm64/scripts/install-helper.sh"
cp "$ROOT/scripts/uninstall-helper.sh" "$STAGE/fan-macos-arm64/scripts/uninstall-helper.sh"
cp "$ROOT/packaging/com.cola.fanbar.plist" "$STAGE/fan-macos-arm64/com.cola.fanbar.plist"
cp "$ROOT/README.md" "$ROOT/README.zh-CN.md" "$ROOT/LICENSE" "$ROOT/THIRD-PARTY-NOTICES.txt" "$STAGE/fan-macos-arm64/"
mkdir -p "$STAGE/fan-macos-arm64/docs"
cp "$ROOT/docs/"*.md "$STAGE/fan-macos-arm64/docs/"
cp -R "$ROOT/docs/brand" "$STAGE/fan-macos-arm64/docs/"
mkdir -p "$STAGE/fan-macos-arm64/docs/media"
cp "$ROOT/docs/media/"poster-*.png "$STAGE/fan-macos-arm64/docs/media/"
chmod 0755 "$STAGE/fan-macos-arm64/fanbar" \
  "$STAGE/fan-macos-arm64/scripts/install-helper.sh" \
  "$STAGE/fan-macos-arm64/scripts/uninstall-helper.sh"

ARCHIVE="${FANBAR_ARCHIVE_OUT:-$DIST/fan-macos-arm64.tar.gz}"
mkdir -p "$(dirname "$ARCHIVE")"
tar -C "$STAGE" -czf "$ARCHIVE" fan-macos-arm64
rm -rf "$STAGE"

echo "App bundle: $APP"
echo "Archive:    $ARCHIVE"
tar -tzf "$ARCHIVE"
