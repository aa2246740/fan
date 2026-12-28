#!/bin/bash
# Optional. Rebuild the checked-in macOS icon with librsvg and iconutil.
set -euo pipefail
cd "$(dirname "$0")/.."
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/fan.iconset"
sed -e 's/viewBox="0 0 1000 1000"/viewBox="-100 -100 1200 1200"/' \
    -e 's|<path fill="#111111"|<rect x="90" y="90" width="820" height="820" rx="110" fill="#f8f5ef"/><path fill="#191a1d"|' \
    docs/brand/fan-icon.svg > "$work/mask.svg"
for n in 16 32 128 256 512; do
  for scale in 1 2; do
    suffix=""
    if [[ "$scale" == 2 ]]; then suffix="@2x"; fi
    rsvg-convert -w "$((n*scale))" -h "$((n*scale))" \
      -o "$work/fan.iconset/icon_${n}x${n}$suffix.png" "$work/mask.svg"
  done
done
iconutil -c icns "$work/fan.iconset" -o packaging/fan.icns
