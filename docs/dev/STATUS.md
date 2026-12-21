# 实现与验收状态

## 0.3.4 开发中 · Windows 安装与服务停止

2026-12-18，Visual Studio 及其组件安装期间，BitNet 0.3.0 升级至 0.3.3 报安装失败、回滚未完成。客户端与后台的注册版本及文件哈希均匹配 0.3.0，后台处于停止状态。原始 MSI 退出码缺失，1618 为待核实的可能原因。

安装引导在关闭实例之前检查 MSI 事务，静默模式与提权进程各自复查。遇到 1618 时按实际执行步骤恢复，单独记录已停止后台的恢复结果。[安装事务与日志](UPDATES.md#windows-installer-事务与日志)列出日志路径、错误码和回退顺序。

0.3.3 首装时，如果向导本身已经提权，完成动作的权限条件会跳过「打开 BitNet 界面」。普通权限路径只检查托盘进程创建结果。开发版由发起方核验用户桌面上的 GUI 可见响应，失败时提示从开始菜单打开。现场启动权限及实际失败阶段待核实。

Windows x64 本地验证，2026-12-18 至 20 日。

| 范围 | 结果 |
| --- | --- |
| Rust 1.98.1 | `bitnet-platform`、`bitnet-runtime` 的库与二进制单测 174 项通过。另行运行签名样本和桌面身份校验各 1 项，均通过。签名样本为 0.3.2 和 0.3.3 服务 MSI。两包全目标 Clippy、工作区格式检查通过 |
| 占用检查 | 实际 `bitmaint --scope user --action setup-msi-ready` 返回 0。独立命名互斥量覆盖占用、释放和重复检查 |
| NSIS 交互 | 隔离桌面使用模拟维护工具。首装、升级、修复分别覆盖有无运行实例时的取消和重试，12 项通过。取消返回 1618 且未进入进程确认页。重试后仅调用一次安装和一次完成动作，有运行实例时核对关闭授权参数 |
| 首装完成页 | NSIS 隔离桌面 6 项通过。模拟安装和提权，使用真实 0.3.4 托盘和 GUI 预览模式，启动验证管道带隔离后缀。个人与系统模式分别勾选、取消勾选。勾选时连续两次打开后仅一组托盘与可见子窗口，取消时两者均未启动。注入 16 和 32 两种完成警告，分别显示启动失败与响应超时提示，各场景只调用一次安装和一次完成动作 |
| 桌面启动 | 普通用户 Explorer 启动无界面测试程序，核对含中文和空格的路径、工作目录及 `--show` 参数。用户或会话不匹配时拒绝委托。独立管道覆盖缺少 GUI 和同名管道由其他程序占用 |
| NSIS 静默 | `scripts/test-windows-setup-preflight.ps1` 7 项通过，覆盖缺少模式、拒绝静默与混合参数卸载、占用、检查失败、执行阶段 1618、成功 |
| 交互卸载 | 独立桌面模拟维护工具 7 项通过。个人与系统部署各覆盖取消和确认，另测仅服务、无组件及移除阶段 1618。Rust 单测覆盖混装拒绝、组件变化、其他会话的 PID 复用及过期确认 |
| 一次性 VM 观察器 | 模拟快照往返、证据筛选、拒绝越界路径、个人安装保留独立服务及观察器自测通过。只读采样 1 秒得到 4 条记录 |
| 构建 | 7 个 x64 Release 程序完成编译，开发公钥、源码指纹和静态运行库检查通过。361 个依赖包的许可审计通过。发行安装包待生成 |
| WiX 7 | 以占位文件生成三个 x64 测试数据库，`inspect-windows-packages.ps1` 只读审计通过。三个包均含 `MSIFASTINSTALL=1`，均未设置 `DISABLEROLLBACK` |

待一次性 Windows 环境复测真实 MSI 首装、并发事务、提权取消、回退后的版本与服务状态、配置原字节及启动类型。分别通过普通双击后按需授权、右键以管理员身份运行向导两条路径，核对托盘和 GUI 所属用户、会话、权限与父子关系。分别核对客户端和服务卸载期间的 `msiexec`、`SrTasks` 与 `bitengine` 线程 CPU 时间。按 [服务退出计时](ARCHITECTURE.md) 区分停止请求、网络读取、清理与运行时销毁。用 [VM 观察器](../../scripts/test-windows-setup-vm.ps1) 分别记录独立 MSI、向导联合卸载和服务停止的耗时及恢复结果。

## Windows Setup 中断恢复（开发分支）

0.3.2 升级到 0.3.3 时，后台 MSI 已提交，客户端 MSI 尚未启动。隔离进程测试复现了 `setup_processes::desktop_request` 在 Tokio 运行时内再次调用 `block_on` 的崩溃。安装器复用外层运行时，在替换后台前完成客户端退出和个人配置校验。旧回退包的选择与中断备份策略见[安装维护](UPDATES.md#windows-setup-中断恢复)。

Windows x64 工作区通过 282 项，失败 0 项，默认跳过 5 项。其中四项是 iced-mcp 文档示例，另一项使用本机已签名的两版服务 MSI 单独执行通过。安装专项共 20 项通过，覆盖 GUI、托盘与 TUI 退出、两个版本的 MSI 混用、签名错配、配置变更、重装、归档、中文错误传输和提权进程状态码。NSIS 隔离程序通过 nsExec 回读中文错误和四项警告。格式及工作区全目标 Clippy 检查通过。

0.3.3 首次构建对应提交 `6b8d04c`，本地覆盖构建的 Setup 哈希前缀为 `3d87b475`。中断恢复代码的 UAC 交互、完整 MSI 安装、实际中断重试与回退仍待隔离 Windows 环境验证。

## 0.3.3 桌面界面实验分支

[桌面布局](UI-030-LAYOUT.md) 适用于 `experiment/ui-0.3.0`。Windows x64 工作区测试通过 276 项，失败 0 项，忽略 iced-mcp 的 4 个文档示例。格式、工作区 Clippy 全目标检查和 Web 脚本语法检查通过。Windows 命名管道测试在 IPv6 观测挂起时读取状态，模拟事件查询首次繁忙，按 40、40、20 条读取并比对全部 100 条记录。

Vello CPU 模拟数据覆盖中文深色和英文浅色界面，包含 320 × 262 紧凑设置、长网卡名、IPv6 掩码、四项探测及滚动后的固定操作栏。尺寸测试在 125%、150%、175%、200% 缩放下各执行 100 次展开与收起切换，覆盖最小尺寸和额外留白。轮询测试覆盖观测超时、短暂繁忙、持续离线及拒绝访问。事件查看器测试覆盖拖选、新事件插入、选区复制和点击日志条折叠。诊断测试覆盖站点超时、HTTP 302、有效 IPv6 回显并存，以及 PowerShell 输出中断时保留网卡和路由。实机掉线时的 IPC 错误码、跨显示器 DPI 切换和长时间运行待验证。

窗体圆角通过 55 项 GUI 测试与 42 项渲染器测试。模拟客户端在 Windows 96 DPI 上以白色底板核对四角像素，覆盖展开、紧凑、翻面和常规设置弹窗。离屏渲染检查 100%、125%、150%、175%、200% 缩放下的边缘透明度和对称性。局部重绘测试覆盖重叠更新区域。X11 实机显示待验证，Wayland 和 macOS 采用矩形外轮廓。

Windows GUI 和托盘可执行文件使用 Dark Bauhaus 图标。Windows x64 Full 0.3.3 初版的 6 个文件的开发签名和 SHA-256 校验均通过，3 个 MSI 通过只读审计。哈希前缀为 Setup `8d018a95`、Portable `3a7a79d8`、ZIP `1e387ff0`、Client `425b3565`、ClientMachine `43d30268`、Service `87ca9053`。详见[发行记录](RELEASE.md)。安装升级、Linux 和 macOS 原生窗口、真实校园网认证待验证。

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


### GUI 日志控件状态

Windows x64 历史 0.3.3 构建的四份转储定位到 Iced 控件状态的 downcast panic。日志列表使用独立状态包装，分页按钮位于 keyed 列表外部，模态遮罩隔离窗口拖动。四项本地日志回归通过，覆盖空列表、翻页、实时插入、展开详情及遮罩按键。Windows x64 GUI 全部 57 项测试通过。系统文件对话框与真实后台的完整事件导出待实机验证。
