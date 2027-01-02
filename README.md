# BitNet

北京理工大学校园网认证与连接管理器。Rust 引擎为桌面界面、终端界面、命令行和系统后台提供同一套认证逻辑。

**当前源码版本为 0.3.7。** 已发布基线为 v0.3.7；开发分支 `feat/account-failover-ui-release`（含 2026-12-30 的改动）尚未发版。各平台的实现进度与状态分层见 [实现与验证状态](docs/dev/STATUS.md)。

开发分支采用 `bitnet-engine`、`bitnet-cli` 和 `bitnet-maint`。已发布的 v0.3.7 分别使用 `bitengine`、`bitctl` 和 `bitmaint`。从该版本升级时，请按[程序名称与脚本](docs/INSTALL.md#程序名称与脚本)更新命令。

桌面端可在六面板看板与 320 × 262 紧凑窗口之间切换。在「网络检测」中点击「浏览器」右侧的状态徽标，可查看本机代理与安全 DNS 配置。详见[桌面布局](docs/dev/UI-030-LAYOUT.md)。

公开分发入口为 [GitHub Releases](https://github.com/KJH-x/bitnet/releases)。Windows、macOS 和支持 StatusNotifierItem 的 Linux 桌面可用 `--silent` 启动至托盘。

桌面端可在连接页单次登录，也可验证并保存账号。开发分支的「登录校园网」窗口默认单次登录，在密码框按回车即可提交。要留存账号，请点「验证并保存」。删除已登录账号时，可勾选「登出账号并删除」。详见[登录与账号管理](docs/dev/FRONTENDS.md#登录与账号管理)。

Windows 安装器提供两种模式：**为所有人安装**（随系统后台运行，Windows 登录前即可连网，推荐）和**仅为自己安装**（登录 Windows 后才能连网，适合公用电脑）。安装后可在「后台服务」页改用另一种形态；安装、升级与静默参数见 [安装与维护](docs/INSTALL.md)。

Windows 单文件版适合免安装使用。需要开机联网或管理系统后台时，请选 Setup 或完整 ZIP。参见[便捷模式与切换方法](docs/INSTALL.md#windows-便捷模式)。

## 项目定位

BitNet 面向北京理工大学校园网，负责账号认证、连接监测和掉线恢复。项目优先追求低常驻开销和可靠安装，让用户可以通过桌面界面完成日常管理，也可以单独运行后台。Windows 是当前推进最快的平台，Linux 和 macOS 共用认证核心，分别接入各自的服务管理与凭据存储。

认证、网卡选择和自动重连由 Rust 引擎统一处理。桌面界面、终端界面和命令行均使用同一个引擎。个人模式适合日常桌面使用，系统后台负责开机后的无人值守认证。自动认证只在已确认的网络上运行，网络健康与校园账号在线状态分别显示。

## 支持范围

| 目标平台 | 发行配置 | 定位 |
| --- | --- | --- |
| Windows 7 / 8 / 8.1 | — | ❌ 放弃 |
| Windows 10 x86 | Full | 🆗 CI 覆盖 WoW64，32 位系统待验 |
| Windows 10 / 11 x64 | Full | ✅ 正式 |
| Windows 11 ARM64 | Full | ✅ 原生运行器通过引擎与 CLI 模拟测试，桌面安装待验 |
| Ubuntu 18.04 / 20.04 amd64 | Lite | ⚠️ 个人模式开发候选。系统服务另有开发 DEB |
| Ubuntu 22.04+ / Debian 12+ | Full | ✅ 正式 |
| Debian 11、RHEL / Rocky 9 | Lite | ⚠️ 兼容 |
| Debian 12 i386 | Lite | ⚠️ 个人模式开发候选，CI 覆盖 Debian 12 和 Ubuntu 18.04 的 32 位 ABI |
| macOS 13+ | Full | ✅ Intel 和 Apple Silicon 构建通过，桌面安装待验 |
| macOS 11 / 12 | Full | ⚠️ 兼容性待验证 |

Lite 提供 `bitnet-engine`、`bitnet-maint`、`bitnet-cli`、TUI 和 Web 日志查看器。Full 增加 GUI 与托盘。Linux 深入验证进度见 [实现与验收状态](docs/dev/STATUS.md)，平台矩阵见 [平台与发行对照](docs/dev/PLATFORM-PARITY.md)。

## 产品决策

- **不做遥测**：连接恢复、重试与错误统计只留本机。问题反馈走用户主动导出的诊断包，软件内预览摘要，文件由用户手动提交。更新检查仅拉取发布清单和安装包，不附带账号、网卡、诊断结果或稳定设备标识。
- **只做签名软件更新，不做远程控制或策略推送**：客户端主动拉取 HTTPS 清单，经内置公钥验证后检查版本、平台与安装范围，按本机设置提示或执行已开启的个人版自动更新；系统服务升级仍走本机管理员授权与安装链。账号切换、信任、出口、认证地址与系统设置都由本机操作控制。
- **按需诊断**。本地报告展示各站点响应、耗时和选路，分享前请核对其中的地址和连接信息。诊断包的字段规划见 [加密诊断包计划](docs/dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md)。

## 扩展方向

1. **连接可靠性**：先做隧道环境的只读出口推荐，再按接口与已确认网络保存状态；区分有线门户、`BIT-web`、系统认证的 `BIT-mobile` 与普通网络；出口、认证与外网可用性分别判断。
2. **日常操作与平台覆盖**：继续完善 Linux 与 macOS 的桌面体验，增加可选实时网速，保留独立后台部署方式。
3. **安装和发行**。在隔离环境验证跨版本升级和回退，评估签名更新清单的托管方式与安装包下载可达性。
4. **本地排障**：三平台同批提供按需诊断、可读摘要与加密报告。

认证协议与同类功能的上游跟进对象是 [BITERNET](https://github.com/bitoolkit/biternet)。

## 使用方式

- `bitnet-gui`：桌面界面，首页提供六区看板和紧凑面板。顶栏可翻转看板进入设置，账号与网卡可从看板直接管理。连接区提供状态、详情、统计和诊断。「软件日志」打开内置事件查看器。Windows 可以双击托盘图标切换窗口显示。
- `bitnet-tray`：独立托盘进程，负责启动和唤出界面、单实例激活与退出编排。在 Windows 上，关闭主窗口或在顶层按 Esc 请求隐藏。保存完成后 GUI 进程退出，托盘和引擎继续运行。
- `bitnet-tui`：在当前终端管理连接、保存的账户、网卡、后台服务和设置，浏览诊断及日志。可用 `bitnet-cli tui` 启动，按 `Tab` 切页，按 `p` 切换 IP 地址显示。IP 地址默认隐藏。
- `bitnet-web`：按需启动的本机日志查看器，可筛选、分页、查看详情及导出 JSON。用 `bitnet-cli web start`、`bitnet-cli web stop` 或软件设置控制。
- `bitnet-cli`：交互式与自动化管理。密码通过隐藏输入或标准输入提交，不接受命令行密码参数。
- `bitnet-engine`：独立后台，用户模式或系统服务模式。GUI 退出不必终止认证引擎。
- `bitnet-maint`：安装、修复、启动项和更新维护。系统操作按需授权，不常驻。

```text
bitnet-cli configure
bitnet-cli status --json
bitnet-cli account add --id campus --username YOUR_ACCOUNT
bitnet-cli connect
bitnet-cli disconnect --yes
bitnet-cli resume
bitnet-cli config set automatic true
bitnet-cli trust-network --yes
bitnet-cli profile save --id campus --name Campus
bitnet-cli history --limit 100
bitnet-cli tui
bitnet-cli web start
bitnet-cli web stop
bitnet-cli diagnose --output report.json
bitnet-cli service status
```

默认不开启自动认证。首次配置后选择开启。手动注销会持久暂停自动认证，用户主动连接或恢复后解除。外网或 DNS 异常不触发注销；密码被明确拒绝后停止针对该凭据的自动登录。

开启自动认证前需确认当前网络属于校园连接。未知网络的手动登录也需要明确确认；账户、网关或网络变化后仍会重新评估。确认记录不是 HTTP 网关的加密身份证明。

## 开发与安全演示

构建桌面端和完整工作区需要 Rust 1.93 或更新工具链，以及平台原生编译工具。桌面端的滚轮动画由固定到上游提交的 Iced 0.15 开发版提供。用户安装包不需要 Rust、Python、Node 或 WebView。

```text
cargo test --workspace
cargo build --workspace
cargo run -p bitnet-cli -- --help
```

Windows PowerShell 的隔离演示（合成账户，无校园网请求）：

```powershell
$env:BITNET_DATA_DIR = Join-Path $PWD '.local/demo'
$env:BITNET_SIMULATE_ONLY = '1'
New-Item -ItemType Directory -Path $env:BITNET_DATA_DIR -Force | Out-Null
target/debug/bitnet-cli.exe --data-dir $env:BITNET_DATA_DIR start --simulate
target/debug/bitnet-cli.exe --data-dir $env:BITNET_DATA_DIR account select demo
target/debug/bitnet-cli.exe --data-dir $env:BITNET_DATA_DIR connect
target/debug/bitnet-cli.exe --data-dir $env:BITNET_DATA_DIR status --json
target/debug/bitnet-cli.exe --data-dir $env:BITNET_DATA_DIR stop
```

演示模式的账户仅保存在内存；设置和暂停状态保存在指定演示目录。不要在演示中输入真实校园网密码。开发测试不会安装系统服务、修改网卡、终止其他程序或执行真实注销。

## 文档

完整索引见 [docs/README.md](docs/README.md)：当前文档、计划未实施、历史记录（已移出仓库）与「每轮发包前的文档同步清单」。

- 安装、模式与静默部署：[docs/INSTALL.md](docs/INSTALL.md)
- 架构与安全边界（含关键接口契约）：[docs/dev/ARCHITECTURE.md](docs/dev/ARCHITECTURE.md)
- 前端（GUI / TUI / CLI / Web）：[docs/dev/FRONTENDS.md](docs/dev/FRONTENDS.md)
- 构建、签名与分发：[docs/dev/RELEASE.md](docs/dev/RELEASE.md)
- 安装维护与签名更新：[docs/dev/UPDATES.md](docs/dev/UPDATES.md)
- 实现与验证状态：[docs/dev/STATUS.md](docs/dev/STATUS.md)
- 平台与发行对照：[docs/dev/PLATFORM-PARITY.md](docs/dev/PLATFORM-PARITY.md)
- 历史能力覆盖矩阵（2026-10-31 快照，已归档）：见 [docs/README.md 历史记录](docs/README.md#历史记录已移出仓库跟踪)（本机 `.local/archive/docs-archive-20261230/FEATURE-MATRIX.md`）
- 依赖许可与来源：[docs/LICENSES.md](docs/LICENSES.md)

代码采用 MIT 许可证。校园网客户端的上游跟进目标是 [BITERNET（bitoolkit/biternet）](https://github.com/bitoolkit/biternet)，原名 BitGateway，协议库现名 `biternet-client`。本项目的 SRUN 编解码移植自迁移前的 `bitgateway-client`，原始提交、版权和许可见 [gateway NOTICE](crates/bitnet-gateway/NOTICE)。`KJH-x/BIT-Connect` 与本地 netdiag 用作需求和设计参考。
## GUI 自动化

桌面程序内置 [iced-mcp](https://github.com/allient/iced-mcp) 桥接。运行 `bitnet-gui --iced-mcp` 前，设置 `BITNET_SIMULATE_ONLY=1`、独立测试目录的绝对路径 `BITNET_DATA_DIR` 和至少 32 字符的随机 `ICED_MCP_TOKEN`。可用 `ICED_MCP_PORT` 指定空闲端口，再用 `iced-mcp-server` 和同一令牌连接 `127.0.0.1`。普通启动不监听端口。桥接不提供系统剪贴板或应用消息日志。
