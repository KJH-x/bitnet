# 安装维护与项目签名更新

维护入口统一为 `bitnet_runtime::maintenance::execute(scope, action, interactive)`；GUI 与 CLI 使用同一个实现。维护命令不接受自定义命令、脚本、路径、下载 URL 或密码。

## 发行前必须配置的信任信息

构建时设置以下环境变量；它们编入二进制，不读取用户运行时环境变量：

| 变量 | 用途 |
| --- | --- |
| `BITNET_RELEASE_PUBLIC_KEY` | Minisign 公钥的 base64 单行，或完整 `.pub` 文本 |
| `BITNET_UPDATE_FEED` | HTTPS manifest 的完整地址，例如自有域名的 `/releases/latest.json` |
| `BITNET_UPDATE_ALLOWED_ORIGINS` | 可选的逗号分隔 HTTPS origin；默认只允许 feed 自身 origin |

缺少 feed 或公钥时，桌面版可从固定的 GitHub Releases API 查询正式版本，并在发现新版时提供手动下载入口。GitHub 元数据仅用于提示。自动或手动启动安装器仍要求签名更新清单和公钥。关闭「允许检查新版本」可停止定时查询。Windows 离线服务安装同样需要公钥。

生产签名私钥独立保管。更换信任公钥需要发布包含新公钥的可信客户端。

使用按用量自动切换的开发版后，回退到 0.3.7 或更早的后台前，先在各自启用过的个人或系统后台选择「停用并隐藏」，在「停用自动切换？」弹窗中确认。若仅解锁入口，选择「隐藏入口」。旧客户端通过 IPC 可以读取兼容快照，旧后台直接读取配置文件时会拒绝 `traffic_switch` 字段。

历史回退说明（仅从 0.1.2 之前版本回退时）：先清除活动网关和已保存环境中的请求 IP 和哑终端注销选项。维护工具检测到不兼容配置时会停止回退。

建议 Pages 提供 canonical HTTPS manifest，R2 自定义域名提供无需重定向的包下载。更新器拒绝 HTTP、代理、URL 用户名/密码、fragment，以及所有 HTTP 重定向。GitHub Releases 可作为人工下载镜像；其会跳转的浏览器下载链接不能直接用作当前自动更新地址。公开 HTTPS 文件托管即可，无需在线业务服务。

## 固定维护命令

Windows 将服务运行和开机启动分别管理。停止服务保留当前开机启动设置。旧版本停用的服务在手动启动时恢复为按需启动，可另行启用开机启动。

```
bitnet-maint --scope system --action service-install --interactive
bitnet-maint --scope system --action service-start --interactive
bitnet-maint --scope system --action service-stop --interactive
bitnet-maint --scope system --action autostart-on --interactive
bitnet-maint --scope system --action autostart-off --interactive
bitnet-maint --scope system --action service-remove --interactive [--purge]
bitnet-maint --scope system --action repair --interactive
bitnet-maint --scope user --action check-update
bitnet-maint --scope user --action install-update --interactive
bitnet-maint --scope user --action rollback-update --interactive
bitnet-maint --scope user --action autostart-on
bitnet-maint --scope user --action autostart-off
bitnet-maint --scope user --action gui-autostart-on
bitnet-maint --scope user --action gui-autostart-off
```

`--interactive` 允许本次操作请求系统授权；不传时权限不足直接失败。`--elevated` 仅供授权后的固定 helper 使用，要求真实管理员身份。GUI 启动项与个人认证引擎启动项独立，系统服务不依赖 GUI 进程。命令输出 JSON，成功退出码为 0，需要重启为 3010，失败使用共享错误码。

Windows 每次系统维护分别请求 UAC，不创建可执行任意操作的常驻高权限端点。MSI 启动使用系统目录中的 `msiexec.exe`。Linux 使用固定 `/usr/bin/pkexec` 和 `/usr/libexec/bitnet/bitnet-maint`；macOS 使用固定 `/usr/bin/osascript` 授权调用 `/Library/PrivilegedHelperTools/top.nsapi.bitnet.maint`。AppleScript 内只包含固定 helper 路径、封闭动作名、scope 和可选 purge 标记，没有用户输入的脚本内容。Unix helper 与全部父目录必须 root 持有且不可被 group/other 写入。

Windows“停止后台”先禁用服务再停止，因此也阻止 SCM 已排队的故障恢复重启，并持续保持关闭；“启动后台”恢复自动启动再启动。只需暂停自动认证时使用认证页 Pause。停止后台、退出 GUI、暂停认证是三个不同操作。

## Windows 安装器交接

`BitNetSetup-*.exe` 只负责页面、文件释放与顺序编排，自身不做提权动作；需要写系统状态的操作全部经 `bitnet-maint` 的闭口动作执行：

```text
bitnet-maint --scope user --action setup-probe [--json|--line [--prepare-approval]]
bitnet-maint --scope user --action setup-msi-ready
bitnet-maint --scope user --action setup-install --mode user|service [--consent <探测修订>]
bitnet-maint --scope user --action setup-remove --mode user|service --consent <探测修订> --interactive
bitnet-maint --scope user --action setup-finish --mode user|service --desktop 0|1 --launch 0|1 --autostart 0|1 --start-service 0|1 [--upgrade]
```

- `setup-probe` 只读，不需要管理员：返回 `schema_version`、已装版本、组件清单、按角色识别的运行实例和服务状态。`--line` 给安装器单行 `key=value`，`--json` 给结构化结果。安装引导使用 `--line --prepare-approval`，在解包目录保存绑定确认摘要的进程清单。
- `setup-msi-ready` 打开 `Global\_MSIExecute` 并零等待检查，取得所有权后立即释放。空闲返回 0，占用返回 1618，检查失败单独报错。`msiserver` 的运行状态与 `msiexec.exe /V` 进程数均不参与判断。
- 交互模式在组件或升级确认后检查，占用时可重试或取消。交互和静默模式在解包前复查。维护工具在提权前、提权进程内和关闭客户端前复查。创建桌面快捷方式涉及 MSI，完成页选择该项时也会检查。
- `setup-install` 在需要管理员时以固定动作请求一次授权，完成后由发起桌面恢复图形前端；`--consent` 绑定确认清单，允许其中的进程自然退出，新增或重用的 PID 重新确认。设置 `BITNET_DATA_DIR` 或 `BITNET_SIMULATE_ONLY` 的模拟环境拒绝执行真实安装。
- `setup-finish` 处理快捷方式、开机自启、启动服务和打开界面。系统模式下开机自启写服务启动类型，个人模式下写当前用户的登录启动项。升级路径只接受快捷方式选项。
- 首装勾选打开界面时，完成动作成功后由发起进程执行一次 `bitnet-tray.exe --show`。UAC 工作进程只返回执行结果。若整个向导已提权，发起进程委托同一用户与会话的非提权 Explorer 启动托盘，委托期限 5 秒。找不到符合条件的桌面时提示手动启动。
- 安装器核对 GUI 管道服务端所属进程的文件、用户和会话，等待可见 GUI 回应 `PING`，期限 12 秒。启动失败与超时分别通过 `WARN:16` 和 `WARN:32` 提示，保留已完成的安装和首选项，退出码为 0。安装或完成动作本身的错误沿用失败路径。
- 安装模式来自 `/MODE=user|service` 或模式页；已有安装沿用当前模式。静默安装缺少 `/MODE` 时失败，`/MODE` 与已装模式不一致时拒绝继续。
- 安装器在替换文件前把旧配置按当前字段白名单规整，并保留原字节作为回退副本；目标引擎确认可用后才清理副本，回退恢复原字节。

### 桌面恢复与卸载

探测修订包含发起者 SID、桌面会话、产品和版本、服务注册与运行状态、引擎 PID 与已核实的客户端进程身份。提权保持原用户及会话。验签暂存后、关闭进程前复核清单。关闭交互程序时等待 5 秒，其他客户端等待 3 秒。超时后按进程创建时间、路径、角色、会话和用户重新核对。其他会话不复用本会话的退出管道。先关闭托盘，再关闭 GUI 与个人引擎；系统服务由 SCM 停止，并等待其进程退出。文件替换前复核进程清单。

交互升级成功后由发起桌面打开 GUI，系统部署明确连接系统后台。静默升级和失败恢复按原桌面状态恢复。区分个人引擎、仅托盘和可见窗口。个人安装经 UAC 成功后，普通权限的发起方从安装包复核签名和已注册的产品身份，写入当前用户的回退缓存。`WARN:64` 指示该副本写入失败，系统缓存仍可供管理员使用。

`Setup /uninstall` 单独运行，拒绝静默模式和混合参数。向导展示组件版本和进程，默认取消。`setup-remove` 接受固定模式和本次确认的修订，产品代码取自 Windows Installer 的 BitNet 产品族。个人与全局客户端同时注册时，改用各自的卸载入口。系统部署在同一次授权内先移除服务，再移除客户端。配套卸载在关闭进程前暂存与已安装服务精确匹配的已签 MSI。客户端移除失败时，维护工具核对注册状态，按需重装服务并恢复启动策略和运行状态。失败记录进入恢复日志。个人部署保留独立安装的系统后台。卸载成功后保留数据，跳过桌面恢复。

### Windows Installer 事务与日志

三个 MSI 的 Property 表都设置 [`MSIFASTINSTALL=1`](https://learn.microsoft.com/en-us/windows/win32/msi/msifastinstall)，保留 MSI 事务回滚。维护工具的 `/i` 和 `/x` 同步传入该属性。[`/fomus` 修复](https://learn.microsoft.com/en-us/windows/win32/msi/command-line-options) 从已缓存包读取属性。旧版本直接从 Windows 设置发起卸载或修复时，沿用旧包的行为。

[执行互斥量](https://learn.microsoft.com/en-us/windows/win32/msi/-msiexecute-mutex) 反映检查时刻。执行阶段返回 1618 时，跳过被拒绝步骤的包回退，按已执行步骤恢复。已停止的原后台单独恢复。其他 MSI 执行失败按可能写入处理。恢复成功后保留原始失败原因，恢复未完成时提示首个失败步骤并保留暂存目录。

每条由 `bitnet-maint` 启动的 MSI 命令单独写 `/L*v` 日志。文件名含毫秒时间戳、进程 ID、序号、组件与动作。提权任务写 `%ProgramData%\BitNetMaintenance\logs`，个人任务写 `%LOCALAPPDATA%\BitNet\maintenance\logs`。`recovery-<时间戳>-<进程号>.json` 记录触发错误、恢复结果、保留目录及各步骤结果。`setup-<时间戳>-<进程号>.jsonl` 记录安装阶段、服务状态、进程、版本和错误。普通维护的提权子进程用退出码高位 `0x4d53` 标识 MSI 失败，低 16 位保留错误码。Setup 单独区分预检拒绝、执行阶段 1618 和完成警告，错误文本仅用于显示。

### Windows Setup 中断恢复

GUI 与托盘的退出请求和安装事务共用一个 Tokio 运行时。进程退出并复核后，安装器检查个人设置，停止系统后台，再依次替换服务和客户端。相同产品的修复使用 `REINSTALL=ALL REINSTALLMODE=vamus`。维护工具按签名 MSI 的 `BitNetExecutableHashes` 属性逐项核对已安装 EXE 的文件名和 SHA-256。缺少该属性的旧包使用 `MsiFileHash`。两个 MSI 完成后恢复原服务启动类型，升级系统部署时启动服务，通过 SCM、IPC 版本、范围及账号库和历史库可读性检查。首装继续遵循完成页的启动选项。系统后台 MSI 独立于客户端提交。若只有后台已经升级，下次运行 Setup 会依照各自的 MSI 注册信息选择回退来源。

旧包按签名、UpgradeCode、ProductCode 和 ProductVersion 校验。跳过不匹配的候选后继续检查其他副本。修复同一产品时，允许复用本次已验签且身份完全匹配的 MSI。仅有不匹配的旧包时允许继续，缺少可信副本的已装组件在失败时保留现场，避免误走首次安装的卸载逻辑。完全缺少旧包且无同版本替代时仍在预检停止。新包验签或产品检查失败会中止安装。

中断记录与原配置一致时可接续原事务。重装、已切换版本或当前设置已变更时，先校验版本关系和当前配置，再将中断记录保存在 `.settings.setup-interrupted-<版本>-<SHA256>.json`。引擎自动清理覆盖已完成且账号库、历史库可读的设置备份。缺失或损坏的当前设置、版本冲突与备份损坏会阻止覆盖。

提权进程通过退出码传递完成警告，外层维护工具返回成功。NSIS 使用 `--nsis` 在完成页区分客户端、后台、回退受限和中断备份提示。含中文的错误消息按 UTF-16 码元编码为 ASCII 传递，规避本机代码页差异。

## Windows 离线服务安装链

Client MSI 将以下资源一起安装到当前用户的程序目录：

```
bitnet-maint.exe
packages/Service.msi
packages/Service.msi.minisig
```

Service MSI 的固定 UpgradeCode 为 `{7FBA8135-7341-4F91-A39E-615190032EA2}`。两个客户端包由同一份 `Client.wxs` 生成：per-user 的 `Client.msi` 用 `{81E2553E-095D-49AF-A95A-B0FD47A3E61E}`，per-machine 的 `ClientMachine.msi` 用 `{A15D7695-F2DE-4C62-B2C7-C7791F7A94EB}`，两者安装相同文件、各自独立 ProductCode。服务名为 `BitNet`。

流水线先构建已嵌入公钥的二进制和 Service MSI，再对最终 MSI 原始字节执行 Minisign 签名，最后把 MSI 和 `.minisig` 放进 Client MSI。服务包不包含自己的散列或签名，因此不存在自身散列循环。

安装入口先用编译公钥验证缓存 MSI，然后持有个人数据目录 `maintenance.handoff.lock` 的真实 OS 锁，通过已验证的个人 IPC 请求 Shutdown，并等待 `engine.lock` 释放，再请求 UAC。SDK 的 `maintenance_in_progress()` 检测活锁，防止 GUI 在授权期间重启个人引擎；残留的未锁文件不阻塞启动。Shutdown 保留校园认证会话。取消 UAC 或安装失败后，只有系统服务尚未注册时才恢复原个人引擎；已经注册但未运行的服务要求修复，避免两个控制器争抢全局互斥锁。

授权 helper 再次验签，将 MSI 与签名复制到系统 Known Folder 下 `BitNetMaintenance` 的受保护暂存目录，并重新验证暂存内容后才调用安装器。系统暂存目录只授予 SYSTEM 与 Administrators 完整权限，并核验已有目录所有者；拒绝 reparse point、符号链接、相对路径和路径穿越。每个暂存文件独占新建，有限额，并在安装完成后清理。ServiceInstall/Repair 在 MSI 成功后通过原生 ChangeServiceConfig2W 再次配置失败后重启策略（5/10/30 秒，86400 秒重置，包含非崩溃错误退出），避免仅依赖 Windows Installer failure-action 表。启动和停止动作等待服务状态确认；MSI 报告成功但服务未就绪不会被当作成功。

初次分发的 Setup/Client MSI 本身仍需要用户通过可信渠道取得，并在需要时使用独立可信的 Minisign 工具和单独核对的项目公钥验证。程序自带的公钥不能替代首次下载的信任来源。Windows SmartScreen 与 macOS Gatekeeper 的系统信誉/允许步骤不由项目签名取代。

## Windows IPv6 操作

网卡操作使用 `bitnet-maint --scope system --action <动作> --interface <GUID@index> --interactive`。调用者须传入当前 Windows 网卡的 GUID 和非零索引。批处理使用明确的动作，按接口分别确认。

| 动作 | 执行语义 |
| --- | --- |
| `ipv6-renew-dhcp` | 仅向确认有 DHCPv6 来源或具备相应配置的目标执行定向 `ipconfig /renew6`。绑定保持开启 |
| `ipv6-refresh-slaac` | 针对 SLAAC 重新初始化 IPv6 绑定，触发路由发现。连接短暂中断 |
| `ipv6-reset` | 显式关闭并重新开启目标 IPv6 绑定，适用于重取地址和路由 |
| `ipv6-enable`、`ipv6-disable` | 更改目标绑定，结果持续到再次更改 |
| `ipv6-restart-adapter` | 重启网卡，同时影响所有协议 |

v0.3.7 的 `ipv6-renew` 已移除，调用脚本须根据地址来源选择动作。助手成功表示命令已执行，公网连通性由后续探测确认。系统级 DNS 缓存清理和协议栈重置另行确认。

## Linux 与 macOS 系统维护

Linux 系统服务使用 `bitnet.service`。维护工具检查 `FragmentPath`、可信模板和已安装的凭据助手，再通过系统目录中的 `systemctl` 执行动作。重新安装或修复可从 `/usr/lib/bitnet/templates/bitnet.service` 恢复活动 unit，兼容 `/lib` 与 `/usr/lib` 的系统包布局。DEB 升级保留原运行和开机启动状态。旧版服务的开发 DEB 带 `~legacy1` 修订，沿用主密钥与加密账号库。[系统凭据交付与就绪条件](CREDENTIAL-DELIVERY.md)

macOS 首次从 DMG 复制 App、系统 helper 尚不存在时，GUI 只允许从自身固定 `Contents/Resources/packages/Service.pkg` 读取包，使用编译公钥验证相邻 `.minisig` 后打开系统 Installer。此时结果为 `installer_opened:true, installation_confirmed:false`；用户必须在系统安装器完成授权与安装，再刷新服务状态。打开安装器不代表安装成功，也不作为后续特权动作的授权。已有 helper 时，每次操作仍通过固定 helper 独立请求授权并重新验证在线更新内容。

macOS 使用以下 root 持有的模板，ServiceInstall/Repair 恢复两份 LaunchDaemon plist：

```
/Library/PrivilegedHelperTools/BitNetTemplates/top.nsapi.bitnet.plist
/Library/PrivilegedHelperTools/BitNetTemplates/top.nsapi.bitnet.keychain.plist
```

运行配置位于 `/Library/LaunchDaemons/`；worker 标签 `top.nsapi.bitnet`，按需凭据 broker 标签 `top.nsapi.bitnet.keychain`。先注册 broker socket，再启动 worker。停止 worker 使用 bootout，防止 KeepAlive 立即重启；下次 Start 重新 bootstrap。Remove 卸载两项 job 并移除运行 plist，保留 root 模板、维护 helper 和主密钥以便重装。系统命令失败时返回错误，不把无法查询状态解释为成功。原生 macOS 安装/授权/停止及 Intel/Apple Silicon 运行验证需要在对应系统上完成。

Linux/macOS 在线更新的 DEB/PKG 是系统安装，即使由个人 GUI 发起也必须管理员授权，并使用 root 暂存目录。保留数据是默认行为；`--purge` 只清除固定系统应用数据目录。平台凭据主密钥的生命周期由平台安全存储实现管理。

Linux Full 沿用 v1 签名清单。已安装 GUI 时，验证、安装和回退使用同版本、同架构的 core/gui DEB；只装 core 的机器维持单包更新。Lite 提供发行页入口。Legacy 系统 DEB 使用人工安装和回退，独立的签名更新渠道待兼容验证。

历史发行渠道记录：GitHub 的 `v0.3.7`、`v0.2.9` 与 `0.2.8` 采用 Pre-release 渠道，供手动下载；当前发布渠道以 `scripts/release_page.py` 与[发布页验收](RELEASE.md#github-发布页验收)为准。稳定通道由独立的 v1 签名清单控制。

## 签名 manifest 契约

`latest.json` 的原始 UTF-8 字节按编译公钥类型验签。SLH-DSA 公钥使用 `latest.json.minisig2`，旧 Ed25519 公钥使用 `latest.json.minisig`。签名采用 Minisign 的预哈希模式。示例大小与散列须替换为最终分发文件的真实值。

```json
{
  "schema_version": 1,
  "api_version": 1,
  "version": "0.2.0",
  "assets": [
    {
      "platform": "windows",
      "arch": "x86_64",
      "kind": "client-msi",
      "filename": "Client.msi",
      "bytes": 123456,
      "sha256": "<64 hexadecimal characters>",
      "urls": ["https://downloads.example.test/0.2.0/Client.msi"]
    }
  ]
}
```

支持 platform `windows/linux/macos`、arch `x86/x86_64/aarch64`（macOS 不支持 x86）。Windows 按 scope 选择 `client-msi` 或 `service-msi`；Linux 系统更新选择 `core-deb`；个人 GUI 更新同时选择 `core-deb` 和 `gui-deb`，完成两个包的下载和复验后一次调用 dpkg 安装，保证同版依赖可共同配置；macOS 按 scope 选择 `client-pkg` 或 `service-pkg`，拒绝混合包自动更新；Full.pkg 仅供人工完整安装。对应扩展名必须为 `.msi/.deb/.pkg`。每个 `(platform, arch, kind)` 唯一，未知字段、未知 schema/API 版本、重复条目、非法文件名和不匹配平台格式都会拒绝。每个 asset 可指定 1–3 个可信 origin 上的镜像。任何包都必须有签名保护的字节长度和 SHA-256。

流水线签名示例（私钥路径仅示意）：

```
minisign -S -s <private-key-file> -m Service.msi -x Service.msi.minisig
minisign -S -s <private-key-file> -m latest.json -x latest.json.minisig2
```

验证顺序为：HTTPS 获取有限大小元数据 → 验证 manifest 原始字节签名及 trusted comment → 严格解析 schema → 校验稳定 SemVer 必须高于当前编译版本 → 选择平台包 → 流式下载并核验字节数与 SHA-256 → 重新打开受保护暂存文件核验 → 固定系统安装器。较旧、相同版本与预发布版本不能经更新入口替换当前版本；无更新时明确返回没有更新的稳定版本。当前没有独立的“历史上见过的最高 feed 版本”记录，防降级以已安装运行版本为界；它不保证服务器提供的是历史最新 release。

manifest 上限 256 KiB、签名 8 KiB、包 512 MiB、下载限速 6 MiB/s；元数据请求超时 20 秒，包请求 300 秒。失败不执行安装器，不报告安装成功。测试使用项目内合成包、测试密钥和暂存目录，不运行 UAC、真实安装器、宿主启动项或校园认证。

## 单文件版更新

开发分支的 [Windows 便捷模式](../INSTALL.md#windows-便捷模式)采用 `DesktopUpdatePath::ReleaseDownloads`。GUI 和常驻托盘即使读到已启用自动安装的共享设置，也只检查并提示版本。更新页提供检查和复制下载地址，用户校验并替换单文件 EXE。保存和导入其他设置时保留完整客户端的启动、隐藏和自动安装偏好。下文的签名安装策略适用于具备安装条件的客户端。

## GUI 自动检查策略

`runtime::update_policy` 由个人 GUI 的现有定时器驱动。启动延迟 30 秒，成功后间隔 24 小时，失败后退避 1 小时；任务运行中不会重复派发。签名网络检查作为独立异步 GUI 任务运行，不进入认证循环或 Status 处理。关闭 `check_updates` 不派发检查；缺少编译 feed/key 时直接返回 `Unconfigured`，没有网络或安装器操作。已验证的相同/较旧 manifest 在被动检查中返回 `NoUpdate`；真正安装入口始终要求更高的稳定版本。

`auto_update` 只允许 Windows 当前个人模式、且系统服务尚未注册时，启动独立的 `bitnet-maint --scope user --action install-update`，不带交互提权参数。独立 updater 重新下载并验证签名和包，并使用当前用户 MSI 安装。返回 `InstallerStarted` 只表示独立进程已启动，不表示安装完成。系统服务模式无论设置如何都只提示有新版本，必须由用户主动点击更新并单次授权。Linux/macOS 的 DEB/PKG 更新影响系统，因此自动检查也只提示，等待用户主动授权安装。

## 显式恢复上一已验证版本

`RollbackUpdate` 只从本机已保留的前版缓存恢复，不联网寻找旧版本，不自动触发故障回滚。User/System 使用不同缓存索引，按照各自签名资产集合恢复；不能通过选择 User 作用域绕过系统包授权。System 每次单独请求授权，Linux/macOS 的 User 包安装也影响系统并要求授权。

成功更新后缓存清单的原始字节、签名和实际使用的安装包。下次升级把与当前运行版本完全匹配的 active 版本记为 previous。回退要求上一代缓存完整、验签通过且与当前版本关系匹配。

每个作用域最多 active/previous 两个版本；同一维护暂存根下所有作用域的 manifest、签名和资产合计预算为 1 GiB。达到预算不保存新版本，并在安装结果中说明；有条件时保留原 active 作为可恢复前版。失效和多余 generation 只在验证固定缓存根、父子关系及无链接后清理，其他作用域的缓存不被静默驱逐。缓存写入失败不会把已完成的安装误报失败，但结果明确说明回退可能不可用。

回退必须重新验证完整 manifest 签名、相同 API/schema、稳定版本确实低于当前版本、当前平台/架构/作用域、每个安装包字节数及 SHA-256。将包复制到新的受保护暂存目录，再次验证签名元数据和暂存包后才调用固定系统安装器。不会接受任意路径、远程 URL、跨 schema/API 或未签名 fallback。

Windows MSI 默认仍拒绝较旧产品：安装表检测已安装高版本，仅显式回退计划传入固定 `BITNET_ALLOW_DOWNGRADE=1` 时放行。普通更新、安装和修复不传此属性，普通更新仍严格要求更高稳定版本，并拒绝预发布及 build metadata。macOS PKG、Linux DEB 回退沿用平台安装器，Linux GUI+core 在同一次 dpkg 调用中安装；这些平台事务不承诺整个软件数据或系统的原子恢复。回退不迁移账户、密码或历史数据，未来数据格式变更需要另行声明兼容性。

回退继续使用当前构建中的公钥及来源许可配置。发布者变更公钥、来源域名或 API/schema 时，需要明确考虑历史缓存兼容性；不会因为缓存曾经被接受过就跳过当前信任验证。

## 历史验证记录（2026-10-27，非当前门禁）

以下为 2026-10-27 时点的本地验证快照，测试数字、命令名与文件状态均为当时记录，不代表当前 HEAD 或工作区；当前验证结果见[实现与验收状态](STATUS.md)。

| 环境 | 维护/签名/缓存/HTTP loopback | 更新策略 | bitnet-maint 参数 | Clippy |
| --- | --- | --- | --- | --- |
| Windows x86_64 MSVC | 26 通过 | 4 通过 | 1 通过 | runtime `--all-targets --no-deps -- -D warnings` 通过 |
| Ubuntu 24.04 / WSL x86_64 | 25 通过 | 4 通过 | 1 通过 | 同上，通过 |

Windows 多的一项验证只有显式回退计划携带 MSI downgrade 属性。测试还覆盖真正的文件锁交接、SCM pending 状态不能当作已停止、缓存中断临时文件和孤儿 generation 清理、跨作用域总预算、完整签名的错误 API/schema、正确签名与包内容篡改、重定向和长度/hash 异常。所有包都是合成文本，所有暂存资源位于项目 target 内。

未执行宿主服务安装/停止/卸载、启动项修改、UAC/Polkit/Installer 授权、真实软件更新/回退或校园登录/注销。macOS 的原生编译、系统授权、安装与 Intel/Apple Silicon 运行仍需对应系统验收；当前测试覆盖其纯启动计划、错误分类、固定 bundle 包路径和跨平台 manifest 选择，不能替代原生验证。公钥/feed 的正式绑定和真实两版本升级/回退也需要发行环境验收。
