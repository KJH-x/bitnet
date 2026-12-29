<p align="center">
  <img src="crates/bitnet-desktop/icons/bitnet.png" alt="BitNet 软件图标" width="112" height="112">
</p>

<h1 align="center">BitNet</h1>

<p align="center">
  <a href="https://github.com/KJH-x/bitnet/actions/workflows/build.yml"><img src="https://github.com/KJH-x/bitnet/actions/workflows/build.yml/badge.svg?branch=main" alt="Build and check"></a>
  <a href="https://github.com/KJH-x/bitnet/commits/main"><img src="https://img.shields.io/github/last-commit/KJH-x/bitnet" alt="Last commit"></a>
  <a href="https://github.com/KJH-x/bitnet/releases"><img src="https://img.shields.io/github/v/release/KJH-x/bitnet?include_prereleases&label=pre-release" alt="Pre-release"></a>
</p>

北京理工大学校园网认证与连接管理器。Rust 引擎为桌面界面、终端界面、命令行和系统后台提供同一套认证逻辑。

**当前源码版本为 0.3.7。** 各平台的实现进度见 [实现与验证状态](docs/dev/STATUS.md)。

*0.3.7 界面实验分支支持在连接看板和 320 × 262 紧凑面板之间切换。详见[桌面布局](docs/dev/UI-030-LAYOUT.md)。*

公开分发入口为 [GitHub Releases](https://github.com/KJH-x/bitnet/releases)。桌面端可在连接页仅登录本次，也可验证并保存账户。Windows、macOS 和支持 StatusNotifierItem 的 Linux 桌面可用 `--silent` 启动至托盘。

Windows 安装器提供两种模式：**为所有人安装**（随系统后台运行，Windows 登录前即可连网，推荐）和**仅为自己安装**（登录 Windows 后才能连网，适合公用电脑）。安装后可在「后台服务」页改用另一种形态；安装、升级与静默参数见 [安装与维护](docs/INSTALL.md)。

## 实机运行截图

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/readme/dashboard-light.png" alt="实机运行截图：展开看板（浅色主题）" width="100%">
      <br>
      <sub>展开看板 · 浅色主题</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/readme/dashboard-dark.png" alt="实机运行截图：展开看板（深色主题）" width="100%">
      <br>
      <sub>展开看板 · 深色主题</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/readme/compact-light.png" alt="实机运行截图：紧凑面板（浅色主题）" width="62%">
      <br>
      <sub>紧凑面板 · 浅色主题</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/readme/service-dark.png" alt="实机运行截图：后台服务（深色主题）" width="62%">
      <br>
      <sub>后台服务 · 深色主题</sub>
    </td>
  </tr>
</table>

## 项目定位

BitNet 面向北京理工大学校园网，负责账号认证、连接监测和掉线恢复。项目优先追求低常驻开销和可靠安装，让用户可以通过桌面界面完成日常管理，也可以单独运行后台。Windows 是当前推进最快的平台，Linux 和 macOS 共用认证核心，分别接入各自的服务管理与凭据存储。

认证、网卡选择和自动重连由 Rust 引擎统一处理。桌面界面、终端界面和命令行均使用同一个引擎。个人模式适合日常桌面使用，系统后台负责开机后的无人值守认证。自动认证只在已确认的网络上运行，网络健康与校园账号在线状态分别显示。

## 支持范围

| 目标平台 | 发行配置 | 定位 |
| --- | --- | --- |
| Windows 7 / 8 / 8.1 | — | ❌ 放弃 |
| Windows 10 x86 | Full | 🆗 兼容（未原生验证） |
| Windows 10 / 11 x64 | Full | ✅ 正式 |
| Windows 11 ARM64 | Full | ✅ 正式目标（未原生验证） |
| Ubuntu 18.04 / 20.04 amd64 | Lite | ⚠️ 个人模式开发候选。系统服务另有开发 DEB |
| Ubuntu 22.04+ / Debian 12+ | Full | ✅ 正式 |
| Debian 11、RHEL / Rocky 9 | Lite | ⚠️ 兼容 |
| Debian 12 i386 | Lite | ⚠️ 个人模式开发候选，CI 覆盖 Debian 12 和 Ubuntu 18.04 的 32 位 ABI |
| macOS 13+ | Full | ✅ 正式目标（未原生验证） |
| macOS 11 / 12 | Full | ⚠️ 未测试，不保证 |

Lite 提供 `bitengine`、`bitmaint`、`bitctl`、TUI 和 Web 日志查看器。Full 增加 GUI 与托盘。Linux 深入验证进度见 [实现与验收状态](docs/dev/STATUS.md)，平台矩阵见 [平台与发行对照](docs/dev/PLATFORM-PARITY.md)。

## 使用方式

- `bitnet-gui`：桌面界面，首页提供六区看板和紧凑面板。顶栏可翻转看板进入设置，账号与网卡可从看板直接管理。连接区提供状态、详情、统计和诊断。「软件日志」打开内置事件查看器。Windows 可以双击托盘图标切换窗口显示。
- `bitnet-tray`：独立托盘进程，负责启动和唤出界面、单实例激活与退出编排。关闭窗口或按 Esc 只隐藏界面，引擎继续运行。
- `bitnet-tui`：在当前终端管理连接、保存的账户、网卡、后台服务和设置，浏览诊断及日志。可用 `bitctl tui` 启动，按 `Tab` 切页，按 `p` 切换 IP 地址显示。IP 地址默认隐藏。
- `bitnet-web`：按需启动的本机日志查看器，可筛选、分页、查看详情及导出 JSON。用 `bitctl web start`、`bitctl web stop` 或软件设置控制。
- `bitctl`：交互式与自动化管理。密码通过隐藏输入或标准输入提交，不接受命令行密码参数。
- `bitengine`：独立后台，用户模式或系统服务模式。GUI 退出不必终止认证引擎。
- `bitmaint`：安装、修复、启动项和更新维护。系统操作按需授权，不常驻。

```text
bitctl configure
bitctl status --json
bitctl account add --id campus --username YOUR_ACCOUNT
bitctl connect
bitctl disconnect --yes
bitctl resume
bitctl config set automatic true
bitctl trust-network --yes
bitctl profile save --id campus --name Campus
bitctl history --limit 100
bitctl tui
bitctl web start
bitctl web stop
bitctl diagnose --output report.json
bitctl service status
```

默认不开启自动认证。首次配置后选择开启。手动注销会持久暂停自动认证，用户主动连接或恢复后解除。外网或 DNS 异常不触发注销；密码被明确拒绝后停止针对该凭据的自动登录。

开启自动认证前需确认当前网络属于校园连接。未知网络的手动登录也需要明确确认；账户、网关或网络变化后仍会重新评估。确认记录不是 HTTP 网关的加密身份证明。

## 运行时占用

典型工况下的实测内存占用（Windows 11）：

* **GUI**：约 19 MiB（150% 缩放）/ 约 16 MiB（100% 缩放）
  * *隐藏界面时会释放全部资源，紧凑模式下占用更小。*
* **托盘**：约 4 MiB
* **TUI**：约 2.5 MiB
* **后台 (`bitnet-engine`)**：约 7 MiB

> 注：以上数据来源于开发者机器，请以实际情况为准。

## 文档

完整索引见 [docs/README.md](docs/README.md)：当前文档、历史记录（已移出仓库）与「每轮发包前的同步清单」。

- 安装、模式与静默部署：[docs/INSTALL.md](docs/INSTALL.md)
- 架构与安全边界（含关键接口契约）：[docs/dev/ARCHITECTURE.md](docs/dev/ARCHITECTURE.md)
- 前端（GUI / TUI / CLI / Web）：[docs/dev/FRONTENDS.md](docs/dev/FRONTENDS.md)
- 构建、签名与分发：[docs/dev/RELEASE.md](docs/dev/RELEASE.md)
- 安装维护与签名更新：[docs/dev/UPDATES.md](docs/dev/UPDATES.md)
- 实现与验证状态：[docs/dev/STATUS.md](docs/dev/STATUS.md)
- 平台与发行对照：[docs/dev/PLATFORM-PARITY.md](docs/dev/PLATFORM-PARITY.md)
- 能力覆盖矩阵：[docs/dev/FEATURE-MATRIX.md](docs/dev/FEATURE-MATRIX.md)
- 依赖许可与来源：[docs/LICENSES.md](docs/LICENSES.md)

代码采用 MIT 许可证。校园网客户端的上游跟进目标是 [BITERNET（bitoolkit/biternet）](https://github.com/bitoolkit/biternet)，原名 BitGateway，协议库现名 `biternet-client`。本项目的 SRUN 编解码移植自迁移前的 `bitgateway-client`，原始提交、版权和许可见 [gateway NOTICE](crates/bitnet-gateway/NOTICE)。`KJH-x/BIT-Connect` 与本地 netdiag 用作需求和设计参考。
