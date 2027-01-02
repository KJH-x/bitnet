# BitNet 平台与发行对照

主线版本为 `0.3.7`。[标签构建](https://github.com/KJH-x/bitnet/actions/runs/52083490516)覆盖 Windows x64、x86 和 ARM64，macOS x86_64 和 arm64，以及 Linux amd64 和 arm64，共七个 Full 目标。Linux Lite 与 Legacy 保留开发候选状态。构建、模拟运行和隔离安装的证据分列于[验收记录](STATUS.md)（按已发布、开发分支已提交与开发分支更新分层）。

开发分支的[自动切换](FRONTENDS.md#按网关用量自动切换账号)由 Full 桌面界面配置，个人与系统后台共用判断逻辑。Windows x64 已覆盖后台模拟和客户端回归。Linux、macOS 与 Windows 其他架构的分支构建、混合版本实机与真实网关另行验收。

开发分支的[便捷模式](../INSTALL.md#windows-便捷模式)适用于 Windows x64、x86 和 ARM64 的 Portable EXE。完整 ZIP、MSI、Setup、Linux 归档与 AppImage、macOS 包均沿用各自的运行方式。Windows x64 隔离启动器和界面模拟已验证，三种架构的发行包实机验证见[验收范围](STATUS.md)。


## 平台实现与验收范围（按状态标注）

| 项目 | 状态 | 已实施 | 待验证或补齐 |
| --- | --- | --- | --- |
| 0.3.3 窗体 | v0.3.7 已发布 | Windows x64 由 Vello CPU 在外沿合成透明圆角，已核对模拟窗口像素和 5 档离屏缩放。Wayland 与 macOS 使用矩形轮廓 | X11 透明合成、跨显示器缩放及 macOS 原生窗口待验证 |
| 0.3.3 后台连接 | v0.3.7 已发布 | 连接状态与查询结果分开处理，Windows 命名管道测试覆盖 IPv6 查询挂起与事件读取重试 | Unix 实机与长时间掉线场景待验证 |
| 桌面账号与网卡操作 | 开发分支，未发版 | Full GUI 支持快捷单次登录、已登录账号可选先登出再删除、停用自动切换二次确认，以及备选网卡定位。个人与系统后台共用登出复核逻辑。详见[前端](FRONTENDS.md) | 各平台桌面交互、凭据存储和网关状态变化场景按[验收记录](STATUS.md)分别核对 |
| 浏览器探测（本地配置只读） | v0.3.7 已发布 | Windows、Linux 和 macOS 在 GUI 打开期间读取 Chrome、Edge、Chromium 与 Firefox 的本地输入和系统配置。Windows 仅为判断 DNS 是否已配置查询适配器 DNS 列表。macOS 提供 Safari 应用与进程检查 | 各平台实际浏览器版本、发行渠道、部署策略、当前档案匹配与请求路径待实机验证 |
| 浏览器自动检查调度与缓存 | 开发分支更新（2026-12-30，未发版） | 窗口就绪且首次后台连接尝试后自动读取，按已保存的健康检测间隔复查。仅有缓存计数时详情标明上次读数及更新状态。单个常驻 worker + busy 状态，15 秒超时进入 Slow 并显示「检测耗时较长，仍在后台进行」，迟到结果丢弃；计数缓存仅在真实会话、完整成功且仍处于 Reading 时写入；失败 30 秒后重试。`has_dns_servers()` 明确限定活跃且启用 IPv4/IPv6 的适配器、任一地址族非空 DNS 服务器，`dns_present` 额外检查 `OperStatus=Up` 与地址族 flags，界面文案同步为“活动网卡已配置 DNS”。详见[前端](FRONTENDS.md) | 真实多浏览器、多配置档、Windows 注册表 32/64 视图策略冲突与实机回归待提交后验收 |
| 安装器 | 开发分支已提交（019a433） | Windows 有独立 Setup：预检（`setup-probe`）、新装模式页与只读组件页、升级/修复确认页、MSI 事务检查、进程确认页、完成页；安装与完成经 `setup-install`/`setup-finish` 执行，`/uninstall` 支持一次授权移除配套服务和客户端，跨版本升级规整旧配置并保留回退副本 | 首装、升级、修复、联合卸载、取消授权、跨会话关闭和发起桌面恢复与回退仍需一次性 Windows 虚拟机 |
| 网卡与诊断（平台基线） | v0.3.7 已发布 | Linux 用 rtnetlink 读取 IPv6 DAD、生命周期、临时标记和认证目标真实选路，用 nl80211 和链路类型识别无线与隧道。macOS 接入原生 IPv6 地址查询、CoreWLAN 和每接口 DNS。Unix 可在后台离线时收集只读报告 | 物理校园 Wi-Fi、macOS 的 SSID 位置权限与系统后台读取、无法确定的地址来源。Linux 增加了 systemd-resolved DNS 缓存修复入口，续租、重绑与 macOS 定向修复仍待补 |
| IPv6 策略统一与混合来源交互 | 开发分支更新（2026-12-30，未发版） | 策略来源统一为 `Get-NetIPInterface` / `MSFT_NetIPInterface` 的 `Dhcp`、`ManagedAddressConfiguration`、`RouterDiscovery`，30 秒 TTL、失败 10 秒重试；`Ipv6UpdatePolicy::evaluate` 统一 GUI、TUI、后端预检、诊断与 PowerShell 规则；SLAAC 刷新与重置 IPv6 绑定合并为单一入口；混合来源管理页保留全部动作并高亮推荐修复，诊断只显示单一建议；`ResetIpv6` 使用独立结果 `ipv6_binding_reset` | 隔离环境真实 DHCPv6 续租、绑定切换、`netsh interface ipv6 reset`、UAC 取消与权限失败待验收 |
| 托盘 | v0.3.7 已发布；桌面生命周期改动属于开发分支（019a433） | Windows 托盘管理 GUI，成功隐藏后销毁界面进程。Linux 检查 SNI host 实际就绪，宿主消失时恢复主窗口，watcher 重启后重新登记。激活监听在退出前提交已受理的回复 | Dock64 原环境、macOS 原生菜单栏与常驻/隐藏生命周期 |
| 后台服务 | v0.3.7 已发布；开发分支（019a433）补充生命周期处理 | Windows 停止信号唤醒引擎，退出阶段记录耗时与线程 CPU 时间。Linux 与 macOS 分开读取安装、运行和开机启用状态。DEB 升级采用 `try-restart`。Unix 已安装系统助手的交互式启动有个人后台交接和失败恢复 | macOS 首次由 Installer 异步完成，结束后需核对实际后台与账户。Linux / macOS 隔离虚拟机仍需验收安装、切换、授权取消和升级保留 |
| 更新 | v0.3.7 已发布 | 根据当前安装形态选择应用内签名安装或发行入口，GUI 与 TUI 只在使用条件满足时显示自动安装选项 | 已签名 DEB 和 PKG 的升级、授权取消、回退仍需原生安装测试 |
| 软件元数据 Title Case | 开发分支更新（2026-12-30，未发版） | Windows VERSIONINFO 的 `FileDescription`、`CompanyName`、MSI `Manufacturer`/服务显示名、macOS 服务 RealName、Linux 包描述/Maintainer 与 Nix 描述统一 Title Case；`LICENSE` 与 `docs/LICENSES.md` 版权行使用 `BitNet Contributors`；`scripts/check-windows-dependencies.ps1` 校验七个程序描述 | 重新生成 MSI/便携包后核对 Apps & Features、服务显示名与包 metadata |
| 构建与发布 | v0.3.7 已发布；开发分支（019a433） | CI 使用 Rust 1.98.1 和 `--locked`。Windows 在 x64、WoW64 x86 和原生 ARM64 上执行引擎与 CLI 模拟检查。Linux 与 macOS 均覆盖两种 Full 架构 | 各平台真实安装、升级及回退。自动更新清单的托管和部署独立验收 |

当前版本的平台支持与待验证范围以上表为准；0.2.x 基线的历史表见文末[历史快照](#历史快照02x-基线非当前实现)。

### 当前补充说明

Linux 0.2.4 的归档曾在缺少可见托盘宿主时退出隐藏窗口。0.3.7 的[托盘](../../crates/bitnet-desktop/src/tray.rs)检查 SNI 宿主状态，[激活监听](../../crates/bitnet-desktop/src/tray/resident.rs)在退出前完成已接受的回复。实机验收覆盖宿主缺失、宿主重启与 Wayland 多轮退出。

0.3.7 的 [Unix 网卡采集](../../crates/bitnet-platform/src/network_unix.rs)包含 Linux 地址生命周期、路由和 macOS 地址、CoreWLAN 及 DNS 数据。来源信息缺失时标为未知。[诊断](../../crates/bitnet-runtime/src/diagnostics.rs)分列公共回显与本机地址状态。

## 构建与包型

| 项目 | 现状 | 需要的校验 |
| --- | --- | --- |
| CPU 与本机运行 | Windows 默认在 Windows 2022 运行 x64 与 WoW64 x86，ARM64 使用原生 Runner；Linux Full 使用 Ubuntu 24.04 宿主和固定 Jammy 镜像，Lite 使用固定 Bionic 镜像，i386 另加 Debian 12；macOS 使用两个 macOS 15 Runner。开发工作流可选 Windows 2025、macOS 26 | 按目标机型与系统版本记录安装和运行，单独核验 macOS 13 |
| Windows 包 | Setup、便携 EXE、ZIP、Client MSI、ClientMachine MSI 与 Service MSI。已有静态 CRT 导入检查 | 隔离 VM 检查实际安装、拒绝提权、更新、保存数据卸载及重启。x86 与 ARM64 增加原生运行 |
| Linux 包 | Full DEB、RPM、AppImage、个人归档，另有 Nix 表达式。Lite 个人归档与 legacy-system DEB 分开输出。打包检查 ELF 架构、glibc、动态库和应用集合 | 最低目标系统上的实际安装、回退和归档验证 |
| macOS 包 | Darwin 装配 DMG、PKG 和 App 归档。部署变量默认 11.0，Mach-O 校验 CPU、实际最低部署版本与动态依赖。Service PKG 签名在装配 App 之前验证 | Intel 和 Apple Silicon 的安装、授权、签名和最低支持系统启动 |
| Linux 链接 | Full 以 Jammy glibc 2.35 为基线，静态链接 Jammy 的 OpenSSL。Lite 与 Legacy 使用 glibc 2.27 和 Cargo vendored OpenSSL，i386 的 Debian 12 运行检查另用 2.36。检查动态依赖、解释器、RPATH 和包内程序 | 仓库各架构工作流结果与最低系统中的真实安装、升级和回退 |
| 工具链与版本 | CI 固定 Rust 1.98.1 并使用 `--locked`。Windows 支持预发布包号，Linux、macOS 和标签发行路径要求数字版本 | 版本提升时同步更新受支持工具链和安装包元数据 |
| 来源与能力 | 应用指纹覆盖 Cargo 工作区清单、锁文件、`.cargo` 与 `crates`。另有构建参数、安装验证标记和 SBOM | 按平台核对目标架构、工具链、实际安装及最终包摘要 |
| 发布与信任 | [发布清单](../../scripts/release_artifacts.py)按目标检查文件名、签名和构建记录，发布前核对 GitHub 草稿中各附件状态与 SHA-256 | 自动更新清单的签名与部署、macOS Developer ID 和公证单独验收 |

[构建矩阵](../../.github/workflows/build.yml) · [发布工作流](../../.github/workflows/release.yml) · [Windows 打包](../../scripts/package-windows.ps1) · [Linux 打包](../../scripts/package-linux.sh) · [macOS 打包](../../scripts/package-macos.sh) · [应用源码指纹](../../scripts/fingerprint-source.py)

## 后续顺序

1. 在校园 Wi-Fi 验证 Unix 地址来源、路由、macOS 定位权限及服务的运行与开机状态。
2. 逐一验证 Linux 各包型与 macOS 各安装来源的后台启停、升级保留偏好、凭据跨版本读取及个人后台交接。
3. 观察实际桌面。Windows 覆盖快速隐藏与唤出，Linux 覆盖真实 SNI 宿主、无宿主、X11 和 Wayland。macOS 覆盖 Finder 首启、菜单栏唤出、重新登录、跨版本 Keychain 和 launchd。

## 历史快照（0.2.x 基线，非当前实现）

### 历史版本的用户功能（0.2.x 基线）

| 能力 | Windows 基准 | Linux | macOS |
| --- | --- | --- | --- |
| 前端与引擎 | GUI 内置日志和诊断报告。独立托盘、CLI、TUI、按需日志 Web UI 使用 runtime IPC | 同一组入口，托盘使用 D-Bus SNI。显示依赖桌面托盘宿主 | 同一组入口，托盘使用菜单栏，单击打开。macOS 原生交互待验 |
| 网卡和选路 | 网卡类型、算出的目标路由及源地址可交叉核验，有 Hyper-V 分类 | `/proc/net/route` 主表配合 UDP 源地址校验。策略路由、多路径和虚拟网卡类型覆盖有限 | 有通用的接口与目标路由查询，网卡角色、无线与 DNS 元数据不完整 |
| 无线识别 | WLAN API 提供 SSID，网络规则和信任使用该字段 | SSID 走 Wireless Extensions ioctl。驱动或设备没有该接口时信息为空 | 无线标志固定为 false，SSID 为空。BIT-mobile、按 SSID 匹配的规则和网络信任缺字段 |
| 本机 IPv6 | 逐地址提供 DAD 状态、来源、生命周期和临时标志。0.2.4 接受常规与临时首选地址并存 | 通用清单提供地址与前缀。DAD 状态和来源为 Unknown，首页即使有公网地址仍可能显示待定 | 与 Linux 同一信息缺口 |
| 公网检测与诊断 | HTTP 回显、固定 IPv6 直连、实际选路、DNS、接口信息和修复前后复测 | HTTP 探针共享。诊断的接口与路径证据依赖 `ip`、`ss` 等工具，GUI 在后台离线时禁用诊断 | HTTP 探针共享。使用部分系统命令采集，GUI 在后台离线时禁用诊断 |
| IPv6 修复 | 主机接口按链路、绑定及路由筛选。GUI 有启用、DHCPv6 续租、SLAAC 刷新、重绑、网卡重启、DNS 清理和条件式协议栈重置 | GUI 定向修复仅 Windows 开放。可迁移的目标是等效恢复与复测，系统命令按平台设计 | 同左 |
| 服务安装和切换 | 三个 MSI：per-user `Client`、per-machine `ClientMachine`、per-machine `Service`；Setup 按安装模式（`/MODE` 取 `user` 或 `service`）选择，安装、启动、停止及个人后台交接有独立处理 | Full DEB 最低 systemd 249。legacy-system 开发 DEB 最低 237，使用双路径凭据交付。GUI 通过 `pkexec` 调用固定的系统助手。[凭据交付](CREDENTIAL-DELIVERY.md) | PKG 带 launchd 和特权助手。首次启用通过 Installer 交互完成，调用方收到的是已打开安装器。系统范围和个人范围交接待原生验证 |
| 后台运行与开机启动 | 运行与开机启动分开查询，停止会把启动类型改为手动 | systemd 可分开查询，手动停止保留启用状态。DEB 初装启用并启动服务，升级沿用已配置的开机启动状态，仅重启已运行的服务。真实发行包的升级状态待验收 | 当前使用 `launchctl print` 推断 `enabled`，混淆了加载状态和开机设置。服务已安装但被 bootout 时，GUI 可能仍将其当作首选系统后台 |
| 凭据 | DPAPI 和独立的 Windows 服务身份 | 桌面依赖 Secret Service 与 `secret-tool`，系统依赖 systemd 的 LoadCredential。轻量环境缺会话密钥环时，账户保存能力受限 | 使用 Keychain 与系统 broker。Finder 初次运行、跨包升级后账户可用性及签名身份仍待原生验证 |
| 更新 | 支持签名 MSI；全用户安装经发行页的已签名 Setup 更新，`ClientMachine.msi` 作为独立资产供安装与回退；满足条件的个人模式有无需提权的自动安装 | 应用内只识别 DEB 差分渠道，维护程序调用 `dpkg`。RPM、AppImage、Nix 和 tar 缺原渠道安装路径 | 应用内识别 PKG，需管理员。DMG 拖入或仅装客户端且没有特权助手时，应用内安装入口受限 |

在 0.2.x 基线中，软件设置的更新页在三个系统都显示「自动安装无需提权的个人版更新」，执行层只允许 Windows 个人模式且机器未安装系统服务。应按实际包型和系统能力展示「自动安装」「需授权安装」或「查看更新」。[设置视图](../../crates/bitnet-gui/src/views/settings.rs) · [自动更新策略](../../crates/bitnet-runtime/src/update_policy.rs) · [维护实现](../../crates/bitnet-runtime/src/maintenance.rs)

### 历史支持等级矩阵（0.2.8 源码与 0.2.6 安装基线）

标记与行为单向对应，数字只用于说明"为什么不是上一级"。

| 标记 | 含义 | 本表默认证据 |
| --- | --- | --- |
| ✅ 完整 | 主线完整支持 | 已构建、`fmt`/`clippy`/测试门禁通过；**真实安装与实机运行未验证**（0.2.6 `installation_tested=false`） |
| 🆗 可用 | 无法完整支持但应无问题 | 仅编译或交叉检查通过，未原生运行 |
| ⚠️ 候选 | 兼容开发配置或尽力兼容 | 见各目标的脚注 |
| ❌ 禁用 | 该配置不提供组件 | — |

脚注：

- **³** legacy-system 开发 DEB 已实现；237/245 隔离服务验证通过，DEB 安装与 OS 升级另验。[凭据交付](CREDENTIAL-DELIVERY.md)
- **⁵** 需可用的 Secret Service（桌面密钥环），缺失时报错而不保存明文。
- **⁶** 仅手动开发打包触发，没有正式发行产物。

| 功能 | Win10/11 x64 | Win10 x86 | Win11 ARM64 | Linux amd64 22.04+ | Linux amd64 18.04/20.04 | Linux arm64 | Linux i386 | macOS 13+ | macOS 11–12 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 认证引擎（登录/注销/状态） | ✅ | 🆗 | 🆗 | ✅ | ✅ | 🆗 | 🆗 | 🆗 | ⚠️ |
| 自动认证与断线重连 | ✅ | 🆗 | 🆗 | ✅ | ✅ | 🆗 | 🆗 | 🆗 | ⚠️ |
| 网络信任与规则 | ✅ | 🆗 | 🆗 | ✅ | ✅ | 🆗 | 🆗 | 🆗 | ⚠️ |
| 诊断 | ✅ | 🆗 | 🆗 | ✅ | ✅ | 🆗 | 🆗 | 🆗 | ⚠️ |
| CLI（`bitnet-cli`） | ✅ | 🆗 | 🆗 | ✅ | ✅ | 🆗 | 🆗 | 🆗 | ⚠️ |
| TUI | ✅ | 🆗 | 🆗 | ✅ | ✅ | 🆗 | 🆗 | 🆗 | ⚠️ |
| Web 日志查看器 | ✅ | 🆗 | 🆗 | ✅ | ✅ | 🆗 | 🆗 | 🆗 | ⚠️ |
| 原生 GUI | ✅ | 🆗 | 🆗 | ✅ | ❌ | 🆗 | ❌ | 🆗 | ⚠️ |
| Tray 与桌面通知 | ✅ | 🆗 | 🆗 | ✅ | ❌ | ⚠️ | ❌ | 🆗 | ⚠️ |
| MCP 图形自动化 | ✅ | 🆗 | 🆗 | ✅ | ❌ | 🆗 | ❌ | 🆗 | ⚠️ |
| 系统服务（无人值守、登录前） | ✅ | 🆗 | 🆗 | ✅ | ⚠️³ | 🆗 | ❌ | 🆗 | ⚠️ |
| 系统范围凭据加密 | ✅ | 🆗 | 🆗 | ✅ | ⚠️³ | 🆗 | ❌ | 🆗 | ⚠️ |
| 用户范围凭据加密 | ✅ | 🆗 | 🆗 | ✅⁵ | 🆗⁵ | 🆗 | 🆗⁵ | 🆗 | ⚠️ |
| 应用内检查更新 | ✅ | 🆗 | 🆗 | ✅ | 🆗 | 🆗 | 🆗 | 🆗 | ⚠️ |
| 应用内安装更新 | ✅ | 🆗 | 🆗 | 🆗 | ❌ | 🆗 | ❌ | 🆗 | ⚠️ |
| 原生安装包（MSI/DEB/PKG） | ✅ | 🆗 | 🆗 | ✅ | ⚠️³ | 🆗 | ❌ | 🆗 | ⚠️ |
| 便携包（ZIP/TAR.GZ） | ✅ | 🆗 | 🆗 | ✅ | ⚠️⁶ | 🆗 | ⚠️⁶ | 🆗 | ⚠️ |

Ubuntu 18.04/20.04 的 amd64 Lite 个人模式已有程序启动与模拟记录。Debian 11、RHEL/Rocky 9 按发行版补运行证据。i386 常规 CI 配置 Debian 12/glibc 2.36 和 Ubuntu 18.04/glibc 2.27 两种独立运行环境。三种架构的旧系统 DEB 和 Lite 归档均是独立开发候选。

上述两表为 Windows 0.2.6、Linux 0.2.4 与 macOS 0.2.3 基线及其 0.2.8 源码/0.2.6 安装支持等级快照，只作历史记录；其中提到的 macOS 托盘/开机状态、更新页提示、安装与凭据行为不代表当前 v0.3.7 或开发分支实现。当前实现以上表与[前端](FRONTENDS.md)为准。
