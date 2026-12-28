# Tested Macs · 实测机型

**fan 0.6.0** · [English](../README.md) · [中文](../README.zh-CN.md)

The arm64 binary targets macOS 13.0. That is a deployment setting. The following results apply only to the environments tested.

| Mac | System | What passed |
| --- | --- | --- |
| MacBook Pro (MacBookPro18,1), Apple M1 Pro, two fans | macOS 27.3.1 (26C91), arm64 | Local build, tests, read-only sensor access, communication with an existing helper |

Local tools were Xcode 27.1 (27A9275), macOS SDK 27.0 and Rust 1.93.1. The release build passed strict ad hoc signature verification. The test suite passed 98 unit tests, 5 integration tests using isolated sockets and both languages of the native AppKit harness (31 rendered states per language with simulated readings).

The new client read both fans, the exhaust, palm rest and CPU sensors with an unreachable socket. With the existing helper connected it reported `Active (Helper)` and `Screen Guard (Exhaust)`. This test did not install a new daemon, change fan speeds or verify temperature reduction.

## Limits · 范围

No live test of the 0.6.0 privileged helper, account switching, reboot or overnight wake. Intel, older macOS releases and other physical chip families are unverified. Sensor keys and fan control vary by model and firmware. A fanless Mac has no fans to control.

本机是双风扇 M1 Pro MacBook Pro，macOS 27.3.1（26C91）。0.6.0 通过构建、签名校验、98 个单元测试、5 个集成测试和中英文各 31 个模拟面板状态检查。指定不可用的套接字时，新客户端仍能独立读取双风扇和温度。连接原有 Helper 也能读取当前模式。

macOS 13 是最低构建目标。新版特权服务安装、实际写转速、多账户切换、重启和过夜唤醒都未在本轮实机验证。未测其他实体芯片、Intel 或旧版 macOS。不同机型和固件能提供的传感器与控制能力各不相同。无风扇机型无法调速。
