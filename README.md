<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/fan-dark.svg">
  <img src="docs/brand/fan.svg" alt="fan" width="134">
</picture>

[简体中文](README.zh-CN.md) · [How it works](docs/technical.en.md) · [Tested Macs](docs/compatibility.md)

**Your agent writes the code. Why should you feel the heat?**

[![Run your agents. We’ll take the heat. Watch the one-minute film about fan for Mac.](docs/media/poster-en.png)](https://aa2246740.github.io/fan/)

[Watch in English](https://aa2246740.github.io/fan/) · [观看中文版](https://aa2246740.github.io/fan/?lang=zh) · [Download MP4](https://github.com/aa2246740/fan/raw/refs/heads/main/docs/media/fan-en.mp4)

## Why I built it

I left a coding agent running builds and tests all afternoon. The first thing I noticed was the heat under my hands. Once, with macOS controlling the fans, the vent sensor near the hinge on my MacBook Pro read **50°C**. I wondered how much heat was reaching the bottom of the screen.

I’d trade a little more fan noise for a cooler place to rest my hands. With **fan** in the Mac menu bar, I can check the vent temperature and set the fans to spin up sooner. The sensor measures heat near the vent. It can't tell us the temperature of the display glass or predict damage.

## Pick a curve

Click the fan in the menu bar. The large number is the hottest available vent reading. The RPM is the faster fan on a dual-fan Mac. The air turns warmer in color as the vent heats up. Right-click for palm rest, CPU and heatsink readings.

| Control | What it does |
| --- | --- |
| **Auto** | Follows fan's baseline curve. There's no single trigger temperature, so there's no slider. |
| **Cool 42°** | Moves the curve earlier. If the vent is already above 42°C, fan also tries a brief boost. |
| **Custom** | Drag left for earlier cooling or right for less noise. Release to save a setting from 42 to 50°C in half-degree steps. |
| **Return control to macOS** | Right-click and choose this to restore Apple's fan policy while keeping the readings. |

Why can the fans speed up below 42°C? On the default exhaust curve, Auto requests 2,200 RPM at 42°C. Cool requests it at 36.5°C. **5.5°C earlier** describes the request. The actual temperature depends on your workload, room and hardware. fan takes the highest target from the CPU, heatsink and exhaust curves, then applies hysteresis and each fan's limits.

## Build and read sensors

For Apple silicon Macs with fans. Developed on an **M1 Pro MacBook Pro running macOS 27.3.1 (26C91)**. The build targets macOS 13 and later. Check the [test results and limits](docs/compatibility.md) for actual coverage. Fanless Macs have no fans to control.

Use a native arm64 terminal, Xcode Command Line Tools and current stable Rust (1.85+). Run as a regular user. The first build downloads dependencies and replaces the project's `dist/` directory.

```sh
git clone https://github.com/aa2246740/fan.git
cd fan
./scripts/package.sh
./target/release/fanbar status
open dist/fan.app
```

The local build is ad hoc signed and unnotarized. Check that the sensor and RPM readings make sense before enabling control. The panel follows your preferred language (Chinese or English). The CLI, service identifier and configuration paths keep the original `fanbar` name for upgrades.

## Optional fan control

Control requires a privileged helper. Stop other fan controllers and review the [installer](scripts/install-helper.sh) and [access rules](docs/technical.en.md#local-access) first. The installer replaces any previous helper and `/usr/local/bin/fanbar`. Reinstall the helper to apply the 0.6.0 restriction to the installing account and root. Other processes running as that account can send commands.

From the project root after building, run the installer as an administrator. Keep the app unprivileged.

```sh
sudo ./scripts/install-helper.sh
/usr/local/bin/fanbar status
```

Look for `Active (Helper)`. You may initially see `Auto (System)`. Pick a panel preset and check for `Screen Guard (Exhaust)`. The helper persists the curve and mode. The app retries after disconnections and wake.

**Quitting the app leaves the helper running.** To stop active control, return control to macOS and verify `Auto (System)`. To remove the helper, then quit the app and run `sudo ./scripts/uninstall-helper.sh`. Settings and logs remain. If temperatures or RPM look wrong, stop heavy workloads and return control to macOS. Software safeguards cannot cover every hardware failure.

## Source and credits

[Technical guide](docs/technical.en.md) · [Control loop](src/engine.rs) · [Presets](src/panel.rs) · [Native panel](native/FBPanel.m) · [Airflow](native/FBStage.m)

The source code is [MIT licensed](LICENSE). See [third-party notices](THIRD-PARTY-NOTICES.txt), [font licenses](packaging/fonts/README.md) and [wordmark credits](docs/brand/NOTICE.txt). The MIT grant covers the software. The launch films, audio, posters and branding are separate creative assets.
