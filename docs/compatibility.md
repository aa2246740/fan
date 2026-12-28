# Tested Macs · 实测机型

**fan 0.6.0** · [English](../README.md) · [中文](../README.zh-CN.md) · [Tested source · 受测源码](https://github.com/aa2246740/fan/commit/7075c8644b0ac9c8e356eed1e560f16424587389)

The arm64 binary targets macOS 13.0. Actual coverage is below.

| Machine | macOS | Read-only hardware check |
| --- | --- | --- |
| MacBook Pro (MacBookPro18,1), Apple M1 Pro, two fans | 27.3.1 (26C91), arm64 | Read both fans, vent, CPU and palm rest without a helper connection. Also read the mode from the existing helper. |
| Cursor Cloud, VirtualMac2,1, Apple M5 Pro (Virtual) | 26.6.2 (25G83), arm64 | No exposed sensors or fans. The CLI reported `Monitor Only` with the hardware-unavailable message and exited successfully. |

## Verification

Both builds ran `./scripts/package.sh` as a regular user. Each passed 98 unit tests and 5 integration tests (zero failures or ignored tests), English and Chinese AppKit checks (31 rendered states per language with simulated readings), an arm64 release build and strict ad hoc signature verification. Formatting and Clippy with warnings treated as errors also passed.

- **Physical Mac** — Xcode 27.1 (27A9275), macOS SDK 27.0, Rust 1.93.1. A clean build from a Git archive reproduced the result. With the existing helper the 0.6.0 client reported `Active (Helper)` and `Screen Guard (Exhaust)`. A second run pointed at a nonexistent socket confirmed direct sensor reads.
- **Cursor Cloud** — Xcode 27.2 (27B52), macOS SDK 27.2, Rust 1.101.0. The VM checked out `7075c8644b0ac9c8e356eed1e560f16424587389` and ended at the same revision with a clean working tree. This checks the software path when hardware is absent.

To reproduce the read-only probe after building, use `dist/fan.app/Contents/MacOS/fan status`. To exercise the fallback, set `FANBAR_SOCKET` to an unused short path before the command. Neither probe requires installation.

**Limits** — No live test of the 0.6.0 privileged helper, writes to fan hardware, account switching, reboot or overnight wake. No measured temperature reduction or display protection claim. Physical M5 Pro, other physical chips, Intel and older macOS versions remain unverified. Sensor keys and fan control vary by model and firmware.

## 中文记录

两边都用同一份源码，以普通账户完成打包。每边通过 98 个单元测试、5 个集成测试、中英文各 31 个模拟界面状态检查、arm64 发布构建、临时签名校验、格式检查和 Clippy。没有失败或忽略的 Rust 测试。

- **M1 Pro 实机**运行 macOS 27.3.1（26C91）。0.6.0 客户端能读取旧 Helper 的工作模式。指定不可用的套接字后，仍可直接读取双风扇、出风口、掌托和 CPU 温度。
- **Cursor 云端**运行 macOS 26.6.2（25G83），系统报告 Apple M5 Pro (Virtual)。虚拟机没有暴露温度探头和风扇。程序正确提示硬件不可用并回到只读状态，退出码为 0。云端开始和结束时提交号一致，工作区干净。

macOS 13 是最低构建目标。本轮未在实体 M5 Pro、其他实体芯片、Intel 或更早系统上实测。未安装新版特权服务，也未实测写转速、多账户切换、重启、过夜唤醒或实际降温幅度。机型和固件会影响传感器及调速能力。无风扇机型无法调速。
