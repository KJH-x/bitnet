# 实现与验收状态

## 0.2.7

以下为版本提交前的源码和隔离运行检查。本轮尚未生成 0.2.7 安装包。

- Linux 已拆分 Full、Lite 与 legacy-system。Rust 1.98.1 在 Ubuntu 18.04 构建 Lite，五个程序的最高 GLIBC 符号版本均为 2.27，ELF 未依赖共享 OpenSSL。Bionic TLS 用例验证了证书信任和主机名拒绝行为。在 Ubuntu 18.04、20.04 和 22.04 的最小镜像中验证了五个入口。Ubuntu 22.04 容器通过 10 项引擎/CLI 模拟端到端检查，另通过 TUI 导航、终端复原和 Web 日志鉴权、读取、关闭。
- 在仅有回环网络的 Jammy 容器用 GNOME Keyring 验证 Lite 个人凭据。密钥环不可达、密钥项缺失或返回错误密钥时，拒绝保存并保留原密文。恢复密钥后，重启引擎可读取原账号并继续添加账号。
- 系统后台支持原生及旧版 systemd 凭据交付。Ubuntu 18.04/237、20.04/245 和 22.04/249 隔离服务验证覆盖权限、停启、密文保留、错密钥、坏库及 IPC 拒绝。[凭据交付](CREDENTIAL-DELIVERY.md)
- Jammy amd64 从固定源码编译 Minisign 0.12，使用临时密钥完成签名与验签。构建与发布工作流通过 actionlint 1.7.10。
- Windows x64 工作区测试（236 通过、4 忽略）及严格 Clippy 通过，平台测试在 x64 和 x86 各通过 16 项。macOS Intel 和 Apple Silicon 的平台 crate 通过 Rust 1.98.1 交叉严格 Clippy。GitHub 原生作业及实际安装记录单独核验。

## 0.2.6

- Windows x64 开发包已生成于 `dist/BitNet-0.2.6-windows-x64/`，共 6 个签名产物：`BitNetSetup-0.2.6-windows-x64.exe`（26.75 MiB，内嵌三个 MSI）、`BitNetPortable-0.2.6-windows-x64.exe`（7.02 MiB）、`BitNet-0.2.6-windows-x64.zip`（15.31 MiB）、`BitNet-0.2.6-windows-x64-Client.msi`（12.73 MiB，per-user）、`BitNet-0.2.6-windows-x64-ClientMachine.msi`（12.73 MiB，per-machine）、`BitNet-0.2.6-windows-x64-Service.msi`（2.24 MiB），含 6 个 `.minisig`、`SHA256SUMS`、`build-info.json` 与 `build-source.json`（`version=0.2.6`、`renderer=vello-cpu`、`source_sha256=5dd113b6fdc658c19a0ecbbe78f80e7171e3881e9889fe5c199d09bc1c07ac73`、127 个应用输入、`development=true`、`installation_tested=false`、`wix_source=7.0.0/b8977d6`）。`SHA256SUMS` 6 行重算一致（Setup `5bb34f25…`、Portable `f10345cd…`、ZIP `a8ea4026…`、Client `24d43253…`、ClientMachine `82b782d3…`、Service `f33b1266…`），Minisign 用开发公钥对 6 个产物全部通过。本包在本次文档修订之前构建；随后只改了 `docs/` 与 `AGENTS.md`，未改应用源码。
- Windows 托盘统一启动 GUI。首次打开及隐藏后再次唤出时，GUI 的父进程均为 `bitnet-tray`。托盘退出等待 GUI 正常结束。Windows 隔离桌面验证四种启动入口和 26 次关闭重开，Linux GUI 与托盘通过编译检查。
- Setup 区分个人客户端、全用户客户端和系统服务的 MSI 注册。安装与修复路径核对版本和签名，已有安装沿用当前模式，首装分别控制立即启动服务与开机自启。进程确认绑定已验证的进程身份，升级在替换前要求可用回退包。配置规整保留有效字段，回退恢复原字节。目标引擎完成启动核验后清理其已提交的配置备份。
- Setup 页面流：预检经只读 `bitmaint --action setup-probe` 取得已装版本、组件清单、运行中实例和服务状态；新装显示模式页（为所有人安装 / 仅为自己安装）与只读组件确认页，已有安装跳过这两页，改走升级或修复确认页；仅当发现运行实例时出现进程确认页；完成页的启动、开机自启选项按模式与首装/升级分支显示，桌面快捷方式默认勾选。安装与完成阶段分别调用 `setup-install --mode` 与 `setup-finish --mode … --desktop/--launch/--autostart/--start-service`，权限提升仍由 `bitmaint` 的固定动作完成。
- Windows 工作区通过 235 项测试，严格 Clippy 和格式检查通过。Ubuntu 22.04 通过运行时全目标编译。Windows x86、x64、ARM64 的 WiX 测试素材可编译，NSIS 使用替身验证页面编译、静默模式和安装参数。真实的 UAC、MSI 安装、迁移、故障注入与回退仍需一次性 Windows 环境。升级使用停止服务、覆盖安装和验证服务重新就绪的流程。已建立的校园网会话随后台停止保留。涉及其他会话中的图形前端时，Setup 在停止进程前报告无法恢复该会话。本轮保留交接文档。

- 0.2.6 的 Linux 系统作用域在凭据初始化失败时仍可能报告就绪。0.2.7 修复了该行为。[凭据交付与就绪条件](CREDENTIAL-DELIVERY.md)

## 0.2.5

- Windows x64 开发包已生成于 `dist/BitNet-0.2.5-windows-x64/`：`BitNetSetup-0.2.5-windows-x64.exe`（12.75 MiB）、`BitNetPortable-0.2.5-windows-x64.exe`（6.96 MiB）、`BitNet-0.2.5-windows-x64.zip`（15.14 MiB）、`BitNet-0.2.5-windows-x64-Client.msi`（12.57 MiB）、`BitNet-0.2.5-windows-x64-Service.msi`（2.17 MiB），含 5 个 `.minisig`、`SHA256SUMS`、`build-info.json`（源码指纹 `1e120809…`、`development=true`、`installation_tested=false`）。自校验：`SHA256SUMS` 5 行重算一致，Minisign 用开发公钥对 5 个产物全部通过；包内实测（解压 zip、隔离模拟）显示 `v0.2.5`、状态卡掩码 15 点、三徽标同列 x=589、设置页无保存/放弃、网络页保留单页签且眼睛在 x=1068。门禁：`cargo fmt --check`、`cargo clippy --locked --workspace --all-targets -D warnings`、`cargo test --locked --workspace` 全部通过。本轮未构建 Linux 与 macOS 包，未安装包、未注册服务、未执行真实校园网认证。

## 平台一致性修复中的版本

- Unix 增加 IPv6 地址、无线和诊断数据采集，Linux 以实际目标路由选择认证接口。Mac 的 IPv6、DNS、无线入口仍需原生验收。来源不明的地址保持原有的未知语义。
- Linux 修复缺少可见托盘宿主时的静默启动，也修复了宿主消失与重新注册。WSLg 的 X11 和 Wayland 在隔离 SNI 宿主下复核了上述路径，各 10 次退出都收到回复。Windows 新发现的红叉关闭与双击唤出竞态已修正，两次各 26 轮实测唤出均通过。
- Linux 与 macOS 拆分后台运行和开机启用，DEB 升级保留管理员的启停选择。模拟 `systemctl` 核对了初装、升级命令序列。Ubuntu 22.04 的隔离容器通过 10 项模拟 CLI 端到端测试。
- Windows x64 通过 221 项工作区测试，Ubuntu 22.04 通过 215 项，各跳过 4 个 Iced 文档示例，两平台严格 Clippy 通过。Windows CLI 全量端到端用例需要无 BitNet 系统服务的环境，因此本机只运行了隔离托盘回归。
- PE / ELF 架构、glibc 下限和动态库检查以现有产物验证，Mach-O 架构和部署信息以二进制构造样例验证。共享发布规则以七套构造产物检查完整矩阵及缺包拒绝。实际发布、macOS 原生打包和安装升级仍待验。
- 本轮开发源码的范围与剩余工作见 [平台与发行对照](PLATFORM-PARITY.md)。版本及现有发布包沿用下方 0.2.4 记录。

## 0.2.4

- 连接状态的本机 IPv6 徽标在存在至少一个首选公网地址时显示正常。常规地址与首选临时地址共存、仅剩弃用公网地址和首选静态 ULA 的组合均有回归覆盖。
- 托盘在旧 GUI 退出期间保留唤出请求，短暂 IPC 失败后重试，GUI 建窗后才报告就绪。Windows x64 用解包后的开发包检查 26 轮快速唤出，覆盖立即发送 SHOW、TOGGLE 及系统红叉。另验证静默启动、双击切换和托盘退出。测试通过实际可见的窗口判断结果。
- Windows x64、Linux amd64 的开发包已生成，十个包的 SHA-256 与开发 Minisign 签名已校验。两个目标的应用源码指纹为 `186085e2dc288784d3bfc396a1192e83d287d18656436c3beba9b31720cce918`。Windows 包有 Setup、便携 EXE、ZIP 与双 MSI。Linux 在 Ubuntu 22.04 生成双 DEB、AppImage、RPM 与用户 tar。
- Windows 工作区测试 218 项、Ubuntu 22.04 工作区测试 209 项通过，各忽略 4 项 Iced 文档示例。两平台的严格 Clippy 通过。
- 0.2.4 的 Linux 用户归档在 WSLg 隔离 SNI 宿主下完成 X11 与 Wayland 各十轮唤出和关闭。X11 经 Xlib 查到可见窗口。Wayland 依据 GUI 建窗确认，首次退出托盘没有收到确认，重跑收到确认且退出码为 0。另验证了无 SNI host 时静默启动会丢失窗口入口，见平台对照。
- macOS 0.2.4 需 Darwin 构建和原生验收。系统安装、真实校园认证与 Dock64 桌面环境未参与本轮测试。
- Unix 本机地址状态、服务与更新渠道差距，以及各架构的构建与原生验证缺口见 [平台与发行对照](PLATFORM-PARITY.md)。

## 0.2.3

- Windows x64 和 Ubuntu 22.04 amd64 开发包已生成，应用源码指纹均为 `a87c54e6cbb97b89cde775b04787696628b778f180a0881d85987af340050b44`。Windows 产物包括 Setup、便携 EXE、ZIP 和两个 MSI。Linux 产物包括两个 DEB、RPM、AppImage 和便携归档。每个平台均附开发 Minisign 签名和 SHA-256 清单。
- 连接页在 840×600 的中英文布局测试中最多显示四条 IPv6 地址，地址区没有滚动容器。诊断可读取完整地址列表。
- Windows 便携发布包的隔离模拟完成十轮隐藏和唤出，GUI 每轮退出，托盘与模拟引擎持续运行。隐藏后的托盘私有内存平均约 2.34 MiB，GUI 单独平均约 12.87 MiB，唤出到窗口可见为 594–764 ms。WSLg 的 Wayland 和 X11 单独运行时分别通过十轮托盘激活与退出。并行运行两个图形会话时，WSLg 的 X11 客户端出现 `XOpenDisplayFailed`，Wayland 完成十轮。图形测试使用隔离的 StatusNotifier 测试宿主。
- Windows 工作区测试 218 项通过，Ubuntu 22.04 工作区 209 项通过，各忽略 4 项 Iced 文档示例。Windows 和 macOS Intel Rust 交叉 Clippy 检查通过。macOS Intel 原生打包待重签推送。Windows 运行中升级和卸载、macOS 原生桌面行为待隔离环境验收。
- IPv6 Guard 位于独立实验分支，提供 Windows 和 Linux x64 测试归档。服务注册、服务身份权限和实际 DHCPv6 续租待实验环境验收。

2026-11-30，**0.2.2** 的 Windows x64 开发包已构建于 `dist/BitNet-0.2.2-windows-x64/`：`BitNetSetup-0.2.2-windows-x64.exe`（11.97 MiB）、`BitNetPortable-0.2.2-windows-x64.exe`（6.88 MiB）、`BitNet-0.2.2-windows-x64.zip`（14.17 MiB）、`Client.msi`（11.80 MiB）、`BitNet-0.2.2-windows-x64-Service.msi`（2.17 MiB），含 5 个 `.minisig`、`SHA256SUMS`、`build-info.json`（`version=0.2.2`、`arch=x64`、`development=true`、`renderer=vello-cpu`、`mcp_bridge_included=true`、`installation_tested=false`、源码指纹 `a0514a3e…`）。自校验：`SHA256SUMS` 5 行逐个重算一致，Minisign 用开发公钥对 5 个产物全部通过。包内实测（解压 zip、隔离模拟数据目录）：侧栏版本 `v0.2.2`、状态卡掩码 15 个定点圆点、三个健康徽标同列 x=589、设置页无「保存/放弃」、网络页基础模式保留「选择网卡」页签且右侧眼睛在 x=1068。门禁：`cargo fmt --check`、`cargo clippy --locked --workspace --all-targets -D warnings`、`cargo test --locked --workspace`（217 项）全部通过。本轮同时把此前未签名的 `17d3ea1` 重签（`git commit --amend -S`），其余提交均带签名。未安装包、未注册服务、未执行真实校园网认证；未构建 Linux 与 macOS 包。

2026-11-30，源码更新为 **0.2.2**：在 0.2.1 的基础上补齐未提交的界面修正（设置写入排队与「已确认修改」条幅、更新页仅在切入时检查、删除当前账户前 5 秒锁、维护完成后的自启与模式消息），并把此前未签名的 0.2.1 提交重签。版本号仅用于本轮的打包轮次，未改变功能范围。

2026-11-27，0.2.1 界面追加修正。四条 IPv6 地址按内容撑开，单个首选静态 ULA 可满足本机 IPv6 正常条件，临时 ULA 不计数。设置条幅显示已确认的修改，连接检测页统一操作按钮与只读认证服务器的宽度。更新页只在切入时触发进入检查，删除当前账户的确认按钮等待 5 秒。Windows 工作区通过 217 项测试，Clippy 无警告。隔离模拟实测确认了设置写入及条幅、控件对齐，以及 5 秒前保留当前账户、5 秒后可以删除。四地址高度未在带四条地址的实机上复测。

2026-11-27，源码更新为 **0.2.1**。连接页按当前绑定网卡展示全局 IPv6，公网探测和本机地址采样由引擎调度。桌面设置即时提交，数字在失焦、回车或停止输入 500 毫秒后提交。GUI 和 TUI 按系统服务状态自动选择后台。Windows 诊断报告增加校园网关 Ping、两条路由跟踪和报告级检测时间。TUI 增加账户、网络、服务及设置页并保留终端日志。

Windows 工作区测试通过 215 项，Iced 示例文档测试忽略 4 项。Vello CPU 像素与渲染测试通过 39 项，Clippy 无警告。Windows 隔离模拟环境通过三轮同一 HWND 的红叉隐藏与单实例恢复，并验证状态徽标对齐、按钮悬停像素变化、设置即时写入、TUI 六页导航和日志。另用 WSL Ubuntu 检查工作区。真实 Windows 服务交接、管理员操作、校园网 ICMP 测量和 macOS 本轮仍待实机验证。0.2.1 尚未打包。

2026-11-26，按用户要求打出 **0.2.0-alpha** 开发包：`dist/BitNet-0.2.0-alpha-windows-x64/`，含 `BitNetSetup-0.2.0-alpha-windows-x64.exe`（11.78 MiB）、`BitNetPortable-0.2.0-alpha-windows-x64.exe`（6.73 MiB）、`BitNet-0.2.0-alpha-windows-x64.zip`（13.94 MiB）、`Client.msi`（11.62 MiB）、`BitNet-0.2.0-alpha-windows-x64-Service.msi`（2.16 MiB）及 5 个 `.minisig`、`SHA256SUMS`、`build-info.json`。`build-info.json` 记录 `version=0.2.0-alpha`、`arch=x64`、`development=true`、`renderer=vello-cpu`、`mcp_bridge_included=true`、`installation_tested=false`、源码指纹 `a6ba34fe…`。自校验：`SHA256SUMS` 5 个文件逐个比对通过，Minisign 用开发公钥对 5 个产物全部 `-V` 通过。包内实测：解压后的 `bitnet-gui.exe` 侧栏显示 `v0.2.0-alpha`，软件设置 → 连接检测 的四个数字输入框显示 60/300/300/5（截图 `workspace/bitnet-merge-20261125/acceptance/shots/pkg-0.2.0-alpha-checks.png`），确认 Vello 文本缺陷修复已随包发布。本轮版本策略变更：工作区版本允许预发布后缀，`scripts/package-version.py` 与 `scripts/package-windows.ps1` 相应放宽校验，MSI `ProductVersion` 取数字主体 `0.2.0`、ProductCode 仍按完整版本派生（详见 `docs/RELEASE.md`）。打包脚本须用 pwsh 7 运行（Windows PowerShell 5.1 缺 `HashData`）。未安装包、未注册服务、未执行真实校园网认证；未构建 Linux 与 macOS 包。

2026-11-26，0.2.0 界面按既有视觉决策逐屏修正完成，并改用**控件坐标断言**验收（不再靠肉眼判断截图）。改动：账户页与后台服务页去掉重复的子标签（`账户列表`/`服务管理`），页面级动作（`刷新`、`刷新统计`）统一放到页头右侧，不再游离在卡片下方；`显示高级设置` 由开关改为复选框并独立成「高级」分组，设置页各组之间加分隔线与呼吸间距；网络页在基础模式下不再显示只有一个页签的导航行；模拟模式下网络→IPv6 页给出真实原因（「模拟模式下不能更改…」）并列出网卡只读状态，替换原先错误归因的「仅可在 Windows 正常运行时更改」；添加账户弹窗的网络事实行改为单行（网卡名省略号收尾，不再换行），「远程桌面可能断开」独立成段；禁用态按钮不再填成灰块（普通动作=描边、撤销=描边红、推荐=实心），危险操作的禁用态保留红色语义；连接检测的分页只在多页时出现；连接检测预览的条件列按 CJK 全宽重新测量，条件标签右对齐、数值左对齐并与相邻列留出 20px 间隔（此前中文字符实际宽度被 monospace 度量低估，导致「正文完全匹配」与相邻数值挤在一起）。验收工具：`workspace/bitnet-merge-20261125/acceptance/layout-check.py` 通过应用内 iced-mcp 的控件树直接断言几何（列对齐、同行重叠、卡片左右边、页签基线、复选框与开关的控件占位差、文本 fit），**65 项全部通过**，其中英文界面下发现并修掉了「Use saved account」按钮文字溢出 9px；同时 `visual-qa.py` 38 个场景全部出图（2 个场景因模拟模式禁用维护动作而跳过并记录原因）。门禁：`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace` 全部通过。本轮改动未提交、未重新打包，等待逐屏验收。

2026-11-26，Vello（唯一渲染后端）的文本渲染缺陷第一轮修复完成并复核。实测缺陷与根因：`iced_graphics` 的 `Text::Editor` / `Text::Paragraph` / `Text::Raw` 只保存弱引用，保留图层重绘（截图或 `present` 复用图层）时 `upgrade()` 已失败，导致整段文字零像素——表现就是所有 `text_input` 的值是空框（真实窗口与 iced-mcp 截图都会出现，用 `PrintWindow` 抓窗口、关掉补丁即可复现）。修法是录制图元时就固定排版结果（`TextSnapshot`：`layout_runs` 的 `line_y` + `LayoutGlyph` + `scroll`），绘制不再依赖 widget 存活；同时修掉同批审计发现的：无界图层（`Rectangle::INFINITE`）产生 NaN clip 使整层不出像素、`Text::Raw` 失效时用 `return` 中断整层、geometry 线性渐变 `todo!()` panic、`SwashContent::SubpixelMask` 静默丢字形、字形缓存键缺 alpha 维度（半透明文字复用不透明位图）。`crates/bitnet-gui/vendor/iced_renderer` 的测试由 12 项增至 38 项（含「录制后丢弃 widget 仍有像素」「无界图层仍出像素」「几何图元坐标不被双重偏移」「1px 描边居中」「阴影 damage 覆盖 2.5σ」等），并逐条做了负向验证（关掉对应修复后测试确实失败）。门禁：`cargo fmt --all -- --check`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`cargo test --locked --workspace`（213 项）、`cargo test --locked -p iced_renderer --lib`（38 项）全部通过。真机复核：软件设置 → 连接检测 的四个数字输入框在窗口抓取与截图里都是 60 / 300 / 300 / 5，键入后可见（9960）。补丁与逐项审计结论见 `crates/bitnet-gui/vendor/iced_renderer/VENDOR-PATCHES.md`。仍待验收：本轮的视觉偏差修正（账户/服务页重复子标签、`显示高级设置` 用开关而非复选框、IPv6 页缺卡片与模拟模式文案、添加账户弹窗换行与分段、服务页按钮状态样式）与重新渲染的逐屏验收图；`image`/`svg` 路径在当前特性集未编译，未做像素级验证。

2026-11-26，BitNet 0.2.0 的 Windows x64 开发包已构建：`dist/BitNet-0.2.0-windows-x64/`，含 `BitNetSetup-0.2.0-windows-x64.exe`、`BitNetPortable-0.2.0-windows-x64.exe`、`BitNet-0.2.0-windows-x64.zip`、`Client.msi`、`BitNet-0.2.0-windows-x64-Service.msi` 及对应 `.minisig`、`SHA256SUMS`、`build-info.json`。`build-info.json` 记录 `version=0.2.0`、`renderer=vello-cpu`、`mcp_bridge_included=true`、源码指纹 `bb02bad7…`；Minisign 自校验与 `SHA256SUMS` 逐文件核对通过。开发机未安装包、未注册服务、未执行真实校园网认证；本轮未构建 Linux 与 macOS 包。

2026-11-26，0.2.0 合并后在主线上复跑验收（Windows x64）：`cargo test --locked --workspace` **213 项通过**、`cargo test --locked -p iced_renderer --lib` **12 项通过**，`cargo fmt --all -- --check`、`cargo check --locked --workspace --all-targets`、`cargo clippy --workspace --all-targets -- -D warnings` 通过。托盘在同一进程同一 HWND 上连续 3 轮「隐藏（`WM_CLOSE`，等同红叉）→ 再次启动恢复（单实例 SHOW）」全部正确，无弹窗时 Esc 隐藏与随后恢复也通过；修复前同一脚本在第 2 轮起隐藏失效，可复现原缺陷。连接状态页 IPv6 行按反馈简化为「IPv6 → 地址 → 状态」，不再出现「站点/本机」文字；站点回显仅保留在 IPv6 详情弹窗与诊断报告。IPv6 复测事务（私有父目录、事务 ID 绑定、过期/损坏拒绝、确认失败可重试）与逐地址明细（DAD/前缀/生命周期）均以单元测试覆盖，真实重启后的复测链路与教育网内实际回显仍待验证。

2026-11-26，BitNet 0.2.0 把 Vello CPU 并入主线并成为唯一渲染后端。`crates/bitnet-gui/vendor/iced_renderer`（自 `experiment/iced-vello-cpu` 的 `9a40c74` 引入，11 个文件）由根 `Cargo.toml` 的 `[patch."https://github.com/iced-rs/iced.git"]` 替换上游渲染器；`cargo tree --locked -p bitnet-gui` 只出现本地 `iced_renderer` 与 `vello_cpu`，不再包含 `iced_tiny_skia`；锁文件按新源码重新解析后用 `--locked` 复核。打包脚本移除 `-Renderer`/`RENDERER` 变体参数与产物后缀，输出目录回到 `dist/BitNet-0.2.0-windows-<arch>`，`build-info.json` 的 `renderer` 固定 `vello-cpu`，Linux 与 macOS 脚本补写同名文件（`version`/`arch`/`renderer`/`source_sha256`）。本轮验证范围：Windows x64 上 `cargo test --locked -p iced_renderer --lib` 12 项通过；`cargo check --locked --workspace --all-targets`、`cargo test --locked --workspace`（195 项，其中 vendored iced-mcp 共 27 项）、`cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets -- -D warnings` 通过；`scripts/package-version.py` 输出 `0.2.0`，打包脚本仅做语法检查（PowerShell 解析、`bash -n`）与 `--for-package` 校验，未执行打包。未安装包、未注册服务、未执行真实校园网认证；未重建 Linux 与 macOS 包，渲染性能与视觉结论沿用 0.1.7 与实验分支的对照数据。`scripts/package-macos.sh` 的 `Info.plist` here-doc 缺少结束标记（`acf0f7a` 起即存在，会把后续脚本吞入 plist）已在本轮修正，渲染结果经 `plistlib` 校验；macOS 打包仍待真机验证。

2026-11-24，BitNet 0.1.7 的 Windows x64 开发包（`tiny-skia` 与 `vello-cpu` 两个变体）使用各自分支源码与同一开发 Minisign 密钥构建，两包各自通过 Minisign 自校验与 `SHA256SUMS` 逐文件核对。产物为 `dist/BitNet-0.1.7-windows-x64/` 与 `dist/BitNet-0.1.7-windows-x64-vello-cpu/`，`build-info.json` 记录版本、渲染后端、`mcp_bridge_included` 与源码指纹。本轮改动：IPv6 偏好改由站点回显判定（不再以本机 socket 协议为准），fake-IP 域名照常请求并按回显判断出口协议；Vello 分支修复弹窗阴影在局部重绘时重复叠加（840×600 模拟窗口 36 次悬停对照，修复前后由 43,115 像素偏差降为逐像素一致，托盘恢复同样一致）。两分支在 Windows 各自通过 185 项工作区测试与严格 Clippy；Vello 分支由 `9a40c74` 与主线 `ed52db4` 对齐。开发机未安装包、未注册服务、未执行真实校园网认证；未重建 Linux 与 macOS 包。

2026-11-23，BitNet 0.1.6 的 Windows x64 开发包（`tiny-skia` 与 `vello-cpu` 两个变体）使用同一源码与开发 Minisign 密钥构建，两包各自通过 Minisign 自校验与 `SHA256SUMS` 逐文件核对。产物为 `dist/BitNet-0.1.6-windows-x64/` 与 `dist/BitNet-0.1.6-windows-x64-vello-cpu/`，含 Setup、Portable、ZIP、Client/Service MSI 与 `build-info.json`；后者记录渲染后端（`renderer`）、是否包含 iced-mcp 桥接（`mcp_bridge_included`，默认不监听）与源码指纹。两个变体的 `Client.msi` 沿用固定文件名，`Service.msi` 带版本与变体后缀。开发机未安装包、未注册服务、未执行真实校园网认证；本轮未重建 Linux 与 macOS 包。

主线与 `experiment/iced-vello-cpu` 分支在 Windows 各自通过 182 项工作区测试（含 vendored iced-mcp 的 26 项）、格式检查与严格 Clippy。Vello 分支由 `1e1bfaa` 与主线 `dc52f4c` 对齐。

IPv6 探测使用系统选路，域名解析到可路由的 fake-IP 时继续请求站点，出口协议按实际回显判定。默认附带固定 IPv6 地址的 HTTPS 直连检测。认证网卡地址与站点所见出口分别显示。Windows 已用本机只读接口核对 Hyper-V 外部交换机的物理端口、虚拟网卡和实际路由。主线与 Vello CPU 分支的 Windows、WSL 测试通过。本机按同一系统路由验证了两个探测站点，BitNet 与 Chrome 均收到了公网 IPv6 回显。此时 DNS 返回公网地址。回归测试覆盖 fake-IP 答案保留和转发后回显判定，Mihomo TUN 的实网回显仍待核对。Cloudflare 字面量检测在本机超时。

Windows「网络 → 高级 → IPv6」新增「续租 IPv6」：对已连接且已启用 IPv6 的指定网卡重启 IPv6 绑定，重新触发路由器发现，再请求 DHCPv6 续租。命令成功不代表已经拿到可用 IPv6；校园网未登录时是否能收到路由通告或租约，待另一台实机验证。

iced-mcp 桥接适配现有 Iced 0.15。普通启动不开启监听；使用 `--iced-mcp`、独立模拟数据目录和令牌时才允许本机连接。Windows 模拟已验证令牌校验、控件树、截屏和点击。

0.1.5 桌面交接：Windows GUI 按用户会话复用已有窗口，区分手动打开与登录启动；服务页拆分状态与操作。IPv6 网卡开关位于「网络 → 高级 → IPv6」及连接状态的 IPv6 详情；「软件设置 → 常规」可恢复已暂停的自动认证。认证环境以名称保存、同名更新，原有 ID 继续兼容。连接检测的三个进阶参数默认折叠。

Windows 模拟桌面验证了原窗口从最小化和托盘恢复、离屏回到主屏、10 次并发唤醒，以及原进程无响应时的 1.56 秒超时提示。旧版无参数的登录启动项可通过关闭并重新开启一次选项迁移。两分支在 Windows 和 WSL 分别通过 153、149 项工作区测试，Windows 各通过 10 项模拟端到端检查。

Vello CPU 实验分支与主线使用同一 Iced 核心和桌面布局。Windows 对照覆盖 12 组画面与托盘恢复；WSLg X11 两版均能显示模拟连接页。从托盘恢复时，Vello 在 Windows 重新呈现整块窗口缓冲区，修复偶发的局部白屏。未复测滚轮首帧延迟。两版的 Windows x64 与 Linux amd64 开发包各 5 个，均校验签名、哈希和包内程序；Linux 构建需要 glibc 2.39。未在开发机安装系统服务或切换真实网卡。

待处理的界面问题：认证 IP、本机 IP、IPv6 和 DNS 同屏时的信息密度；「重新认证」和「重新连接后台」的术语区分。

2026-11-19，0.1.4 同步 Handover 的单行网卡表、独立 IPv6 状态行和两种字重的思源黑体子集。Windows 模拟界面在中文 1120×780 和英文 840×600 下复核，侧栏宽 168，导航行间距 38，网卡行高 36，网卡 IP 可正常切换显示。IPv6 通过本地探测夹具验证，账号切换通过模拟网关覆盖成功、拒绝后恢复及过期确认。真实校园网和 Windows 协议切换仍待实机验收。

2026-11-18，BitNet 0.1.3 的 Windows x64 与 Linux amd64 验收包使用同一源码指纹和开发密钥。Windows 双 MSI、Setup、便携 EXE 和 ZIP，以及 Linux 双 DEB、AppImage、RPM 和个人压缩包，均通过 Minisign 与 SHA-256 校验。Windows ZIP 与 Linux 个人压缩包各通过 10 项模拟端到端检查，Windows ZIP 另通过 Web 日志查看器检查。Windows MSI 升级标识与 0.1.2 一致。Linux 产物在 WSL Ubuntu 24.04 构建，需要 glibc 2.39。实际安装、服务升级、重启和校园网认证仍待验收。

2026-11-17，主页面、弹窗和设置导出预览切换为 Iced `0.15.0-dev`（`bb97596`）的原生平滑滚动。Windows x64 与 WSL Ubuntu 的工作区测试、Clippy、依赖许可检查通过；Nix 两个平台的依赖构建配置求值通过。

Windows 日志弹窗加载 40 条模拟记录的分段复测中，滚轮到首次重绘回调约 1 ms，位图提交低于 1 ms。1120×780 窗口的首帧绘制中位数为 154 ms，17–18 块局部重绘区域重复绘制了弹窗遮罩、面板和卡片。同步 GDI 采样后首帧可见延迟中位数为 181 ms，仍高于 100 ms 目标。

本地对照构建把这些局部区域合为一个边界矩形，首帧绘制中位数降至 38 ms，首帧可见延迟为 51–68 ms，8 次单格滚轮都记录到 6 次滚动位置更新。该结果来自 Windows 实验构建，当前发布代码仍使用 Iced 的原有重绘分组。

2026-11-16，0.1.2 对齐 BITERNET 的桌面和发行功能。新增首次登录入口、一次性登录、键盘操作、Linux 托盘和静默启动、GitHub 新版提示、AppImage、RPM、单文件 Windows 便携版及 Nix 安装入口。协议层新增受限校站入口探测、请求 IPv4 和哑终端注销选项。

Windows x64 118 项测试、WSL Ubuntu 117 项测试及两平台严格 Clippy 通过。WSL 独立 D-Bus 会话复核了静默启动、托盘图标、菜单注册及退出。Windows 双 MSI、Setup、便携 EXE 与 Linux amd64 DEB、AppImage、RPM 完成开发签名构建。Nix 已固定输入并检查语法。Nix 完整构建、macOS 实机、0.1.2 校园网协议兼容项和生产签名发行待验。

后续项目：[三平台加密诊断包](PLANNED-ENCRYPTED-DIAGNOSTICS.md)，决策已记录，计划中，暂不实施。

界面选型：[MyGo 轻量化调研](https://github.com/KJH-x/bitnet/blob/416d776/docs/MYGO-UI-EVALUATION-2026-11-11.md)，当前保留 Iced。

现场反馈：[Windows 首装反馈](https://github.com/KJH-x/bitnet/blob/416d776/docs/WINDOWS-FIRST-INSTALL-FEEDBACK.md)。2026-11-12 故障机成功安装并启动系统后台。2026-11-13 同一机器临时换用门户兼容修正版引擎，验证有线校园网网页注销后由 BitNet 自己成功重连。随后现场验收通过：0.1.0 → 0.1.1 → 0.1.0 → 0.1.1，配置和加密账户文件保持一致，最终 0.1.1 正常运行，校园网会话未中断。系统重启且无人登录时的行为仍待验收。

Windows x64 0.1.1 后台升级包采用 Rust 1.93.1 和现有开发签名。该构建全 workspace 100 项测试通过。对比 0.1.0 服务修正版和 0.1.1 MSI，确认版本提升、ProductCode 不同、UpgradeCode 和服务身份一致、永久数据组件及其 ACL 一致，且旧产品移除位于安装事务内。从服务 MSI 和便携 ZIP 解出的引擎与现场最终安装的引擎一致。产物和结果见 [Windows 后台升级验收](https://github.com/KJH-x/bitnet/blob/416d776/docs/WINDOWS-FIRST-INSTALL-FEEDBACK.md#windows-后台升级验收)。开发机未注册或升级服务。

首批界面和交互改进已进入源码，见 [实施进度](https://github.com/KJH-x/bitnet/blob/416d776/docs/WINDOWS-FIRST-INSTALL-FEEDBACK.md#首批界面改进)。这批改动独立于现场已验收的 0.1.1 安装包。

这是本地开发验收版本，尚未公开发布。各项需求的源码位置、证据和剩余验收见 [200 项需求矩阵](FEATURE-MATRIX.md)。不能将构建、模拟测试或项目签名等同于真实校园网可用性、操作系统信任或全部安装验收。

## 已得到的证据

- Windows x64 四个程序已构建：GUI、CLI、认证引擎、按需维护工具。使用独立 Iced 软件渲染，用户电脑不需要 Rust、Python、Node 或 WebView。
- Windows x64 实际生成 Client MSI、Service MSI 和 NSIS 一体安装器；Service MSI 在 Client MSI 内离线缓存。Minisign 项目签名已自行验证，使用明确标注的开发密钥，没有付费代码签名信誉。
- 网关协议有 25 项单元与 loopback 测试，覆盖算法、状态解析、绑定、响应上限、重定向和超时等边界；未向真实校园网登录或注销。
- Windows 凭据保护与原生平台测试、WSL Linux 平台测试通过；macOS 平台模块曾用项目私有 sysroot 完成 x86_64 交叉检查。交叉检查不代表真实 macOS Keychain、launchd、安装或运行通过。
- CLI/IPC 模拟联调验证账户元数据不返回密码、设置修订冲突、注销暂停跨重启、密码错误停止重试、换密恢复、导入不能绕过暂停或拒绝标记、停引擎后不会误启真实认证引擎。
- 新增运行时测试覆盖未知网络不自动发送凭据、导入不能新增网络信任、认证域锁竞争、多环境切换权限与暂停保留、IPv6 loopback 探测、自适应间隔，以及签名更新与下载攻击边界。
- 2026-10-27 Windows 全 workspace 共 100 项单元/集成测试通过（core 4、gateway 25、platform 8、GUI 13、runtime 48、两个后台命令入口各 1），严格 Clippy 与格式检查通过。最终 release 的真实 CLI/IPC 模拟联调另有 10 组通过，报告 `.local/e2e/20261027-030635-9782f6b54c/report.json`。
- Windows 最终构建改用静态 CRT，解决额外 `VCRUNTIME140.dll` 安装依赖；源码与构建前后指纹一致。安装包和二进制的最终导入表核查以发行报告为准。
- 已按用户时间约束，在 2026-10-27 03:00 后完成七个 GUI 页面的只读 Computer Use 检查，并于 03:07 复核最终 release 的模拟横幅。范围与限制见 [界面检查](https://github.com/KJH-x/bitnet/blob/416d776/docs/GUI-SMOKE.md)。
- 2026-10-31 经用户授权完成当前真实在线会话的只读验证：正式 Rust 接口绑定与状态查询成功，六字段原始响应回放匹配、系统选路一致，测试结束仍在线且网络快照未变。没有输入密码、登录、注销或启动引擎。发现累计值的界面措辞易误解，已修正。范围见 [实网只读报告](https://github.com/KJH-x/bitnet/blob/416d776/docs/LIVE-READONLY-2026-10-31.md)。

2026-10-31 文案修订已重新离线构建 Windows x64 和 Linux amd64 包，应用源码指纹为 `1a96595e474537cb5bd4f4c41686ed94f27236e2f5a4de3956c8fa7db34844ec`（50 文件）。两平台的引擎、CLI、维护工具共六个程序与旧版字节相同，仅 GUI 改变；新包签名与真实解包核对通过。旧包和原源码归档当时存放在 `dist/archive/20261027/`，该目录已在后续清理中移除；当前包哈希见 [本轮记录](https://github.com/KJH-x/bitnet/blob/416d776/docs/validation-2026-10-31.json)。

2026-10-27 对最终 Windows x64 release 引擎的隔离模拟采样持续 600 秒、300 个样本：内存峰值 **11.99 MiB**，中位数 **11.94 MiB**，CPU 平均 **0.0234% / 单逻辑核心**，达到该场景的 30 MiB、0.1% 目标。引擎 SHA-256 为 `25da79410054534d2fd9bb90becece2f0c333acc2e842f489ab026e9a49504c5`，证据文件为 `.local/e2e/20261027-030625-b046cb8e37/benchmark.json`；可随源码查看的测量与包哈希摘要见 [本轮验证记录](https://github.com/KJH-x/bitnet/blob/416d776/docs/validation-2026-10-27.json)。它不包含 GUI、真实网络请求或更新下载，不构成长期性能验收。

2026-10-27 源码归档口径修正：初次 54 文件指纹误含 4 个未参与构建的预览临时文件，对当日实际 50 个应用输入计算 `f7a7043c…`；原构建指纹与逐文件映射完整保留，见 [来源记录](https://github.com/KJH-x/bitnet/blob/416d776/docs/build-source-provenance.json)。打包工具新增 3 项回归测试通过，当次修正没有改变应用源码或二进制。2026-10-31 的界面措辞修订另行记录，不沿用旧版源码指纹。

## 仍需补齐的功能

主要待补功能包括 macOS SSID 查询、完整 IPv6 地址/路由诊断、安装后分步配置及账户迁移向导，以及部分错误文本的完整双语。逐项状态见需求矩阵。

## 尚未执行的必要验收

- 不同校区/有线/Wi-Fi、主动登录/注销、离线、其他账号占用、密码错误、校方限额及恢复等业务场景。已验证的是当前 Windows 路由器下游的既有在线会话只读查询；没有获取或使用真实账户密码。
- Windows 10/11/Server 的标准用户安装、系统服务安装、开机未登录、跨用户管理、同域争用、取消 UAC、卸载保留数据、重装后 DPAPI、安装失败回滚和升级恢复。开发主机没有注册产品服务或修改启动项。
- Linux Ubuntu 22.04、Debian i386、ARM64，及 Intel/Apple Silicon macOS 的实际安装和运行。WSL Ubuntu 24.04 仅证明相应构建/测试路径；macOS 无登录 Keychain、代码身份 ACL 和重启需真机验收。
- GUI 真实账户输入、认证确认、托盘、系统通知、高 DPI、屏幕阅读器和其他平台视觉验收。单主机七页只读检查不代表全部交互已验收。
- 连续 14 天运行、睡眠/唤醒与 DHCP 变化、长期故障恢复，以及 GUI/真实网络负载的资源采样。没有伪造长期运行结果。

## 发布前仍需绑定

正式 GitHub 仓库、域名、GitHub Releases / R2 发布路径以及正式离线保管的 Minisign 信任根尚未绑定。未配置的更新功能安全关闭。当前开发密钥只在忽略的 `.local/` 中，源码归档不得包含私钥、个人数据或工具缓存。

显式恢复上一已验证版本已实现，并覆盖签名、版本/平台/作用域、缓存预算、路径和损坏边界测试。首次没有旧包缓存时明确不可用。真实两版升级/回退及数据兼容降级仍需独立发布验收；没有自动故障回滚能力。
