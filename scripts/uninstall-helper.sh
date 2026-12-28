#!/bin/bash
# Restore Apple automatic fan control, then remove the privileged helper.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin

if [[ "$(id -u)" -ne 0 ]]; then
  echo "uninstall-helper.sh must be run as root: sudo $0" >&2
  exit 1
fi

if [[ -S /var/run/fanbar.sock && -x /usr/local/bin/fanbar ]]; then
  /usr/local/bin/fanbar --socket /var/run/fanbar.sock mode auto >/dev/null 2>&1 || true
fi

launchctl bootout system/com.cola.fanbar >/dev/null 2>&1 || true
launchctl unload /Library/LaunchDaemons/com.cola.fanbar.plist >/dev/null 2>&1 || true

rm -f /Library/LaunchDaemons/com.cola.fanbar.plist
rm -f /var/run/fanbar.sock
rm -f /usr/local/bin/fanbar

echo "Helper removed. Verify fan control in macOS."
