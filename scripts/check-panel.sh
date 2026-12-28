#!/bin/bash
# Render and exercise the same AppKit views as the app, without a helper or SMC.
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:-target/v5}"
mkdir -p "$out"
work="$(mktemp -d "${TMPDIR:-/tmp}/fanbar-views.XXXXXX")"
trap 'rm -rf "$work"' EXIT
bundle="$work/Views.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
cp -R packaging/fonts "$bundle/Contents/Resources/Fonts"
xcrun --sdk macosx clang -fobjc-arc -fblocks -mmacosx-version-min=13.0 \
    -Wall -Wextra -Werror -Inative -framework Cocoa -framework QuartzCore -framework CoreText \
    -framework CoreGraphics native/FBPanel.m native/FBStage.m tests/panel_views.m -o "$bundle/Contents/MacOS/Views"
FAN_LANGUAGE=zh "$bundle/Contents/MacOS/Views" "$out"
mkdir -p "$out/en"
FAN_LANGUAGE=en "$bundle/Contents/MacOS/Views" "$out/en"
