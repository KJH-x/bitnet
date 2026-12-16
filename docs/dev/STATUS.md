# 实现与验收状态

## 0.3.3 桌面界面实验分支

[桌面布局](UI-030-LAYOUT.md) 适用于 `experiment/ui-0.3.0`。Windows x64 工作区测试通过 276 项，失败 0 项，忽略 iced-mcp 的 4 个文档示例。格式、工作区 Clippy 全目标检查和 Web 脚本语法检查通过。Windows 命名管道测试在 IPv6 观测挂起时读取状态，模拟事件查询首次繁忙，按 40、40、20 条读取并比对全部 100 条记录。

Vello CPU 模拟数据覆盖中文深色和英文浅色界面，包含 320 × 262 紧凑设置、长网卡名、IPv6 掩码、四项探测及滚动后的固定操作栏。尺寸测试在 125%、150%、175%、200% 缩放下各执行 100 次展开与收起切换，覆盖最小尺寸和额外留白。轮询测试覆盖观测超时、短暂繁忙、持续离线及拒绝访问。事件查看器测试覆盖拖选、新事件插入、选区复制和点击日志条折叠。诊断测试覆盖站点超时、HTTP 302、有效 IPv6 回显并存，以及 PowerShell 输出中断时保留网卡和路由。实机掉线时的 IPC 错误码、跨显示器 DPI 切换和长时间运行待验证。

窗体圆角通过 55 项 GUI 测试与 42 项渲染器测试。模拟客户端在 Windows 96 DPI 上以白色底板核对四角像素，覆盖展开、紧凑、翻面和常规设置弹窗。离屏渲染检查 100%、125%、150%、175%、200% 缩放下的边缘透明度和对称性。局部重绘测试覆盖重叠更新区域。X11 实机显示待验证，Wayland 和 macOS 采用矩形外轮廓。

Windows GUI 和托盘可执行文件使用 Dark Bauhaus 图标。Windows x64 Full 开发包位于 `dist/BitNet-0.3.3-windows-x64/`。6 个文件的开发签名和 SHA-256 校验均通过，3 个 MSI 通过只读审计。哈希前缀为 Setup `8d018a95`、Portable `3a7a79d8`、ZIP `1e387ff0`、Client `425b3565`、ClientMachine `43d30268`、Service `87ca9053`。详见[发行记录](RELEASE.md)。安装升级、Linux 和 macOS 原生窗口、真实校园网认证待验证。

## 0.2.9 预发布

标签为 `v0.2.9`。矩阵包括 Windows x64、x86、ARM64，Linux Full amd64、arm64，以及 macOS Intel、Apple Silicon。Linux 的 OpenSSL 静态链接和 macOS 的系统 shell、许可审计由分支检查覆盖。

Windows x64 工作区测试为 244 项通过、4 项按配置跳过。发布与打包规则的 37 项脚本测试以及 actionlint 检查通过。

0.2.9 的七目标构建通过，服务包签名返回 `Missing protected release signing key`。该错误对应可复用签名任务缺少调用方的密钥名称映射。[0.2.9 构建与签名记录](https://github.com/KJH-x/bitnet/actions/runs/48827015600)

Windows x64、x86、ARM64 的服务包、客户端和最终装配均有实包回放记录。验证覆盖 SDK 中的 `wdf` 目录、卸载动作 DLL 导出、三份 MSI 的只读审计、Setup 与便携包生成、ZIP 内层载荷、SHA-256、签名交接和 SBOM。x64、x86 使用独立验收密钥。ARM64 回放采用发行工作流的原始载荷和已签名服务包。macOS 两个架构的实际服务 PKG 均通过发布公钥验签。

0.2.8 修补提交的生产载荷验收包括两个 Linux Full 目标和两个 macOS 内嵌服务 PKG。[Linux 生产载荷](https://github.com/KJH-x/bitnet/actions/runs/48814708998) · [macOS 生产载荷](https://github.com/KJH-x/bitnet/actions/runs/48814710784)

## 0.2.8 预发布准备

工作区版本为 0.2.8，发布标签为 `0.2.8`，目标为 GitHub Pre-release。Full DEB 的 TUI/Web 文件迁移从这一版起生效。发行矩阵保留七个 Full 目标，另有 amd64、arm64、i386 各自的 Lite 和 Legacy 候选。Legacy DEB 采用人工升级和回退。

| 检查 | 当前证据 |
| --- | --- |
| 工作流和签名 | actionlint 通过。0.2.8 标签和 Pre-release 草稿门禁通过本地模拟。Minisign 2.0.0 的 SLH-DSA-SHA2-128s 完成临时密钥的分阶段交接和统一清单实测。Rust 维护程序通过官方 CLI 产出的签名、篡改拒绝以及既有 Ed25519 签名回归。 |
| Windows | 0.2.8 的 x64 工作区通过 244 项测试，4 项按测试配置跳过，严格 Clippy 通过。0.2.8 的 WoW64 x86 通过 4 GiB 下载长度回归。WoW64 x86 全套单测、严格 Clippy 和两种架构各 41 项 Vello CPU 测试在版本提升前通过。 |
| Linux amd64 | Jammy 里的 Full 和 Lite 引擎、CLI 测试通过。Lite 通过 11 项模拟端到端用例，以及 TUI、Web 日志、GNOME Keyring 用例。合成 DEB 完成成对升级、回退、单独移除 GUI，账号密文与主密钥哈希保持一致。合成 Full 包验证了 TUI/Web 文件归属、RPM 和 AppImage 内层载荷。 |
| Linux i386 | 0.2.8 在 Ubuntu 18.04/glibc 2.27 的 32 位环境通过平台和运行库的 118 项测试，包括密钥替换、2038 年后的 SQLite 时间戳、超过 4 GiB 的文件偏移和下载长度。0.2.7 源码阶段在同一环境及 Debian 12/glibc 2.36 通过五个程序的 ELF 校验、11 项模拟端到端用例、TUI、Web 和 GNOME Keyring 验证。 |
| 发行验证 | 标签 `0.2.8` 指向已签名提交 `c2528d7`。该提交的分支检查通过。标签工作流的 Windows 构建通过，Linux Full 在 OpenSSL 链接校验失败，macOS 在内嵌服务 PKG 的脚本解析失败，签名和发布未执行。[分支检查](https://github.com/KJH-x/bitnet/actions/runs/48709858032) · [标签发布记录](https://github.com/KJH-x/bitnet/actions/runs/48710803444) |

分支检查覆盖 Linux ELF 依赖、macOS 系统 shell 语法及严格许可审计。Linux amd64、arm64 的生产载荷打包通过。macOS ARM64 和 Intel 的离线严格许可审计分别覆盖 357、358 个依赖，缺项均为 0。生产载荷验证入口为 `verify_release_payloads`，签名与发布由标签触发。[Linux 生产载荷验证](https://github.com/KJH-x/bitnet/actions/runs/48803273124) · [Development packages](https://github.com/KJH-x/bitnet/actions/workflows/development-packages.yml)

## 发布门禁

| 范围 | 已验证 | 待验证 |
| --- | --- | --- |
| Linux DEB | 合成包的成对升级、回退和文件归属。执行包内配置脚本，验证缺组件或改动 unit 时拒绝配置、中断遗留的临时文件清理，以及已有主密钥保持一致。 | 在 systemd 237、245、249 的独立虚拟机安装真实包，验证运行及手动停止状态下的升级、真实重启、回退与回环网关自动认证。固定虚拟机镜像后拉入 CI。 |
| Linux Lite 与 Legacy | 候选构建定义覆盖 amd64、arm64、i386。i386 的两个 ABI 已完成 0.2.7 源码阶段原生运行。 | arm64 候选的原生构建与运行，Legacy 各架构的实际 DEB 安装。证据齐备并批准后逐个加入发布矩阵。 |
| Windows | ARM64 原生运行测试和 x86 WoW64 测试均有对应 CI 路径。开发打包可选择 Windows 2025。 | Windows 2025 的 WiX／NSIS 打包。Windows ARM64 和实际 Windows 10 x86 的安装、升级、ACL、服务身份 DPAPI、开机和回退。 |
| macOS | Intel 和 Apple Silicon 均有构建与 Mach-O 校验路径。 | 两架构安装、无人值守 Keychain、重启、授权取消，以及最低支持版本 macOS 13 实机。 |
| 正式发行 | 本地校验签名清单、资产集合和篡改拒绝。 | 正式标签的七目标成品、签名审批、远端草稿资产校验、Pre-release 状态与下载复核。 |

## 历史记录

0.2.7 及更早的支持与验收记录见 [已签名提交中的历史状态](https://github.com/KJH-x/bitnet/blob/1ac08a2e3298c2212d1b5e4ad870205518cbdb1e/docs/dev/STATUS.md)。本地档案保留原记录全文。
