# 构建、签名与分发

仅在明确要求时打包。每轮从上次实际打包的版本提升一次。重大变动或重构、用户指定或用户同意建议时可调整版本策略。当前源码版本为 0.3.7；开发分支包含 2026-12-30 的改动，未重新打包，最新状态见[实现与验收状态](STATUS.md)。平台、包型和验收覆盖见 [平台对照](PLATFORM-PARITY.md)。

输出目录形如 `dist/BitNet-0.3.7-windows-x64`，安装文件也带版本号。工作区版本允许预发布后缀。MSI 的 `ProductVersion` 取数字版本，ProductCode 使用完整版本派生。Windows 打包脚本使用 pwsh 7。

当前工作区尚无本轮打包产物。历史上 0.3.7 Windows x64 开发包（对应 `398ea2c` 工作树）曾包含 Setup、便携 EXE、ZIP、个人客户端 MSI、全机客户端 MSI 和服务 MSI，六个文件的 Minisign 签名及 `SHA256SUMS` 校验通过，源码指纹和构建参数见输出目录的 `build-source.json` 与 `build-info.json`；该记录属于历史证据，详见文末「历史构建与验证证据」。

`bitnet-tray` 随客户端与便携包分发。Windows 放在 GUI 同级目录，macOS 放在 `BitNet.app/Contents/MacOS`，Linux 放在 GUI 软件包、RPM 和便携载荷中。独立托盘负责唤出 GUI，认证引擎保留自己的服务和生命周期。

| 工作流 | 用途 |
| --- | --- |
| Build and check | 分支推送和 PR 执行合同检查和编译测试。Windows x64、WoW64 x86 与原生 ARM64 分开运行。Linux Lite i386 同时检查 Debian 12/glibc 2.36 和 Ubuntu 18.04/glibc 2.27。 |
| Development packages | 手动选择平台、架构与 Profile，用开发密钥生成 Actions artifacts。勾选 `canary` 可测试 Windows 2025、macOS 26 Intel/ARM。选择 `verify_release_payloads` 可从分支执行生产载荷打包，检查 Linux 完整包和 macOS 内嵌服务 PKG。该模式使用公开信任根，产物留在 Actions。 |
| Publish signed BitNet release | 标签出自 `main` 的提交，采用 `v<版本>`。预发布渠道由 [PRERELEASES](../../scripts/release_page.py) 指定，含历史裸标签 `0.2.8`、`v0.2.9` 和 `v0.3.7`。发布矩阵为 Windows 3、macOS 2 和 Linux Full 2，合计 38 个用户分发文件。Linux 另有 3 个 Lite 和 3 个 Legacy 候选，各自验证后晋升。 |

单个 Linux 候选完成验证后，将其目标 ID 加入 `scripts/release_targets.py` 中的 `APPROVED_LINUX_CANDIDATES`，同时更新矩阵测试。i386 需要两个 glibc 运行环境的记录。Legacy 还需在声明支持的 systemd 版本实测安装、升级和回退。

Legacy 内部 Debian 版本使用 `<版本>~legacy1`，使 dpkg 按前一稳定版、Legacy、同号 Full 的顺序升级。发布文件名使用 `<版本>-legacy1`，沿用 GitHub 资产命名和下载校验约束。打包脚本与发布矩阵共用文件名生成逻辑。[Debian 版本排序](https://www.debian.org/doc/debian-policy/ch-controlfields.html#version) · [GitHub 资产命名](https://docs.github.com/en/rest/releases/assets#upload-a-release-asset)

构建、开发包及生产包工作流恢复同一套 Cargo 源码下载缓存。只有 `main` 推送的检查任务保存缓存。签名及发布任务独立运行。[GitHub 缓存作用域](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#restrictions-for-accessing-a-cache)

各平台产物均写 `build-info.json`：记录版本、架构、渲染后端（固定 `vello-cpu`）、是否包含 iced-mcp 桥接（`mcp_bridge_included`，桥接默认不监听，需显式 `--iced-mcp` 配合模拟模式、独立数据目录与令牌）以及源码指纹。Linux 与 macOS 脚本至少写 `version`/`arch`/`renderer`/`source_sha256`；Windows 另含 `development`、`public_key`、`wix_source`、`static_crt_imports_checked` 与 `installation_tested`。

## GitHub 发布页验收

正式版与预发布版都执行以下检查。**在推送标签、手动触发或重跑发布流程前，先核对目标提交的发布脚本、公开文件清单和中文正文。** 工作流会自动公开草稿，任一项不符就暂停触发。已有草稿保持未公开，修正并复核后再发布。

### 兼容性说明

**v0.3.7 之后首次公开发布（含预发布）必须在下载表后明确说明以下政策。** 将提示写入对应的 `.github/releases/v<版本>.md`，在标签推送前、草稿阶段和公开后分别核对。

> **升级前请留意**　BitNet 优先满足当前使用需求。后续版本可能调整操作入口、命令名称和数据格式，不承诺兼容旧版或自动迁移旧数据。升级前请备份需要保留的配置和记录。根据版本变化，你可能需要重新添加账号、配置规则或更新脚本。

每次发布在「升级与已知限制」中列出受影响的平台、版本、旧入口与当前做法、可沿用的数据、需要重设的内容和操作步骤。对缺少验证的项目直接注明验证范围。

跨越 v0.3.7 的发布说明须在下载表下写明兼容政策、数据和备份要求，在升级段写明 `bitctl` → `bitnet-cli`、`bitengine` → `bitnet-engine`、`bitmaint` → `bitnet-maint`。示例及启动项处理见[程序名称与脚本](../INSTALL.md#程序名称与脚本)。[发布页检查](../../scripts/release_page.py)核对上述关键词。人工复核命令对应关系、隐藏窗口时的保存提示和便捷模式的管理范围。发布说明写明浏览器检查在 GUI 打开时自动执行，列出本地计数缓存范围。发布说明列出 [IPv6 维护脚本](UPDATES.md#windows-ipv6-操作)中 `ipv6-renew` 的替换方式，说明 SLAAC 刷新会短时中断 IPv6。

### 下载与版本说明

先读上一公开版本的发布页，核对两个公开标签之间的完整改动，覆盖中间开发版本。参考 [v0.2.9 的下载表](https://github.com/KJH-x/bitnet/releases/tag/v0.2.9)。正文使用中文，按下列顺序组织。

1. **下载**。首屏说明版本渠道和常用架构的选法。表格按「系统与架构、推荐下载、其他格式」逐行列出实际目标，直接链接本标签的文件。Windows 首选 Setup，Mac 按芯片选择 DMG，Debian 和 Ubuntu 桌面用户同时安装同架构的 core 与 gui 两个 DEB。
2. **主要变化**。用「功能、上一公开版本、本版、升级后如何使用」矩阵逐项说明用户能感知的变化。跨系列发布覆盖整个版本区间，逐项写出入口、行为和适用平台。提交列表、自动生成的 PR 摘要与贡献者名单留在仓库历史中。
3. **升级与限制**。说明安装方式、账号与配置保留、兼容条件、已知限制及需要用户操作的步骤。区分已实测和待验收范围。
4. **文件校验**。提供本标签的摘要清单、签名文件、对应提交的项目公钥链接及验签命令。正文省去 CI 日志、内部证据、测试计数和排障过程。

以 [v0.2.9 至 v0.3.7](https://github.com/KJH-x/bitnet/compare/v0.2.9...v0.3.7) 为例，核稿时逐行确认以下变化均有说明。

| 功能 | 0.2.x 主线的使用方式 | 0.3.7 需要说明的变化 |
| --- | --- | --- |
| 桌面与设置 | 侧栏切换五个页面，窗口最小 840×600 | 六面板看板最小 860×480，紧凑窗口最小 320×262。卡片翻面进入设置，说明状态图标、窗口外观和托盘恢复 |
| 网卡与账号 | 从账户、网络页管理账号和网卡 | 看板切换账号、验证提示、备选网卡与地址遮盖。管理信任记录时展开看板，在「选择网卡」点击「信任」列标题 |
| 用量与运行统计 | 连接页查看当前会话 | 三个用量入口，区分未激活、缺数据与零值。统计分最近 24 小时和累计两列 |
| 事件与日志 | 连接状态及日志分开查看 | 看板筛选异常或全部事件，窗口高度决定显示条数。内置日志查看、完整历史导出和 Windows 原生保存框 |
| 网络检测与诊断 | 互联网、DNS、IPv6 与本机 HTML 报告 | 浏览器配置读取比例和状态徽标、代理与安全 DNS 对照、IPv6 失败阶段、内置报告及客户端和后台版本分列。配置读取结果与实际请求结果分开解释 |
| Windows 安装与维护 | 个人模式和系统服务模式 | 安装事务占用提示与重试、升级和修复确认、桌面恢复、配套卸载、失败回退及程序版本信息 |

### 公开附件白名单

按 [目标定义](../../scripts/release_targets.py) 中 `production_targets("final")` 的各个 `target.assets(version)` 取文件名并集。核对完整名称和架构，数量用于复查。发布范围变化时同步修订矩阵及验收预期。

| 目标 | 每个架构的公开文件 | 数量 |
| --- | --- | ---: |
| Windows x64、ARM64、x86 | Setup、Portable、ZIP、Client MSI、ClientMachine MSI、Service MSI | 18 |
| macOS Apple Silicon、Intel | DMG、完整 PKG、Client PKG、Service PKG、App 压缩包 | 10 |
| Linux Full amd64、arm64 | core DEB、gui DEB、RPM、AppImage、个人归档 | 10 |
| 全平台共用 | `SHA256SUMS`、`SHA256SUMS.minisig2` 各一份 | 2 |
| **GitHub 上传附件合计** | **38 个分发文件和 2 个校验文件** | **40** |

每个目标的 `build-info.json`、`build-source.json`、`release-evidence.json`、`sbom.cdx.json` 共 28 份，连同日志、调试文件、测试报告和中间产物保留在 Actions 或本地归档。内部校验照常执行。公开目录按白名单单独组装，禁止整目录上传构建输出。GitHub 自动提供的源码归档另计。

### 签名与发布复核

- **推送标签前**，确认公开目录只包含白名单文件。用 38 个分发文件生成 38 行 `SHA256SUMS`，对清单原始字节签名并验证公钥、版本和提交。清单中的文件集合变化时重新生成清单并签名，禁止只删附件后沿用旧签名清单。
- **公开草稿前**，读回 GitHub 草稿，逐一核对文件名、上传状态 `uploaded` 和 SHA-256。检查下载表每个链接的标签与文件名、版本对比表、升级提示、校验链接以及 Pre-release 和 Latest 标记。缺件、多件、重名、错链、摘要或签名不符均保留草稿。
- **公开后**，从发布页重新读取正文与附件清单，下载两份校验文件验签并比对所有分发文件的摘要。确认渠道、正文、下载链接与附件全部合格后，再登记发布验收通过。

### 自动检查与人工复核

每个发行版本提交一份 `.github/releases/<标签>.md`，以 [v0.3.7 的中文稿](../../.github/releases/v0.3.7.md) 为样例。保留 `{{REPO}}` 和 `{{REVISION}}` 占位符，渲染时分别替换为仓库 URL 和发行提交。文件名、下载链接及正文版本号使用明确的版本。四个二级标题依次为「下载」「从 旧版 到 本版」「升级与已知限制」「文件校验」。旧版可以写具体版本号或 `0.2.x` 一类系列号。

在仓库根目录用 PowerShell 预检。下例适用于预发布，正式版使用 `--prerelease false`。

```powershell
$version = python scripts/package-version.py --for-package
python scripts/release_page.py check --version $version --tag "v$version" --revision (git rev-parse HEAD) --prerelease true
python scripts/test-release-artifacts.py
```

| 环节 | 自动执行的检查 |
| --- | --- |
| 分支推送和 PR | 数字版本存在对应中文稿时，用 `--if-present` 逐行核对推荐格式、其他下载及架构，检查功能对比、升级说明、公钥和校验命令。开发分支可先行验证代码 |
| 标签构建 | [发布流程](../../.github/workflows/release.yml)在构建前核对标签、主线归属、版本及正文渠道。中文稿为必需项，标签及正文渠道须与 [release_page.py](../../scripts/release_page.py) 中的 `release_tag` 和 `PRERELEASES` 一致 |
| 签名 | [签名流程](../../.github/workflows/sign-assets.yml)分别保留 `signed-final` 和 `signed-audit`。前者仅含公开白名单，后者含 28 份内部记录及独立签名清单。内部签名绑定版本、提交、运行号和公开清单及其签名的摘要 |
| 证明与发布 | [资产检查器](../../scripts/release_artifacts.py)核对两组清单、签名与文件。[发布页检查器](../../scripts/release_page.py)只按批准的文件名逐个上传，使用校对过的正文，核对草稿后再公开 |
| 公开回读 | 复核标签、正文、预发布与 Latest 状态、附件名称与摘要。下载公开清单和签名，用项目公钥验签并与签名前后的目标文件比对 |

维护者在推送标签前阅读两个公开版本间的全部改动，核对正文对用户行为、升级风险和已知限制的说明。重跑先查远端标签实际指向和已有发布页。已有公开页只读复核。已有草稿的正文、渠道、清单和附件全部相符时，发布同一 ID 的草稿。重名、查询失败、标签漂移或任一项不符时停止并保留原页。旧标签重跑仍执行旧提交的工作流。

## Windows 工具与构建

需要现成 Visual Studio C++ Build Tools、Windows SDK、Rust。`scripts/bootstrap-tools.ps1` 将校验过的 .NET SDK 9.0.300、NSIS 3.13、Minisign 0.12 解压到忽略的 `.local/tools`，不会全局安装；已有正确工具时不重复下载。支持 `BITNET_WIX`、`BITNET_MINISIGN`、`BITNET_MAKENSIS` 指定已配置工具。

```powershell
.\scripts\bootstrap-tools.ps1
.\scripts\build-wix-source.ps1
.\scripts\package-windows.ps1 -Arch x64 -Development
```

WiX 固定源码 v7.0.0、提交 `b8977d6f88e7b68e000bac226a2814f236770570`。构建脚本在隔离副本中用源项目引用替换已发布的 WiX 依赖，编译 DUtil、cabinet 处理器与 MSI authorer；不构建 Burn。它不会调用上游会清理用户全局 NuGet 缓存的清理脚本。

该自编译副本按 MS-RL 使用源码；上游 `OSMFEULA.txt` 第 4 条明确允许自行编译且不受该协议约束，因此本地衍生 authorer 移除官方二进制的 EULA 检查。配置外部官方工具时保留其许可与授权要求，脚本不代表用户接受协议。不要将本地 authorer 当官方 WiX 发布，也不要把构建工具混入 BitNet 安装包。参考 [WiX 源码许可](https://github.com/wixtoolset/wix/blob/v7.0.0/LICENSE.TXT)、[自编译条款](https://github.com/wixtoolset/wix/blob/v7.0.0/OSMFEULA.txt)。

当前本机 toolset 为 v145；Visual Studio 2022 可传 `-PlatformToolset v143`。源工具版本、SDK 与压缩工具均固定，但构建尚不承诺逐字节可重现。

`-Development` 在 `.local/release-keys` 生成仅供验收的测试密钥。直接签名的本地打包使用外部提供的 `BITNET_RELEASE_SECRET_KEY_FILE` 和 `BITNET_RELEASE_PUBLIC_KEY_FILE`。`.cargo/config.toml` 将静态 CRT 限定于 Windows MSVC 目标。打包审查程序导入表，依赖独立 VCRUNTIME/MSVCP/UCRT 时中止。

Windows 打包先把公钥编译进维护工具并构建、签名 `Service.msi`。`Client.msi` 安装给当前用户，`ClientMachine.msi` 安装给所有用户。两者各自签名并保留同一份已签名的离线服务包。Setup 内嵌三个 MSI 及其签名，独立 MSI 同时随发行包发布。`-SkipBuild` 仅复用已带同一公钥并通过源码指纹校验的产物。

Windows 静默 Setup 必须指定 `/MODE=user` 或 `/MODE=service`。升级沿用已安装的模式。Setup 在事务前把用于回退的 MSI 及签名复制到受保护的暂存目录，并核对产品标识与版本。旧 Setup 尚未缓存前版安装包时，将对应的旧包及 `.minisig` 放在 Setup 同目录的 `rollback` 下，按产品分别命名为 `Client.msi`、`ClientMachine.msi` 和 `Service.msi`。开发分支会依次检查回退目录、维护缓存和客户端内的服务安装包。同一产品、同一版本的已验签安装包也可用于修复中断的安装。旧包不匹配时跳过该副本，完成页按组件提示，详见[维护流程](UPDATES.md)。完全缺少回退来源时仍会停止预检。

## Linux 与 macOS

| `PACKAGE_PROFILE` | 构建环境 | 程序与产物 |
| --- | --- | --- |
| `full`（默认） | 固定 Ubuntu 22.04 镜像，amd64/arm64，glibc 2.35 | 七个应用和系统凭据助手。core/gui DEB、个人归档、RPM 和 AppImage。 |
| `lite` | 固定 Ubuntu 18.04 镜像，amd64/arm64/i386，glibc 2.27 | 引擎、维护工具、CLI、TUI、Web 日志查看器。个人归档 `bitnet-lite-<版本>-linux-<架构>.tar.gz`。 |
| `legacy-system` | 与 Lite 相同 | 五个应用和系统凭据助手。DEB 文件名为 `bitnet-core_<版本>-legacy1_<架构>.deb`，控制字段版本为 `<版本>~legacy1`。 |

Ubuntu 24.04 Runner 按 Profile 和架构调用 `scripts/build-linux.sh PROFILE ARCH RUST_TARGET IMAGE OUTPUT_DIRECTORY`，镜像、目标和 ABI 来自 `scripts/package_profile.py`。Full 显式链接 Jammy 目标架构的 OpenSSL 静态库和头文件，Lite 和 Legacy 静态链接 Cargo vendored OpenSSL。固定镜像构建在产物进入打包步骤前核验 OpenSSL 动态依赖。产物记录依赖版本、编译参数、解释器、ELF 和内部文件校验、许可证。运行检查使用相应 ABI 镜像和回环网络。Full DEB 从 0.2.8 起由 core 提供 TUI 和 Web 查看器，并用版本限定的包关系迁移旧 GUI 中的文件。

正式签名和装配固定使用 Minisign 2.0.0。脚本检查官方归档的 SHA-256，正式密钥使用 SLH-DSA-SHA2-128s。Windows 本地开发打包仍可使用 0.12 的开发密钥。

Linux/macOS 构建前先执行 `sh scripts/prepare-signing.sh --development`，再导出 `.local/release-keys/public.env` 中的公钥。正式构建改用外部密钥文件，不使用 development。打包时开发构建需显式 `DEVELOPMENT=1`；脚本会校验维护二进制已编译相同公钥。构建前后须生成与验证源码凭据，打包脚本拒绝缺失凭据、源码变化或标签版本不符的产物：

```sh
sh scripts/prepare-signing.sh --development
set -a; . .local/release-keys/public.env; set +a
python3 scripts/fingerprint-source.py --write .local/build-source-before.json
cargo build --release --workspace --bins
python3 scripts/fingerprint-source.py --check .local/build-source-before.json --write target/release/bitnet-build-source.json
DEVELOPMENT=1 sh scripts/package-macos.sh
```

上例用于 macOS，构建和打包共用 `MACOSX_DEPLOYMENT_TARGET`，默认 11.0。Linux 使用 ABI 构建脚本输出的目录，例如 `PACKAGE_PROFILE=full ARCH=amd64 BIN_DIR="$PWD/.local/linux-amd64-bin" DEVELOPMENT=1 sh scripts/package-linux.sh`。自定义 Cargo target 目录时，相应调整凭据输出位置及 `BIN_DIR`。

Linux amd64 和 arm64 可额外生成 AppImage 和 RPM。准备 `squashfs-tools` 与 `rpm`，执行 `sh scripts/bootstrap-appimage.sh`，将输出的 `APPIMAGE_RUNTIME` 导出后以 `EXTRA_FORMATS=1` 执行相同的 Linux 打包命令。建议构建 AppImage 时使用 `OPENSSL_STATIC=1`。AppImage 使用固定的 [AppImage type-2 运行时 20251108](https://github.com/AppImage/type2-runtime/releases/tag/20251108)，按架构校验 SHA-256。

AppImage 内包含运行时的 [MIT 许可和静态依赖声明](../../installers/linux/appimage-runtime.LICENSE)。运行时源码与构建配置位于 [AppImage/type2-runtime 20251108](https://github.com/AppImage/type2-runtime/tree/20251108)。

macOS 同样原生构建，并额外生成 platform 的 `bitnet-keychain`。执行 `DEVELOPMENT=1 sh scripts/package-macos.sh` 生成 DMG+PKG。`CODESIGN_IDENTITY` 与 `INSTALLER_SIGN_IDENTITY` 分别控制可选程序与安装包签名。当前按免费分发约束保留项目 Minisign、自持签名与用户 Gatekeeper 手动允许路径，不承诺已获 Apple 信誉。Developer ID、公证和 stapling 是未来可选渠道；脚本不会绕过 Gatekeeper。

Linux 使用项目 `build/` 内唯一 stage；macOS stage 已存在时拒绝覆盖。不会递归删除计算路径。打包调用许可收集器，在各包和个人压缩包中保留项目 LICENSE、gateway 原始 NOTICE、依赖原许可全文和 JSON 审计记录；Linux 静态 OpenSSL 还包含库本身的原始版权及 Apache 协议。

## 发布目录与更新清单

`scripts/source-archive.ps1` 从已提交的 HEAD 生成源码压缩包；当前未提交开发快照可显式使用 `-WorkingTree`，只枚举未被 Git 忽略的文件并使用单独快照名称。应用构建前后对 Cargo、项目编译配置和 crates 内容计算源指纹，变化时拒绝封包；`build-info.json` 或 `build-source.json` 保留对应指纹。

`release-manifest.py` 接受 JSON 数组 spec，每项包含 `path/platform/arch/kind`，可用 `filename` 指定发布时唯一文件名。架构使用 `x86/x86_64/aarch64`。自动更新清单的 Windows kind 为 `client-msi/service-msi`，Linux 为 `core-deb/gui-deb`，macOS 为 `client-pkg/service-pkg`。Windows 全用户客户端通过发行页的已签名 Setup 更新，`ClientMachine.msi` 作为独立签名资产供安装和回退。各架构的文件名独立，客户端内的离线缓存路径为 `packages/Service.msi`。

```sh
python scripts/release-manifest.py --spec release-assets.json --version 0.1.0 --base-url https://downloads.example.test/0.1.0 --out dist/publish
```

上述域名仅说明参数格式。生成器复制实际资产，计算真实字节数与 SHA-256，并生成 schema_version/api_version/version/assets。每资产含 platform/arch/kind/filename/bytes/sha256/urls，须与 [更新协议](UPDATES.md) 一致。签名后不要改动 manifest 的空白、编码或换行。

```powershell
.\scripts\sign-release.ps1 -Directory .\dist\publish -SecretKey <外部私钥路径> -PublicKey <公钥路径>
```

在线更新清单的签名和原始字节一同发布。SLH-DSA 使用 `.minisig2`，清单本身覆盖更新资产哈希。更新信任根由编译公钥决定，更换公钥需要先通过可信渠道分发含新公钥的客户端。

分发可使用 GitHub Releases 供人工下载，并用自有域名提供固定 HTTPS 更新清单及安装包。更新客户端拒绝重定向，GitHub 常见下载跳转不能直接作为自动更新源；Pages 放小清单、R2 自定义域名放大文件是合适的静态方案。配置最终 feed、允许的镜像 origin 与公钥后重新编译，当前没有部署任何站点或桶。

GitHub 仓库变量 `BITNET_SIGNING_PUBLIC` 提供嵌入客户端的信任根，必要时配置 `BITNET_UPDATE_FEED` 为 Full v1 清单的直返 HTTPS 地址。`release.yml` 向各可复用签名任务显式传递 `BITNET_RELEASE_SIGNING_KEY` 的名称，密钥值由受保护的 `release-signing` 环境在审批后提供。签名和发布环境各自限制发行标签并设置审批人。[GitHub 可复用工作流](https://docs.github.com/en/actions/how-tos/reuse-automations/reuse-workflows)

`release-signing` 和 `release-publish` 分别配置精确标签许可。0.3.7 使用 `v0.3.7`。服务包、客户端和最终资产分阶段签名，各阶段按环境规则等待审批。发布阶段单独审批。稳定更新通道由独立的 v1 签名清单控制。

构建先交付 Windows Service MSI 和 macOS Service PKG。签名后装配 Windows 两个 Client MSI，再签客户端 MSI。最终装配接收已验签的内嵌包，产出 Windows Setup、ZIP、Portable 及 macOS PKG、DMG 和归档。Linux 交付完成格式校验的包。签名任务按当前标签、提交、工作流 run、目标和 SHA-256 核验输入。公开清单只覆盖分发文件，构建记录及 CycloneDX SBOM 按[公开附件白名单](#公开附件白名单)分开保管。内嵌服务包保留供安装时校验的签名。GitHub attestation 使用独立权限生成，发布任务复核后上传草稿并公开。

生产签名使用 `bootstrap-minisign2.py` 固定摘要的上游 Minisign 2.0.0 二进制，以 SLH-DSA-SHA2-128s 签名。macOS 开发包使用同一工具和独立密钥，Linux 开发包使用 APT 提供的 Minisign。发布前从 GitHub 草稿读取实际资产名称、上传状态和 SHA-256，逐项核对已验签的本地文件，发现差异时保留草稿。[Minisign 2.0.0](https://github.com/jedisct1/minisign/releases/tag/2.0.0)

从签名提交获取 [项目公钥](../bitnet-release.minisign2.pub)，用 Minisign 2.0.0 验证清单后核对下载文件的 SHA-256。

```sh
minisign -Vm SHA256SUMS -x SHA256SUMS.minisig2 -p bitnet-release.minisign2.pub
```

## Windows 服务路径验收

[Windows 检查](../../.github/workflows/build-payloads.yml)运行[观察器自测](../../scripts/test-windows-setup-vm.ps1)。开发包和生产载荷构建还在一次性 Windows 执行器运行[服务 MSI 验收](../../scripts/test-windows-service-msi.ps1)。x64 与 x86 在构建机验收，ARM64 转交原生执行器。服务安装使用 `BITNET_SETUP_DEFER_START=1`，保持停止。校验目标包首装和同版修复后卸载，再从同源、独立产品代码的 0.0.1 测试基线升级到目标包。基线仅用于 CI 内部的 MSI 升级事务，历史发行包迁移另测。

每个阶段分别读取 `HKLM\SYSTEM\CurrentControlSet\Services\BitNet\ImagePath` 的未展开原值及 [SCM 映像路径](https://learn.microsoft.com/en-us/windows/win32/cimwin32prov/win32-service)（`Win32_Service.PathName`），与当前架构的安装目录、引擎名称及 MSI 组件实际路径交叉核对。观察器仅记录是否匹配。

通过条件为英文双引号完整包裹引擎绝对路径，右引号后接空格和 `--service`。开发分支 x64 示例为 `"C:\Program Files\BitNet Service\bitnet-engine.exe" --service`。读取失败、引号缺失、参数落在引号内、额外参数或路径与预期不符时，判定安装验收失败。异常值由字符串样例覆盖。参见 [Microsoft 服务路径格式](https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-createservicew)。

## Windows 便捷模式校验

| 检查点 | 通过条件 |
| --- | --- |
| Portable EXE | [NSIS 启动器](../../installers/windows/Portable.nsi)在程序缓存内创建或复用零字节 `bitnet.portable`，复用已有 `.ready` 时可恢复丢失的标记。拒绝非空标记、目录和重解析点。单文件版只提取七个程序和许可证 |
| 完整 ZIP | [组装脚本](../../scripts/package-windows.ps1)检查根目录无标记，`packages/Service.msi` 和对应签名的长度和 SHA-256 与组装输入一致，拒绝重复条目 |
| Setup 与 MSI | [MSI 审计](../../scripts/inspect-windows-packages.ps1)验证两份客户端文件表一致且包含服务包与签名。三个 MSI 均应排除便捷标记 |

[共用构建工作流](../../.github/workflows/build-payloads.yml)的检查、开发和生产模式在 Windows 矩阵内执行[隔离启动器测试](../../scripts/test-windows-portable.py)。全架构由 x64 任务执行一次，单选架构由所选 Windows 任务执行。脚本使用固定版本的 NSIS 和临时目录，替身 GUI 只记录标记与启动参数。开发打包与生产最终组装另行核对 ZIP 和 MSI。实包验收还需逐架构检查全新启动、同缓存再次启动、已安装服务、托盘退出再切换以及更新下载。

## 现有证据与待验收

### v0.3.7 已发布与历史开发包记录

本节记录 v0.3.7 标签（`2af2259`）与 `398ea2c` 工作树的历史构建/发布证据；开发分支的 2026-12-30 改动没有重新打包，`dist/` 无本轮产物，以下本机开发包摘要不代表当前 HEAD 可复现结果。

[合并提交 2af2259](https://github.com/KJH-x/bitnet/commit/2af2259b867ab35d3ef1896f3701278beba4169c) 与 `398ea2c` 的 Git 文件树一致。[预发布任务](https://github.com/KJH-x/bitnet/actions/runs/52083490516)以标签 `v0.3.7` 为输入。[v0.3.7](https://github.com/KJH-x/bitnet/releases/tag/v0.3.7) 的公开清单覆盖 38 个分发文件。连同清单和签名共 40 个附件。留存的发布页快照、签名清单和公钥验签结果与[公开附件白名单](#公开附件白名单)一致。首发时额外上传的 28 份内部 JSON 仅作历史排查。

Windows x64 开发包使用 `398ea2c` 工作树和 Rust 1.93.1。169 个构建输入的 SHA-256 为 `098151efdaddaec63c2ef29d1ccec987c931476cdd4fe77647a5217beaf3f1ab`。该值按工作树原始字节计算，输入中有四个文件使用 CRLF。标签的 LF 检出指纹为 `48935c78aed94b422ab9ea94bef7040662a42ca82cd7810ed3302c7f03b3e4b4`。

| 本地开发包 | SHA-256 前 12 位 |
| --- | --- |
| Setup | `8ded833fda82` |
| Portable | `ad387c1631d6` |
| ZIP | `5e5bb2ed3941` |
| Client MSI | `fbe36cb5d131` |
| ClientMachine MSI | `2a13d4f29603` |
| Service MSI | `26092b16bf13` |

六个文件的开发签名与摘要已核对，`installation_tested=false`。同版本首轮开发包另有七个 PE 文件的图标、版本和静态运行库检查及三份 MSI 只读审查。GitHub 发行资产使用独立的发布密钥与签名清单。

## 历史构建与验证证据（存档，不代表当前 HEAD）

以下为 0.2.x–0.3.4 时期及更早的构建、安装器和只读验证记录，保留当时提交、工作树与测试数字；旧名称（如 `bitmaint`）仅在对应历史版本语境中出现，当前开发分支命令名见[程序名称与脚本](../INSTALL.md#程序名称与脚本)。

### 0.3.4 Windows 安装器开发检查

`scripts/test-windows-setup-preflight.ps1` 以模拟维护工具检查静默模式和 1618 处理。`scripts/inspect-windows-packages.ps1` 对三个 MSI 的 Property 表检查 `MSIFASTINSTALL=1` 和 `DISABLEROLLBACK` 缺省。构建目录 `target/x86_64-pc-windows-msvc/release` 包含 7 个已编译程序和 `bitnet-build-source.json`。复用时需核对源码指纹和公钥。`/uninstall` 交互路径使用与安装相同的版本和维护工具，保留两个独立的 Windows 卸载项。

在一次性离线 Windows x64 环境按 [观察器](../../scripts/test-windows-setup-vm.ps1) 的示例分开运行 `before`、`watch` 与 `after`。首装分别覆盖普通和已提权向导。升级分别覆盖窗口可见、仅托盘和已退出。联合卸载复核取消、单次授权、服务移除后客户端失败、回退与账号数据保留。记录同一快照下直接卸载和联合卸载的进程 CPU 与经过时间。真实部署与性能验证见[验收状态](STATUS.md)。

### 0.3.3 Windows x64 覆盖构建

`dist/BitNet-0.3.3-windows-x64/` 的 `build-source.json` 记录 152 个输入，源指纹 `6e85a19d1a32b41ff3a13cd9e67f5ee5cb0eba247d7981c51bbcd252cb6f6f5d`。6 个文件的 SHA-256 与清单一致，独立开发签名均通过校验。该构建包含中断恢复处理，MSI 事务预检与服务计时属于 0.3.4 开发分支。

| 文件 | 字节数 | SHA-256 前缀 |
| --- | ---: | --- |
| `BitNet-0.3.3-windows-x64-Service.msi` | 2,367,488 | `9381a9ba5f8c74aa` |
| `BitNet-0.3.3-windows-x64-Client.msi` | 13,639,680 | `2cec743122fe20f5` |
| `BitNet-0.3.3-windows-x64-ClientMachine.msi` | 13,635,584 | `7c7be623bb622507` |
| `BitNetSetup-0.3.3-windows-x64.exe` | 28,576,765 | `3d87b47570f42633` |
| `BitNet-0.3.3-windows-x64.zip` | 16,437,767 | `66417e0abcdd1c69` |
| `BitNetPortable-0.3.3-windows-x64.exe` | 7,596,519 | `eb3f33fab44ee480` |

### 0.3.3 Windows x64 开发包初版

`dist/BitNet-0.3.3-windows-x64/` 使用 Rust 1.98.1、Vello CPU 和静态 CRT。152 个构建输入的 SHA-256 指纹为 `c4e5c81decc27a8a59411bed24d78685fa70112cd8e59b52f8b76fbbb4658c67`，与 `build-source.json` 一致。

| 文件 | 字节数 | SHA-256 前缀 |
| --- | ---: | --- |
| `BitNet-0.3.3-windows-x64-Service.msi` | 2,363,392 | `87ca9053d32dd3c0` |
| `BitNet-0.3.3-windows-x64-Client.msi` | 13,639,680 | `425b35657bcf60b9` |
| `BitNet-0.3.3-windows-x64-ClientMachine.msi` | 13,635,584 | `43d302684c84c948` |
| `BitNetSetup-0.3.3-windows-x64.exe` | 28,580,646 | `8d018a95f65c77e3` |
| `BitNet-0.3.3-windows-x64.zip` | 16,434,967 | `1e387ff0a42f6d8c` |
| `BitNetPortable-0.3.3-windows-x64.exe` | 7,593,036 | `3a7a79d836250370` |

Minisign 0.12 与本地开发公钥验证了全部 6 个独立签名，重算哈希与 `SHA256SUMS` 一致。3 个 MSI 的只读审计覆盖安装范围、托盘快捷方式、服务身份和数据保护。构建记录为 `development=true`、`installation_tested=false`。正式发布使用独立的 Minisign 2 签名流程。

### 历史构建记录

Windows x64 0.2.6 开发包位于 `dist/BitNet-0.2.6-windows-x64/`，内含 Setup（26.75 MiB，内嵌三个 MSI）、便携 EXE（7.02 MiB）、ZIP（15.31 MiB）、`Client.msi`（12.73 MiB）、`ClientMachine.msi`（12.73 MiB）、`Service.msi`（2.24 MiB），以及 6 个 `.minisig`、`SHA256SUMS`、`build-info.json` 与 `build-source.json`。`SHA256SUMS` 6 行重算一致（Setup `5bb34f25…`、Portable `f10345cd…`、ZIP `a8ea4026…`、Client `24d43253…`、ClientMachine `82b782d3…`、Service `f33b1266…`），用开发公钥验证 6 个签名全部通过；`build-info.json` 记录 `version=0.2.6`、`renderer=vello-cpu`、`source_sha256=5dd113b6fdc658c19a0ecbbe78f80e7171e3881e9889fe5c199d09bc1c07ac73`（127 个应用输入）、`development=true`、`installation_tested=false`。

打包脚本在封装前执行 `inspect-windows-packages.ps1`，核对三包 ProductCode 互不相同、Client 为 per-user、ClientMachine 与 Service 为 per-machine、三个 UpgradeCode 分离、服务账户为 `NT SERVICE\BitNet`、启动参数 `--service`、`DesktopShortcut` 特性与 RemoveUserStartup 条件，并比对两个客户端包的文件清单一致；任一项不符即中止打包，因此本包能生成即表示这些只读检查通过。四个程序的真实导入表均无 VCRUNTIME、MSVCP 或 api-ms-win-crt 额外运行库。

门禁：`cargo fmt --check`、`cargo clippy --locked --workspace --all-targets -D warnings`、`cargo test --locked --workspace`（235 通过、4 忽略）在 Windows x64 全部通过。

仍须在可销毁环境验证：首次安装的两种模式、只装个人模式后再启用系统后台、取消 UAC、进程确认后跨会话前端恢复、修复、升级保留数据与启动项、配置规整后的回退、保留数据卸载、服务身份 DPAPI 跨重启、恢复动作、Linux 249 DynamicUser 凭据交付、i386 运行、macOS Keychain/launchd/签名，以及无校园认证副作用的长时间稳定性。已有构建产物不代表这些用例已通过。

### 历史证据（0.2.2–0.2.4）

Windows x64 0.2.4 曾通过只读 MSI 表检查与四程序导入表检查，并验证当时双 MSI 的 UpgradeCode 分离；该结论不自动覆盖 0.2.6 的三包结构与新建的 per-machine 客户端包。

WSL Ubuntu 24.04 amd64 已构建整个工作区 release，生成并签名 core/gui DEB 和个人 tar.gz，当时记录的源码指纹为 `aec928fcb7bcd8e8e7a874bdcb76552c1e84392ecaf77077dcdbf374f205a90c`。只读解出 MSI、ZIP、DEB、tar 中的程序、许可文本、离线服务缓存，与 release 目标逐字节比对通过；DEB 中程序为 root:root/0755、许可与模板为 root:root/0644。Windows 的依赖声明收录 277 个包、198 份独立原文；Linux 收录 342 个包、242 份独立原文（含静态 OpenSSL），均启用严格检查且无缺失项。更新清单和源码归档脚本另行验证，不代表已发布公网。0.2.6 未重新构建 Linux 与 macOS 包。

### 本轮源码指纹修正

初次构建记录 `aec928fc…` 共 54 文件，其中误含忽略目录内 4 个未参与正式构建的 GUI 预览文件。最终源码归档仅含实际 50 个应用输入，规范化指纹为 `f7a7043c82b3f1f6626b549979bda70e7d717674e40dcce9741ff1344aeca0e8`。指纹脚本已排除临时目录并固定跨系统排序，新增 3 项回归测试通过。原构建元数据保留，完整逐文件哈希、排除理由与包哈希映射见 [来源记录](https://github.com/KJH-x/bitnet/blob/416d776/docs/build-source-provenance.json)。本轮只修正打包工具与证据口径，未改应用源码、二进制或安装包字节；不以改写历史指纹替代重新构建。

### 2026-10-31 实网只读验证修订

当前在线接口已通过正式绑定查询及原始响应回放验证；详见 [实网报告](https://github.com/KJH-x/bitnet/blob/416d776/docs/LIVE-READONLY-2026-10-31.md)。本轮仅修正 GUI 对校方累计流量/时长的措辞，没有修改登录、注销或自动认证策略。当时的旧发行文件已不在 `dist/` 中保留，需要比对时按对应提交重新构建；不把旧版性能/视觉证据改写成新功能测试。原始实网响应与身份信息只保存在忽略的私有目录，不随任何包或源码发布。
