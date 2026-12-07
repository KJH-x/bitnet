# 构建、签名与分发

仅在明确要求时打包。每轮从上次实际打包的版本提升一次。重大变动或重构、用户指定或用户同意建议时可调整版本策略。当前源码版本为 0.2.7。平台、包型和验收覆盖见 [平台对照](PLATFORM-PARITY.md)。

输出目录形如 `dist/BitNet-0.2.7-windows-x64`，安装文件也带版本号。工作区版本允许预发布后缀。MSI 的 `ProductVersion` 取数字版本，预发布标记体现在文件名、输出目录与 `build-info.json`。ProductCode 使用完整版本派生。主线使用 Vello CPU 渲染。普通推送触发构建与测试，手动启用 `package` 生成开发包，选 `build_target=macos-x64` 可单独在 Intel runner 打包。Windows 打包脚本使用 pwsh 7。

`bitnet-tray` 随客户端与便携包分发。Windows 放在 GUI 同级目录，macOS 放在 `BitNet.app/Contents/MacOS`，Linux 放在 GUI 软件包、RPM 和便携载荷中。独立托盘负责唤出 GUI，认证引擎保留自己的服务和生命周期。

构建脚本生成文件及签名。普通 CI 检查 Windows x86、x64 与原生 ARM64，Ubuntu amd64、arm64 和 glibc 2.27 的 Lite，以及 macOS Intel 和 Apple Silicon。Debian 12 i386 仅随手动开发打包进入构建。正式发布继续使用原有七个 Full 目标。

各平台产物均写 `build-info.json`：记录版本、架构、渲染后端（固定 `vello-cpu`）、是否包含 iced-mcp 桥接（`mcp_bridge_included`，桥接默认不监听，需显式 `--iced-mcp` 配合模拟模式、独立数据目录与令牌）以及源码指纹。Linux 与 macOS 脚本至少写 `version`/`arch`/`renderer`/`source_sha256`；Windows 另含 `development`、`public_key`、`wix_source`、`static_crt_imports_checked` 与 `installation_tested`。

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

`-Development` 在 `.local/release-keys` 生成仅供验收的测试密钥，限制目录 ACL，不输出私钥。禁止将该密钥或开发签名包当正式发布。正式构建使用外部提供的 `BITNET_RELEASE_SECRET_KEY_FILE`、`BITNET_RELEASE_PUBLIC_KEY_FILE`，不加 Development；私钥不进入仓库、安装包或日志。CI 可从受保护 secrets 临时写入这些路径，完成后销毁 runner。`.cargo/config.toml` 将静态 CRT 限定于 Windows MSVC 目标；打包会审查四个程序的导入表，若仍依赖独立 VCRUNTIME/MSVCP/UCRT 则失败。

Windows 打包先把公钥编译进维护工具并构建、签名 `Service.msi`。`Client.msi` 安装给当前用户，`ClientMachine.msi` 安装给所有用户。两者各自签名并保留同一份已签名的离线服务包。Setup 内嵌三个 MSI 及其签名，独立 MSI 同时随发行包发布。`-SkipBuild` 仅复用已带同一公钥并通过源码指纹校验的产物。

Windows 静默 Setup 必须指定 `/MODE=user` 或 `/MODE=service`。升级沿用已安装的模式。Setup 在事务前把用于回退的 MSI 及签名复制到受保护的暂存目录，并核对产品标识与版本。旧 Setup 尚未缓存前版安装包时，将对应的旧包及 `.minisig` 放在 Setup 同目录的 `rollback` 下，按产品分别命名为 `Client.msi`、`ClientMachine.msi` 和 `Service.msi`。缺少本次涉及的前版资料时，Setup 停在预检阶段。

## Linux 与 macOS

| `PACKAGE_PROFILE` | 构建环境 | 程序与产物 |
| --- | --- | --- |
| `full`（默认） | Ubuntu 22.04 amd64/arm64 | 七个应用和系统凭据助手。core/gui DEB、Full 个人归档，可选 RPM 与 AppImage |
| `lite` | Ubuntu 18.04 amd64 或 Debian 12 i386 | 引擎、维护工具、CLI、TUI、Web 日志查看器。仅 `bitnet-lite-<版本>-linux-<架构>.tar.gz` |
| `legacy-system` | Ubuntu 18.04 amd64 | 在 Lite 程序基础上加入系统凭据助手。仅开发用 `bitnet-core_<版本>~legacy1_amd64.deb` |

Lite 和 legacy-system 使用静态 OpenSSL，归档元数据记录实际版本、组件与原始许可证。统一选择器 `scripts/package_profile.py <profile> cargo-args` 提供 Cargo 包和 feature 参数。amd64 使用 `scripts/build-linux-lite-amd64.sh` 构建并隔离两种暂存目录。打包时先用 `cargo fetch --locked --target <目标>` 补齐工作区许可解析所需源码，再用 `BIN_DIR` 指定对应目录。打包器核验 ELF 架构、glibc 符号上限、动态库和实际程序集合。Full 的输出目录格式沿用旧版，Lite 与 legacy-system 分别追加 `-lite` 和 `-legacy-system`。

Jammy 打包步骤从固定 SHA-256 的 Minisign 0.12 源码原生构建工具，普通构建无需安装签名工具。Debian 12 和 Ubuntu 24.04 可使用发行版 Minisign。[上游源码](https://github.com/jedisct1/minisign/tree/0.12)

Linux/macOS 构建前先执行 `sh scripts/prepare-signing.sh --development`，再导出 `.local/release-keys/public.env` 中的公钥。正式构建改用外部密钥文件，不使用 development。打包时开发构建需显式 `DEVELOPMENT=1`；脚本会校验维护二进制已编译相同公钥。构建前后须生成与验证源码凭据，打包脚本拒绝缺失凭据、源码变化或标签版本不符的产物：

```sh
sh scripts/prepare-signing.sh --development
set -a; . .local/release-keys/public.env; set +a
python3 scripts/fingerprint-source.py --write .local/build-source-before.json
cargo build --release --workspace --bins
python3 scripts/fingerprint-source.py --check .local/build-source-before.json --write target/release/bitnet-build-source.json
DEVELOPMENT=1 sh scripts/package-linux.sh
```

macOS 最后一行改为 `DEVELOPMENT=1 sh scripts/package-macos.sh`。使用自定义 Cargo target 目录时，相应调整凭据输出位置及 `BIN_DIR`。

Linux amd64 和 arm64 可额外生成 AppImage 和 RPM。准备 `squashfs-tools` 与 `rpm`，执行 `sh scripts/bootstrap-appimage.sh`，将输出的 `APPIMAGE_RUNTIME` 导出后以 `EXTRA_FORMATS=1` 执行相同的 Linux 打包命令。建议构建 AppImage 时使用 `OPENSSL_STATIC=1`。AppImage 使用固定的 [AppImage type-2 运行时 20251108](https://github.com/AppImage/type2-runtime/releases/tag/20251108)，按架构校验 SHA-256。

AppImage 内包含运行时的 [MIT 许可和静态依赖声明](../../installers/linux/appimage-runtime.LICENSE)。运行时源码与构建配置位于 [AppImage/type2-runtime 20251108](https://github.com/AppImage/type2-runtime/tree/20251108)。

macOS 同样原生构建，并额外生成 platform 的 `bitkeychain`。执行 `DEVELOPMENT=1 sh scripts/package-macos.sh` 生成 DMG+PKG。`CODESIGN_IDENTITY` 与 `INSTALLER_SIGN_IDENTITY` 分别控制可选程序与安装包签名。当前按免费分发约束保留项目 Minisign、自持签名与用户 Gatekeeper 手动允许路径，不承诺已获 Apple 信誉。Developer ID、公证和 stapling 是未来可选渠道；脚本不会绕过 Gatekeeper。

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

`manifest.json.minisig` 和每个安装包的 `.minisig` 必须与原字节一起发布。SHA256SUMS 便于人工核验，更新信任根仍为编译公钥。更换信任公钥需要先通过可信渠道分发含新公钥的客户端。

分发可使用 GitHub Releases 供人工下载，并用自有域名提供固定 HTTPS 更新清单及安装包。更新客户端拒绝重定向，GitHub 常见下载跳转不能直接作为自动更新源；Pages 放小清单、R2 自定义域名放大文件是合适的静态方案。配置最终 feed、允许的镜像 origin 与公钥后重新编译，当前没有部署任何站点或桶。

GitHub 的 `release.yml` 仅在精确匹配工作区版本的 `v<版本>` 标签执行。配置受保护的 `release` environment，设置 `BITNET_SIGNING_SECRET` 为供该环境使用的 Minisign 私钥，变量 `BITNET_SIGNING_PUBLIC` 为配套公钥，可选 `BITNET_UPDATE_FEED` 为正式 HTTPS 清单地址。构建任务签名并上传产物，发布任务汇总跨平台文件、签名、公钥及 SHA256SUMS。平台覆盖 Windows x64/x86/ARM64、Linux amd64/arm64 和 macOS Intel/Apple Silicon。普通分支 CI 继续使用开发密钥，仅上传 Actions artifacts。

## 现有证据与待验收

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
