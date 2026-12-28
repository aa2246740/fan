# How fan works

[简体中文](technical.md) · [Back to the README](../README.md)

## Who controls the fans?

All three panel presets use fan’s Screen Guard mode (`screen`). Each changes only the exhaust curve. **To give control back to macOS, right-click the menu bar icon and choose “Return control to macOS”** or run `fanbar mode auto`. Quitting the app leaves the separate helper running. When macOS or another CLI mode controls the fans, none of the three presets is selected.

| Preset | Exhaust curve |
| --- | --- |
| Auto | Uses the baseline curve. There is no single trigger temperature, so the slider is hidden. |
| Cool | Shows 42° and shifts the whole curve 5.5°C earlier. Drag to another value and release to switch to Custom. |
| Custom | Recalls your last setting from 42 to 50°C in 0.5°C steps. Drag to preview, release to save, or press Escape to cancel. Move left for earlier cooling or right for quieter operation. |

New profiles shift the curve by the selected value minus 47.5°C. Some older profiles retain a 46°C reference. On the default exhaust curve, Auto requests 2,200 RPM at 42°C and Cool requests it at 36.5°C. The 5.5°C difference describes when the request happens. Actual cooling depends on workload, room temperature and hardware. Running the fans earlier can increase noise.

If the exhaust is above 42°C when you enter Cool, the app temporarily adds a high-speed point at 42.1°C. It removes the boost on the first refresh after the reading falls to 42°C or 30 seconds have elapsed. A forced quit or lost connection can leave the temporary curve in place until the app reopens or reconnects.

## Readings and control

The large number is the highest available exhaust sensor reading near the hinge. It cannot measure the display glass or establish a risk of screen damage or a change in display lifespan. The upper right shows the highest measured fan speed. Right-click for palm rest and hardware readings. The airflow color shifts from blue-gray at 35°C to red at 50°C. The AppKit panel respects Reduce Motion and stops its Core Animation effects when closed.

Screen Guard takes the highest RPM request from the available inputs on each control cycle. The defaults below use `degrees Celsius:RPM`.

| Input | Curve |
| --- | --- |
| Exhaust (`TaLP`, `TaRF`, `TaTP`) | `38:1600,42:2200,46:3000,50:4000` |
| Fin stack (`Th01`, `Th02`) | `48:1600,55:2400,62:3400,70:4400` |
| Hottest CPU reading | `55:1800,65:2600,75:3800,85:4500` |

Use at least two finite points with strictly increasing temperatures and nondecreasing RPM. The controller interpolates linearly between points and holds the nearest endpoint outside the range. Downward hysteresis defaults to 3°C. Each fan has its own hardware limits. A reported minimum of zero gets a 1,200 RPM floor.

During active control, fan tries to request maximum speed if the control or CPU temperature reaches 92°C, the exhaust reaches 60°C, or the active curve loses all usable inputs. If the SMC is unwritable, it attempts to return control to macOS. These are software safeguards. Failed writes, power loss or forced termination can prevent protection or recovery.

<a id="local-access"></a>
## Helper and access

Reading sensors requires no administrative privileges. To enable control, review `scripts/install-helper.sh` and run it with administrator privileges from the account that will control the fans. Use the project root or the unpacked `fan-macos-arm64` directory. Keep the app unprivileged. Before uninstalling, return control to macOS and check the status. The administrative script `scripts/uninstall-helper.sh` attempts to restore system control, removes the service and CLI, and leaves configuration files in place.

**Upgrading to 0.6.0 requires reinstalling the helper to apply the new access restrictions.** The installer records the authorized account’s UID in the root-owned `/Library/LaunchDaemons/com.cola.fanbar.plist`. At boot and after service exits, launchd runs `/usr/local/bin/fanbar daemon --socket /var/run/fanbar.sock`. Each new socket has mode `0600`. The service uses `getpeereid` on each connection and accepts only that account or root. Other processes under the same account can send control commands. Keep this interface local.

The Rust service runs roughly every two seconds during active control. The app checks connectivity on refresh and can fall back to read-only monitoring. The helper reloads saved settings after a restart. Missing or unreadable configuration may result in defaults. These paths remain compatible with earlier installations.

| Path | Contents |
| --- | --- |
| `/Library/Application Support/fanbar/config.json` | Helper mode, curves, manual speed and hysteresis |
| `~/Library/Application Support/fanbar/config.json` | Unprivileged user configuration |
| `~/Library/Application Support/fanbar/panel-v5.json` | Baseline curve, panel preset and remembered Custom value |
| `/var/log/fanbar.log` | System service log |

## CLI and local protocol

The CLI keeps its original name, `fanbar`. Before installation, use `./target/release/fanbar`. Both commands below are read-only. The text version asks for a summary. JSON requests a full temperature scan, though some fan data may be cached. Both can fall back to local readings when the service is unavailable.

```sh
fanbar status
fanbar status --json
```

These are **independent examples that change settings**. Check the status afterward. Even a fixed RPM setting can persist across restarts.

| Command | Action |
| --- | --- |
| `fanbar mode auto` | Return control to macOS |
| `fanbar mode screen` | Use Screen Guard with the current exhaust curve |
| `fanbar mode cool` | Use a separate early cooling curve, distinct from the panel’s Cool preset |
| `fanbar mode quiet` or `fanbar mode max` | Prefer quiet operation or request maximum speed |
| `fanbar rpm 3200` | Request a fixed speed |
| `fanbar exhaust-curve "35:1800,38:2600,42:3600,46:4300"` | Replace the Screen Guard exhaust curve without changing modes |
| `fanbar curve "55:2200,65:3000,75:4200,85:5800"` | Save a general curve and activate it if the current mode is auto, cool or curve |

A disconnected curve command may only save the user configuration. Check the helper’s active curve with `status --json`. The panel treats a new external exhaust curve as its baseline.

`--socket` overrides `FANBAR_SOCKET`. Without either, clients try the system socket and then `/tmp/fanbar.sock`. Each connection carries one JSON request line and one response line, with a 512 KiB limit per line. Read-only examples include `{"op":"status","detail":"summary"}` and `{"op":"status","detail":"full"}`.

## Build and verify

Use a regular account on an Apple silicon Mac with Xcode Command Line Tools and Rust 1.85 or later. The deployment target is macOS 13. Unset custom `CARGO_TARGET_DIR` values and save anything you need from `dist/` before packaging.

```sh
cargo fetch --locked
CARGO_NET_OFFLINE=true ./scripts/package.sh
open dist/fan.app
```

The script runs `cargo test --locked` and `./scripts/check-panel.sh`, then builds `target/release/fanbar`, the ad hoc signed `dist/fan.app` and `dist/fan-macos-arm64.tar.gz`. The app is unnotarized. To choose a language explicitly, launch with `FAN_LANGUAGE=en ./target/release/fanbar ui` or `FAN_LANGUAGE=zh ./target/release/fanbar ui`.

Restart and reconnect tests use isolated sockets and temporary configuration. Native panel tests use simulated readings to generate English and Chinese screenshots under `target/v5/`. These tests cannot confirm fan control support for a particular Mac.
