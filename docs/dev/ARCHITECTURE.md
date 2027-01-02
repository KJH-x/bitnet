# 架构与安全边界

## 进程与统一接口

`bitnet-core` 定义 Command/Reply/Snapshot、配置、错误与退避策略，不能依赖 GUI 或操作系统。`bitnet-gateway` 提供单次有界 SRUN 操作。`bitnet-platform` 提供系统网络、路径、凭据和服务宿主。`bitnet-runtime` 持有唯一状态机、历史和本地 IPC；GUI 与 CLI 仅调用该接口，安装维护通过统一 maintenance API。`bitnet-desktop` 承载窗口进程之外的桌面生命周期：独立托盘进程、进程激活/单实例、重启与原生通知。

用户模式和系统模式共用引擎。系统服务运行时客户端连接系统后台，明确停止或移除后切换到个人后台。服务状态未确定时保留原范围。共享后台允许本机用户管理账户、连接和自动认证，管理员可控制服务程序、认证目标与更新信任根。桌面启动与后台启动分别配置。

一个引擎串行处理认证和配置命令；状态读取使用发布的快照，避免被正在进行的 HTTP 请求阻塞。网络变化取消旧网络请求；每次绑定使用最新接口标识、IfIndex 和源 IPv4。查询出错不会被转换为未登录，已有其他账户在线不会自动被替换。登录和注销操作均复核真实状态。

```mermaid
flowchart LR
  TRAY[bitnet-tray 托盘进程] --> GUI
  GUI[Iced 桌面界面] --> SDK[统一客户端 SDK]
  CLI[命令行] --> SDK
  SDK --> IPC[仅本机 IPC / 身份校验]
  IPC --> E[唯一认证状态机]
  E --> G[SRUN 协议 / 源接口绑定]
  E --> V[系统凭据保护]
  E --> H[历史 / 日志 / 统计]
  OS[原生网络事件 / 周期兜底] --> E
  GUI --> M[按需维护工具]
  CLI --> M
  M --> P[验签 / 安装器 / 系统授权]
```

Iced 使用 Vello CPU 光栅化软件渲染（`iced_renderer` 由仓库内 `crates/bitnet-gui/vendor/iced_renderer` 以 Cargo patch 替换），关闭 wgpu，不依赖浏览器或 WebView。引擎使用单线程异步运行时，状态与外网健康分别检查；GUI 每两秒读取本地快照。前端状态查询直接读取已发布的快照。历史查询在校验调用方及作用域后使用独立的 SQLite 只读连接，连接不可用时回到引擎队列。分页读取每批最多 40 条，以最早事件 ID 为下一批游标。后台单次响应、IPC 帧、等待队列、网络超时、日志、历史条数和下载均有上限。

### 桌面进程与窗口

`bitnet-tray` 管理菜单和 GUI 子进程。双击切换目标可见状态，菜单「打开」恢复或聚焦窗口。关闭窗口和顶层 Esc 请求隐藏，保存完成后销毁 GUI 进程。托盘和独立引擎继续运行。`--silent` 与 `--hidden` 均表示隐藏启动。没有托盘宿主的平台保留普通窗口。

几何捕获和最小化查询各有 300 ms 期限。窗口标识与退出序号用于丢弃迟到回调。等待保存或取消导出超时后恢复窗口，保留草稿。最终退出时启用独立线程看门狗。Windows 的 SCM 查询、管道打开与身份校验在有容量上限的工作线程执行，客户端逐次核对管道服务端身份。

托盘对一次启动最多等待 3 秒，失败后最多重试一次。Windows 失联回收以托盘持有的原始子进程句柄、创建时间和激活端点归属为依据。窗口有未保存输入时保护编辑。手动启动的外部实例由其自身管理。生命周期日志位于个人日志目录的 `gui-lifecycle.log` 和 `tray-lifecycle.log`，只记录状态、标识符和耗时。

进程数据目录锁避免同一实例重复启动。主动认证还按标准化网关 origin 与源 IPv4 组合争用本机认证域锁：Windows 使用显式跨用户权限的命名 mutex；Linux 使用内核 abstract AF_UNIX 地址占用，跨越 PrivateTmp；macOS 使用持有的 flock 文件，拒绝链接并核对 inode，释放时不删除。不同用户不会因个人数据目录不同而绕过同域排他。macOS 锁文件所有者恶意删除自身文件属于同身份恶意程序边界，真实跨用户测试尚未完成。

### 浏览器自动检查

**状态：开发分支（2026-12-30），未打包、未发版；当前行为描述以本节为准。**

浏览器检查在 GUI 所属用户会话执行。客户端在窗口就绪、后台连接尝试结束后启动首次检查，后续通过已有的两秒定时消息按健康检测间隔调度。单个 GUI 使用单个常驻 worker 与 `AtomicBool` busy 状态，不会并发扫描；15 秒超时清除旧计数与报告，进入 `BrowserDetectionScan::Slow`，界面显示「检测耗时较长，仍在后台进行」，迟到结果丢弃，失败后 30 秒重试。系统后台、托盘和认证状态机各自独立运行。浏览器计数独立于三项网络连通性统计。

每用户私有文件 `desktop/browser-counts.json` 仅存检查时间与两个计数，且只在 UI 确认真实会话、窗口仍可见且就绪、仍处于 `Reading` 且采集完整成功后由 UI 异步提交落盘；模拟会话、退出、超时与失败不写入。重新打开时，近期读数可在首次检查期间显示。浏览器名称、档案、代理、策略和安全 DNS 详情的生命周期限于当前界面进程。

### Windows IPv6 地址来源与接口资格

**状态：策略来源统一与混合来源交互属于 2026-12-30 开发分支改动（未发版）；地址来源与接口资格、既有维护入口已包含在开发分支 基线 `019a433`，v0.3.7 已发布基线不含本次策略统一。**

平台按接口 LUID 匹配启用协议族的活动默认路由，结合链路、媒体、绑定和主机地址生成 `Ipv6MaintenanceRole`。物理接口可凭有效的主机地址或默认路由获得资格。Hyper-V 主机接口要求默认路由。认证选路、网卡别名和维护资格分别判断。

网卡快照在阻塞线程池中刷新接口策略，查询期间只串行化写入者。路由选择和连接采样直接读取缓存，超过 30 秒的策略按未知处理。维护预检强制刷新。

核心模型 `Ipv6UpdatePolicy::evaluate` 依据全局单播地址的前后缀来源、DAD 状态、有效寿命与来自 `Get-NetIPInterface` / `MSFT_NetIPInterface` 的接口策略（`Dhcp`、`ManagedAddressConfiguration`、`RouterDiscovery`，按需查询并带可信标记）同时输出管理页可用动作和诊断单一建议动作。有效的 Deprecated 地址保留来源；仅 Preferred/Deprecated 且 `valid_lifetime > 0` 的公网 IPv6 计入存在全局地址，只有 Invalid/过期地址时按接口标志回退。策略未知时界面只读待刷新。诊断与提权助手共用 `ipv6_eligibility.ps1`，GUI/TUI/后端维护预检使用同一纯函数。助手以 GUID 和接口索引确认目标，在互斥锁内复读配置，失配时停止操作。详见[维护动作](UPDATES.md#windows-ipv6-操作)。

## 网络与凭据

网关默认 `http://10.0.0.55`。协议层兼容 SRUN JSONP，不执行 JSONP 脚本，不自行实现 HTTP。认证只向明确配置的网关发送，禁止认证重定向和隐式代理；单操作总 deadline 和响应上限防止挂起或无限内存增长。源接口绑定失败不退回默认路由。

自动认证额外要求用户确认当前网络。确认指纹由认证目标、接口、SSID、网关与源 IPv4 的 /24 网段组成，发生变化后重新确认。未知网络默认只查询。使用已保存凭据时，用户须授权本次登录。使用临时凭据时，提交「单次登录」即授权在当前网络登录一次。两种授权都只作用于本次请求。导入设置不能添加信任、清除手动暂停或清除密码拒绝标记。HTTP 网关没有加密身份认证，指纹是操作许可与误连接保护，不能防御能够完整仿冒局域网的攻击者。

可保存多个认证环境（网关、网卡、账户选择和规则），明确选择后生效。选择新认证目标不清除手动暂停；共享后台更改目标仍需管理员权限。网络规则按优先级解析，同优先级忽略规则优先，账户冲突时停止自动选择。

稳定在线时，认证查询间隔按 10、20、40 秒逐步增至用户上限；错误走独立的指数退避。网络事件与睡眠后时间间隔异常触发快速复查。外网 HTTP、DNS 和 IPv6 分开检测。任一 HTTP 目标满足匹配规则即通过。存在有效目标且全部未通过时，认证会话保持在线，30 秒内复测。`health_degraded` 保存逐站序号、期望类型、状态码、匹配结果、耗时、DNS 摘要及 IPv6 状态。自定义 URL、响应正文与地址列表不写入该事件。持续在线统计只累计连续成功观测的区间，不把网关不可达时段当成已确认在线，不替代校方计费数据。

Windows 使用当前身份 DPAPI，系统服务使用 `NT SERVICE\BitNet`。Linux 系统服务用 AES-256-GCM 加密账号库。主密钥由 systemd 原生交付，旧版 systemd 由特权助手暂存至服务运行时目录。Linux 个人模式使用 Secret Service，缺失或锁定时返回凭据不可用。macOS 使用 Keychain，隔离系统与个人凭据。[Linux 凭据交付与就绪条件](CREDENTIAL-DELIVERY.md)

所有保存的密码只允许覆盖，不提供 GetPassword、通用解密或携带凭据的任意 HTTP 代理。Secret 的 Debug 永远脱敏；日志、诊断和 IPC 返回模型不包含密码、完整认证 URL、challenge 或 SRUN info。密码仅在加密存储和必要的请求期间使用。

用户身份的凭据保护不能阻止同一身份下的恶意程序。拥有完整管理员/root 权限、复制整个系统和密钥、绕过磁盘启动解锁不在保护目标内。

## 本地通信与磁盘

一次性登录由 `LoginOnce` 接收当前网络指纹及临时凭据。开发分支的 GUI 直接提交，客户端和引擎分别复核网络绑定。引擎确认网关报告当前会话离线，要求本次提交成功且复查到目标账号在线。账户库、选中账户和自动认证设置保持原值。

开发分支的后台通过 `logout_and_delete_account` 声明支持联动操作。GUI 将账号 ID、用户名、网络指纹、后台范围和设置修订号随一条 `LogoutAndDeleteAccount` 命令提交。引擎校验请求权限、范围、修订号和保存的账号，复核网络绑定并查询网关的实际在线身份。匹配后先持久暂停自动认证，再登出该会话。只有网络绑定保持一致且网关确认离线后，才删除保存的账号和凭据。登出失败或离线状态待确认时保留账号，已执行的暂停仍然生效。单独删除继续使用 `AccountDelete`。

门户发现优先访问配置网关。默认北理工网关未提供可识别的入口时，在同一接口绑定上向校站发送一次无凭据的探测，仅接受返回到配置网关的跳转。管理员可在网关配置设置请求 IPv4，值须匹配该会话观测 IP 或绑定接口地址。可选的哑终端注销限定同一会话的账号和网关观测地址，执行后复查离线。

Windows Named Pipe 拒绝远程连接、首实例占用、显式 DACL；普通客户端权限不包含创建服务端管道实例的位。发送秘密前核对系统服务 PID，用户模式核对服务端身份。调用者权限来自操作系统令牌，不相信消息中的用户名或 PID。

Unix 本地 socket 通过内核 peer credentials 验证身份；系统控制目录不可由普通用户写入。Linux 客户端核对服务进程的系统 cgroup。macOS 最终系统信任与 Keychain broker 的身份由原生签名要求约束；相关真实平台验收见 STATUS。

配置采用 schema version、revision 和原子替换；旧 revision 写入被拒绝。账户密文与非敏感配置分开。SQLite 仅保存事件和统计，保留期限与总条数有上限。升级、卸载保留数据时不得重新生成机器密钥或改服务身份。

Windows 安装器跨版本升级前，由 `persistence::setup_settings` 在持有作用域引擎锁的前提下按当前字段白名单规整配置：保留有效字段、丢弃已删除字段与未知键，写回前校验 schema version；回退副本留在受保护的配置目录，目标引擎确认网络订阅、凭据与 IPC 可用后才清理。回退路径恢复原字节。安装中断后，重试依据每个产品的 MSI 注册版本选择回退来源。待恢复的设置与当前设置分开保留，详见[中断恢复](UPDATES.md#windows-setup-中断恢复)。

结构日志包含级别、状态、脱敏网络指纹、重试次数和下次时间；保留期限与 5 MiB × 5 文件双重限额生效。系统模式尝试写 Windows Application Event Log，Unix 由服务管理器收集输出；持久文件与 SQLite 为主要诊断证据。数据库升级仅追加非敏感字段。

## 发布原则

Windows 个人模式默认以当前用户权限安装。系统后台安装和升级按操作请求授权。NSIS Setup 内嵌三个 MSI，按模式选择。`Client.msi` 面向当前用户，`ClientMachine.msi` 以 `Scope=perMachine` 构建同一份客户端源文件，`Service.msi` 安装系统后台。各 MSI 管理自己的文件和服务注册。

Setup 用固定的 `bitnet-maint` 动作执行检查、安装和收尾，包括 `setup-probe`、`setup-msi-ready`、`setup-install`、`setup-finish` 和 `setup-remove`。提权由维护工具按操作请求。动作和参数均使用白名单，文件路径、下载地址与命令由维护工具确定。首装时打开客户端由向导发起方负责。托盘在用户桌面中运行，GUI 在窗口就绪且可见时响应探测。提权与启动结果的处理见[安装维护](UPDATES.md)。

更新需要可信项目签名和完整性验证。更新源离线时，认证继续独立运行。维护者在发布前绑定签名根、发布地址和 macOS 项目身份，缺少必要配置时更新返回失败。

## 关键接口契约

权威模型为 `crates/bitnet-core/src/lib.rs`；改动该文件时必须同步本节。

### 网关 crate

- `GatewayClient::new(GatewayConfig) -> Result<Self, GatewayError>`
- `async status(&self, Option<&NetworkBinding>) -> Result<GatewaySession, GatewayError>`
- `async login(&self, username: &str, password: &str, Option<&NetworkBinding>) -> Result<GatewaySession, GatewayError>`
- `async logout(&self, username: &str, Option<&NetworkBinding>) -> Result<GatewaySession, GatewayError>`
- `GatewayError` 经 `into_app_error()` 映射为 `AppError`；不得暴露请求 URL 或认证材料。仅字面 loopback 夹具允许不绑定接口，其余认证必须绑定；服务模式下端点自定义由管理员控制。
- `GatewaySession.bytes_used` 对应网关 `sum_bytes`（字节），`online_seconds` 对应 `sum_seconds`（秒），`balance` 直接保留 `user_balance` 不缩放。这些是网关计费累计值，不是本次连接的测量值；周期由网关定义，不得推断为月度或连续会话时长。本地观测在线统计是独立数据。

### 平台 crate

- `paths(scope: Scope) -> Result<AppPaths, AppError>`；`AppPaths { data_dir, config_file, credentials_file, history_file, log_dir }`
- `CredentialStore::open(scope, data_dir) -> Result<Self, AppError>`；`load() -> Result<Vec<AccountSecret>, AppError>`；`save(&[AccountSecret]) -> Result<(), AppError>`
- `network::interfaces() -> Result<Vec<NetworkInterface>, AppError>`；网络变化通知宜用 channel 或单调 generation，轮询为显式兜底
- Windows 服务接收停止或关机控制后，以 `watch` 保留停止信号。引擎主循环与只读网络请求可即时唤醒，已在执行的登录、凭据和配置写入按原流程完成。引擎关闭 IPC、网卡监听和存储后，Windows 服务在已接到停止信号时对 Tokio 剩余工作使用 500 ms 的销毁等待上限。该上限仅覆盖运行时销毁阶段。
- `%ProgramData%\BitNet\logs\engine.jsonl` 中的 `service_timing` 记录 `runtime_enter`、`loop_exit`、`cancel_requested`、`online_closed`、`stop_event_written`、`ipc_closed`、`network_watch_dropped`、`engine_dropped`、`runtime_drop_begin`、`runtime_drop_end` 和 `dispatcher_returned`。`since_stop_ms` 从控制处理函数收到请求起算，`stop_report_ms` 记录上报停止前的耗时。`thread_cpu_us` 为线程累计 CPU 时间，取同一 PID、TID 的差值。`dispatcher_returned` 在报告停止后写入，进程提前结束时可能缺失。文件写入失败时尝试写入 Windows 应用程序事件日志。
- `service::status() -> ServiceStatus`；`is_admin() -> bool`；`run(callback)`：平台守护回调不得记录或持久化明文凭据；测试期间绝不安装或启动宿主服务

### 运行时 SDK（GUI/CLI）

- `bitnet_runtime::client::Client::new(scope: Scope) -> Self`
- `async command(&self, Command) -> Result<ReplyData, AppError>`
- `async status(&self) -> Result<Snapshot, AppError>`
- `async ensure_running(&self) -> Result<(), AppError>`：可拉起用户引擎；**系统服务已安装但不可用时绝不回退用户引擎**
- `Client` 是 `Clone + Send + Sync`；UI 可用 `iced::Task::perform`；发送秘密前校验服务端身份
- 引擎串行化所有命令变更；GUI/CLI 以命令结果为准再刷新快照；保持 API v1 兼容并显式标注不支持的操作
