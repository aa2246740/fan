# fan 技术说明

[English](technical.en.md) · [返回使用说明](../README.zh-CN.md)

## 先看谁在调速

菜单栏面板的三个按钮都使用 fan 的护屏模式（`screen`）。它们只调整出风口曲线。**要让 macOS 接管，请右键选「交还 macOS 调速」**，或运行 `fanbar mode auto`。仅退出 App 时，独立运行的 Helper 仍会执行当前策略。macOS 或其他命令行模式接管时，面板三档都不选中。

| 面板 | 出风口曲线 |
| --- | --- |
| 自动 | 使用基准曲线。没有单一启动温度，隐藏滑杆。 |
| 酷冷 | 显示 42°。整条曲线提前 5.5°C。拖到其他刻度松手后切换为自定。 |
| 自定 | 记住上次的温标。范围 42–50°C，步长 0.5°C。拖动预览，松手保存，Esc 取消。向左更早提速，向右更晚提速。 |

新配置的自定偏移量为「温标 − 47.5°C」。旧版部分配置保留「温标 − 46°C」的校准。以默认曲线为例，自动在 42°C 请求 2,200 RPM，酷冷在 36.5°C 就请求这一转速。5.5°C 表示提速时机提前了多少。机器实际能降几度取决于负载、室温和硬件，提前提速也会增加噪声。

切入酷冷时，如果出风口已经高于 42°C，App 会在 42.1°C 加入临时高速点。降至 42°C 或经过 30 秒后，App 会在下一次刷新撤销快降。强制退出或断线可能让临时曲线保留至下次启动或重连。

## 读数与控制

大数字是转轴附近可用出风口传感器的最高读数。它无法测量屏幕玻璃表面温度，也不能据此推断屏幕损伤或寿命。右上角显示风扇实测转速的最大值。右键可查看掌托和硬件详情。气流颜色随出风口读数从 35°C 的蓝灰过渡到 50°C 的红色。AppKit 面板收起后停止 Core Animation 动画，支持「减弱动态效果」。

护屏模式在每轮调速时取可用曲线中最高的转速请求。以下是出厂默认值，格式为 `温度°C:转速RPM`。

| 输入 | 曲线 |
| --- | --- |
| 出风口 `TaLP`、`TaRF`、`TaTP` | `38:1600,42:2200,46:3000,50:4000` |
| 散热片 `Th01`、`Th02` | `48:1600,55:2400,62:3400,70:4400` |
| CPU 最高温度 | `55:1800,65:2600,75:3800,85:4500` |

每条曲线至少两点，使用有限数值，温度严格递增，转速不得递减。点间线性插值，区间外取对应端点的转速。降速默认有 3°C 滞回。各风扇按自己的硬件范围限幅，最低转速报告为零时采用 1,200 RPM 下限。

fan 主动调速时，控制温度或 CPU 达到 92°C、出风口达到 60°C，或当前曲线失去所有可用输入，控制器会尝试请求最高转速。SMC 不可写时会尝试交还系统。这些是软件策略。写入失败、断电或强制终止都可能阻止保护或恢复操作。

<a id="local-access"></a>
## Helper 与权限

读取传感器不需要管理员权限。需要调速时，在将要使用 fan 的账户下审阅安装脚本，再从项目根目录或解压后的 `fan-macos-arm64` 目录以管理员权限执行 `scripts/install-helper.sh`。只给脚本提权，App 以普通用户运行。卸载脚本 `scripts/uninstall-helper.sh` 也需要管理员权限，它先尝试交还系统，再移除服务和命令行程序，保留配置。卸载前请主动交还系统并核实状态。

**升级到 0.6.0 时，必须重新安装 Helper 才能应用新的访问限制。** 安装脚本把授权账户的 UID 写入 root 拥有的 `/Library/LaunchDaemons/com.cola.fanbar.plist`。launchd 在启动和服务退出后运行 `/usr/local/bin/fanbar daemon --socket /var/run/fanbar.sock`。每次重建套接字都设为 `0600`，连接时用 `getpeereid` 核对身份，只接受该账户或 root。该账户下的其他进程也能发送调速命令。请勿将接口转发到网络。

Rust 控制服务在主动调速时约每两秒运行一次。App 刷新时重新检查连接，断线时可回到本地只读监测。重启后 Helper 加载已保存的模式和曲线。配置丢失或损坏时可能采用默认值。保留以下兼容路径。

| 路径 | 用途 |
| --- | --- |
| `/Library/Application Support/fanbar/config.json` | 系统 Helper 的模式、曲线、手动转速与滞回 |
| `~/Library/Application Support/fanbar/config.json` | 普通用户配置 |
| `~/Library/Application Support/fanbar/panel-v5.json` | 基准曲线、面板选择与自定温标 |
| `/var/log/fanbar.log` | 系统服务日志 |

## 命令行与本地接口

保留命令名 `fanbar`。没有安装时可使用 `./target/release/fanbar`。以下命令只读。文本版请求摘要，JSON 版请求完整温度扫描，部分风扇数据可能来自缓存。服务不可用时可回退到本地读取。

```sh
fanbar status
fanbar status --json
```

以下是**独立的写入示例**。执行后请检查状态。手动转速也可能跨重启保留。

| 命令 | 效果 |
| --- | --- |
| `fanbar mode auto` | 交还 macOS 调速 |
| `fanbar mode screen` | 使用护屏模式和当前出风口曲线 |
| `fanbar mode cool` | 使用独立的低温优先曲线，与面板酷冷不同 |
| `fanbar mode quiet` 或 `fanbar mode max` | 静音优先或最高转速 |
| `fanbar rpm 3200` | 请求固定转速 |
| `fanbar exhaust-curve "35:1800,38:2600,42:3600,46:4300"` | 替换护屏出风口曲线，不切换模式 |
| `fanbar curve "55:2200,65:3000,75:4200,85:5800"` | 设置通用曲线，当前为 auto、cool 或 curve 时立即切到 curve |

曲线命令失联时可能只写入普通用户配置。用 `status --json` 核对 Helper 实际生效的曲线。面板会把外部更改的出风口曲线当作新基准。

`--socket` 优先于环境变量 `FANBAR_SOCKET`。二者均未指定时先尝试系统套接字，再尝试 `/tmp/fanbar.sock`。每个连接交换一行 JSON 请求和一行响应，每行上限 512 KiB。只读示例为 `{"op":"status","detail":"summary"}` 和 `{"op":"status","detail":"full"}`。

## 构建与验证

在 Apple 芯片 Mac 上以普通用户运行，需要 Xcode 命令行工具和 Rust 1.85 或更新版本。部署目标为 macOS 13。打包前取消自定义 `CARGO_TARGET_DIR`，备份需要保留的 `dist/` 内容。

```sh
cargo fetch --locked
CARGO_NET_OFFLINE=true ./scripts/package.sh
open dist/fan.app
```

脚本执行 `cargo test --locked` 和 `./scripts/check-panel.sh`，再构建 `target/release/fanbar`、临时签名的 `dist/fan.app` 与 `dist/fan-macos-arm64.tar.gz`。应用未经公证。可用 `FAN_LANGUAGE=en ./target/release/fanbar ui` 或 `FAN_LANGUAGE=zh ./target/release/fanbar ui` 指定界面语言。

重启与重连测试使用隔离套接字和临时配置。原生界面测试用模拟读数在 `target/v5/` 生成中英文截图。这些测试无法确认某款 Mac 支持实际调速。
