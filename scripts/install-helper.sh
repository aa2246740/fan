#!/bin/bash
# Install the privileged fanbar LaunchDaemon so the desktop user can control fans
# without running the menu-bar app as root.
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin

if [[ "$(id -u)" -ne 0 ]]; then
  echo "install-helper.sh must be run as root: sudo $0" >&2
  exit 1
fi

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN_SRC=""
for candidate in \
  "$ROOT/fanbar" \
  "$ROOT/dist/fan.app/Contents/MacOS/fan" \
  "$ROOT/target/release/fanbar"; do
  if [[ -n "$candidate" && -x "$candidate" ]]; then
    BIN_SRC="$candidate"
    break
  fi
done

if [[ -z "$BIN_SRC" ]]; then
  echo "could not find a fanbar binary. Build with: cargo build --release" >&2
  exit 1
fi

CONSOLE_USER="${SUDO_USER:-}"
if [[ -z "$CONSOLE_USER" || "$CONSOLE_USER" == "root" ]]; then
  CONSOLE_USER="$(stat -f%Su /dev/console)"
fi
CONSOLE_UID="$(id -u "$CONSOLE_USER")"
if [[ "$CONSOLE_UID" == 0 ]]; then
  echo "Run the installer from the macOS account that will control the fans." >&2
  exit 1
fi

install -d -m 0755 /usr/local/bin
install -o root -g wheel -m 0755 "$BIN_SRC" /usr/local/bin/fanbar

PLIST_SRC="$ROOT/packaging/com.cola.fanbar.plist"
if [[ ! -f "$PLIST_SRC" ]]; then
  PLIST_SRC="$ROOT/com.cola.fanbar.plist"
fi
if [[ ! -f "$PLIST_SRC" ]]; then
  echo "missing LaunchDaemon plist" >&2
  exit 1
fi

install -d -m 0755 /Library/LaunchDaemons
install -m 0644 "$PLIST_SRC" /Library/LaunchDaemons/com.cola.fanbar.plist
chown root:wheel /Library/LaunchDaemons/com.cola.fanbar.plist
plutil -replace EnvironmentVariables.FANBAR_CONTROL_UID -string "$CONSOLE_UID" /Library/LaunchDaemons/com.cola.fanbar.plist
plutil -lint /Library/LaunchDaemons/com.cola.fanbar.plist

# Stop a previous instance if present, then bootstrap the system daemon.
# launchd unloads asynchronously; wait until the old job is gone so bootstrap
# does not race with a still-running previous instance.
launchctl bootout system/com.cola.fanbar >/dev/null 2>&1 || true
for _ in $(seq 1 30); do
  if ! launchctl print system/com.cola.fanbar >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done
rm -f /var/run/fanbar.sock
launchctl bootstrap system /Library/LaunchDaemons/com.cola.fanbar.plist
launchctl enable system/com.cola.fanbar >/dev/null 2>&1 || true
launchctl kickstart system/com.cola.fanbar >/dev/null 2>&1 || true

for _ in $(seq 1 50); do
  if [[ -S /var/run/fanbar.sock && "$(stat -f '%u:%Lp' /var/run/fanbar.sock)" == "$CONSOLE_UID:600" ]]; then
    echo "fan helper installed for $CONSOLE_USER. Socket: /var/run/fanbar.sock"
    exit 0
  fi
  sleep 0.1
done

echo "Private control socket not ready. Check /var/log/fanbar.log" >&2
exit 1
