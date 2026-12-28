<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/fan-dark.svg">
  <img src="docs/brand/fan.svg" alt="fan" width="134">
</picture>

[English](README.md) · [技术说明](docs/technical.md) · [实测机型](docs/compatibility.md)

**代码是 Agent 写的。怎么烫的是我的手？**

[![你尽管跑 Agent。散热交给 fan。点击观看 1 分钟短片](docs/media/poster-zh.png)](https://aa2246740.github.io/fan/?lang=zh)

[观看中文版](https://aa2246740.github.io/fan/?lang=zh) · [Watch in English](https://aa2246740.github.io/fan/) · [下载 MP4](https://github.com/aa2246740/fan/raw/refs/heads/main/docs/media/fan-zh.mp4)

## 为什么做 fan

我让 AI Agent 连续编译、跑了一下午测试。测试还没跑完，掌托就开始发烫了。有一次，MacBook Pro 由系统调速时，我看到屏幕下方的出风口读数到了 **50°C**。热风一直吹向转轴，我也担心屏幕下沿长时间受热。

我愿意多听一点风声，换手边少一点热。所以做了 **fan**，在 Mac 菜单栏里就能查看出风口温度，让风扇早点提速。

50°C 是那次出风口附近的传感器读数。屏幕玻璃到底有多热、长期受热会不会损伤屏幕，单凭这个读数无法判断。

## 怎么调

左键点菜单栏的风扇。左上角是出风口可用探头中的最高温度，右上角是实测转速，双风扇取较高值。出风口越热，气流颜色越暖。右键还能查看掌托、CPU 和散热片温度。

| 选择 | 实际效果 |
| --- | --- |
| **自动** | 按 fan 的基础曲线调节。没有单一启动温度，滑杆隐藏。 |
| **酷冷 42°** | 提前提高出风口曲线的转速要求。切入时若已超过 42°C，还会尝试短时快降。 |
| **自定** | 42–50°C 之间，每次调 0.5°C。向左更早提速，向右更安静。松手保存，下次点自定就能恢复。 |
| **交还 macOS 调速** | 右键选择，恢复苹果的系统策略，保留温度和转速显示。 |

**为什么不到 42°C 也会提速？** 温标会移动整条出风口曲线。以默认曲线为例，自动在 42°C 请求 2,200 RPM，酷冷在 36.5°C 就请求同一转速。这里的 5.5°C 是提速提前的幅度。实际能降到几度，取决于负载、室温和机器的散热能力。fan 分别计算 CPU、散热片和出风口需要的转速，取三者最高值，再考虑降速滞回和硬件限制。

## 从源码构建，先看读数

面向有风扇的 Apple 芯片 Mac。开发机是 **M1 Pro MacBook Pro，macOS 27.3.1（26C91）**。最低构建目标为 macOS 13，实际覆盖范围见[兼容性记录](docs/compatibility.md)。无风扇的 Mac 没有可调对象。

使用原生 arm64 终端、Xcode Command Line Tools 和 Rust 稳定版（1.85 或更新）。以普通用户运行。首次构建需联网下载依赖，打包会重建项目里的 `dist/` 目录。

```sh
git clone https://github.com/aa2246740/fan.git
cd fan
./scripts/package.sh
./target/release/fanbar status
open dist/fan.app
```

本地构建使用临时签名，未经苹果公证。请先确认出风口和风扇读数合理。面板随系统首选语言显示简体中文或英文。为兼容升级，命令行、服务标识和配置路径保留原名 `fanbar`。

## 可选的风扇控制

调速需要以 root 身份运行的 Helper。请先停用其他主动调速工具，阅读[安装脚本](scripts/install-helper.sh)和[控制权限说明](docs/technical.md#local-access)。安装会替换已有同名服务及 `/usr/local/bin/fanbar`。从旧版升级时，要重装 Helper 才能启用 0.6.0 的账户限制。只有安装账户和 root 能调速，安装账户下的其他程序也能发送指令。

构建完成后，从源码根目录由管理员运行安装脚本。App 保持普通用户权限。

```sh
sudo ./scripts/install-helper.sh
/usr/local/bin/fanbar status
```

看到 `Active (Helper)` 表示 Helper 已连接。首次安装可能仍显示 `Auto (System)`。在面板中选择一个预设，再检查是否进入 `Screen Guard (Exhaust)`。Helper 会保存模式和曲线。App 在断线或唤醒后会重试连接。

**退出 App 后，Helper 仍会继续运行。** 要停止主动调速，请先交还 macOS 调速，确认状态为 `Auto (System)`。要卸载，再退出 App 并执行 `sudo ./scripts/uninstall-helper.sh`。配置和日志会保留。软件保护无法覆盖所有硬件故障，读数异常时请停止高负载任务并交还系统调速。

## 源码与许可

[技术说明](docs/technical.md) · [控制逻辑](src/engine.rs) · [预设](src/panel.rs) · [原生面板](native/FBPanel.m) · [气流动画](native/FBStage.m)

软件源码按 [MIT 许可](LICENSE) 开源。另见[第三方声明](THIRD-PARTY-NOTICES.txt)、[字体许可](packaging/fonts/README.md)和[字标来源](docs/brand/NOTICE.txt)。宣传片、音轨、海报和品牌图形单独列为创作素材，不在软件 MIT 许可范围内。
