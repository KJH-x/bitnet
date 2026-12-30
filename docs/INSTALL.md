# 安装与维护

`v0.3.7` 和 `v0.2.9` 的 GitHub 预发布资产使用 `SHA256SUMS` 和 `SHA256SUMS.minisig2` 统一验签。先用 Minisign 2.0.0 与 [项目公钥](bitnet-release.minisign2.pub) 验证清单，再比对下载文件的 SHA-256。

已有开发包与各平台的隔离安装记录见 [实现与验收状态](dev/STATUS.md)。

## 版本与适用范围

本页按版本分栏：v0.3.7 已发布用户按「程序名称与脚本」左列及已发布行为操作；标注「开发分支」的段落仅适用于 `feat/account-failover-ui-release`（未发版，见[实现与验收状态](dev/STATUS.md)）。

| 主题 | v0.3.7 已发布 | 开发分支（未发版） |
| --- | --- | --- |
| 程序名 | `bitctl` / `bitengine` / `bitmaint` | `bitnet-cli` / `bitnet-engine` / `bitnet-maint` |
| 单文件版 | 显示服务安装按钮，点击会因缺少离线服务包而失败 | 显示「便捷模式」，隐藏服务维护、登录自启、启动时隐藏和安装更新 |
| Setup | 不含下列标注为开发分支的模式页与恢复改动 | 模式页、只读组件页、升级/修复确认、MSI 事务检查、进程确认、完成页等待窗口响应与回退包校验 |
| 维护命令 | 旧名称 `bitmaint` | `bitnet-maint`，旧命令按名称对照表替换 |

## 程序名称与脚本

本页命令使用开发分支的名称。Windows 下文件名带 `.exe`。v0.3.7 用户按左列查找已安装的程序。

| v0.3.7 | 开发分支 | 用途 |
| --- | --- | --- |
| `bitctl` | `bitnet-cli` | 命令行与脚本 |
| `bitengine` | `bitnet-engine` | 个人引擎与系统服务 |
| `bitmaint` | `bitnet-maint` | 安装、维护与更新 |
| `bitkeychain` | `bitnet-keychain` | macOS 构建目标。安装后的系统辅助程序仍为 `top.nsapi.bitnet.keychain` |

升级前备份配置，保存正在编辑的内容，退出旧版桌面端和个人引擎。使用同一版本的整套应用，ZIP 解压到空目录。安装目录、账号与历史数据目录、Windows 服务名 `BitNet`、Linux 的 `bitnet.service` 及 macOS 系统辅助程序路径保持原值。

将脚本中的 `bitctl status --json` 换成 `bitnet-cli status --json`。同步调整快捷方式、计划任务和自定义登录项中的文件名，认证状态查询参数沿用原值。使用过 `ipv6-renew` 的维护脚本按[地址来源](dev/UPDATES.md#windows-ipv6-操作)选择 `ipv6-renew-dhcp` 或 `ipv6-refresh-slaac`。Windows 安装程序识别本产品目录下的标准个人引擎启动项。切换安装范围前先记下自定义启动命令。其他用户的登录项和 Unix 桌面启动项由对应用户核对，需要时重新启用。

## Windows

普通用户运行 `BitNetSetup-<版本>-windows-<架构>.exe`。安装器以普通用户权限启动。系统组件维护、授权关闭进程和读取受保护的回退包时会请求管理员权限。

### Windows 便捷模式

| 目标 | 选择 | 系统后台 |
| --- | --- | --- |
| 双击运行，登录、看用量或诊断 | `BitNetPortable-<版本>-windows-<架构>.exe` | 可连接已运行的系统后台。单文件版省略了安装服务所需的 MSI 和签名 |
| 长期运行，开机后在登录 Windows 前联网 | Setup，选择「为所有人安装」 | 安装时授权注册服务 |
| 免安装使用完整工具 | 完整解压 ZIP，保留 `packages` 子目录 | 可在「后台服务」中安装系统后台，按提示授权 |

**开发分支（未发版）**：开发分支在单文件版显示「便捷模式」。连接系统后台时显示「便捷模式 · 系统后台」。单文件版隐藏服务维护、登录自启、启动时隐藏和安装更新等设置。校园网自动认证、账号、用量、网络诊断和检查更新仍可使用。**v0.3.7 已发布**：公开版 v0.3.7 的单文件界面仍显示服务安装按钮，点击后会因缺少离线服务包而失败；上文隐藏行为不适用于 v0.3.7。

**切换发行包时，先从托盘退出 BitNet，再打开目标程序。** 仅隐藏窗口会保留原托盘，再次启动可能唤起原客户端。更新单文件版时，下载并校验相应架构的新版 Portable EXE，退出原托盘后替换文件。程序在 `%LOCALAPPDATA%\BitNet.Portable` 缓存运行文件，个人设置默认沿用当前用户的数据。

### 安装模式

| 模式 | 静默参数 | 结果 |
| --- | --- | --- |
| 为所有人安装（推荐） | `/MODE=service` | per-machine 客户端与系统后台服务；Windows 登录前即可连网；系统动作按次授权 |
| 仅为自己安装（公用电脑适用） | `/MODE=user` | per-user 客户端与个人引擎；登录 Windows 后才能连网；不注册服务 |

首装时在模式页选择，之后可在界面的「后台服务」页启用或移除系统后台。静默安装必须显式给出 `/MODE`，省略时以状态码 2 退出；`/MODE` 与已安装模式不一致时安装器拒绝继续，并提示应使用的值。

### 页面流程

新装：欢迎 → 安装模式 → 组件确认（只读，说明当前模式必须或无需系统后台）→ 复制文件 → 完成。

已有安装：欢迎 → 升级或修复确认（显示已装版本与安装包版本）→ 发现运行实例时的进程确认 → 复制文件 → 完成。升级与修复跳过模式页和组件页，沿用已安装模式。

首装完成页默认勾选「打开 BitNet 界面」「开机自启」「添加桌面快捷方式」。系统后台模式还会勾选「启动后台服务」。开机自启在系统后台模式下设置服务启动类型，在个人模式下设置当前用户的登录启动项。

**开发分支（未发版）完成页与升级流程**：勾选「打开 BitNet 界面」后，托盘负责打开主窗口。开发版安装向导会等待窗口响应。若看到启动失败或等待超时提示，已安装的组件和设置会保留。窗口仍未出现时，可从开始菜单打开 BitNet。

开发分支的静默安装跳过打开界面。升级与修复的完成页仅提供桌面快捷方式选项。安装器列出需要关闭的进程，经确认和提权后关闭进程、停止服务并替换文件，按签名 MSI 校验已安装可执行文件。系统升级恢复原服务启动类型，启动服务并检查后台版本、账号库和历史库可读性。交互升级会打开界面并连接系统后台。其他登录会话的图形前端需要在对应会话中手动打开。

### 卸载

Windows「设置 → 应用」保留独立的客户端和后台卸载项。需要一起移除配套组件时，在安装程序所在目录执行以下命令。

```powershell
.\BitNetSetup-0.3.7-windows-x64.exe /uninstall
```

向导列出组件版本和运行进程。选择“是”后，系统安装通过一次管理员授权依次卸载后台和客户端。个人安装保留单独安装的系统后台。卸载保留账号和设置。

配套卸载需要已安装版本的后台回退包。若向导提示缺少该包，可把原版 `Service.msi` 与 `Service.msi.minisig` 放进安装程序旁的 `rollback` 目录，或使用 Windows 的独立卸载项。`/uninstall` 仅支持交互使用，请单独传入。

### 产物与权限边界

Windows x64 开发包中的独立文件名为 `BitNet-0.3.7-windows-x64-Client.msi`、`BitNet-0.3.7-windows-x64-ClientMachine.msi` 和 `BitNet-0.3.7-windows-x64-Service.msi`。Setup 内部使用以下短文件名。

`Client.msi` 安装到当前用户 `%LOCALAPPDATA%\Programs\BitNet`，`ClientMachine.msi` 安装到 Program Files（与 Client 同一源文件，`Scope=perMachine`、`ALLUSERS=1`、安装相同文件），`Service.msi` 安装固定服务名 `BitNet`，身份为 `NT SERVICE\BitNet`，系统数据位于 `%ProgramData%\BitNet`。三者 ProductCode 与 UpgradeCode 各自独立；Setup 内嵌三个 MSI 及其签名，发行目录同时提供独立 MSI。个人数据位于 `%LOCALAPPDATA%\BitNet`，与程序文件分开。程序采用静态 CRT，不要求另装 VC++ 运行库。

开发分支的安装程序在确认组件、升级或修复后，先检查 Windows Installer 是否正忙，再请求关闭 BitNet。遇到错误 1618 时，等待其他软件安装完成，选择“重试”。选择“取消”会保留原有运行状态。静默安装遇到占用时直接返回 1618。

**开发分支（未发版）**：如果其他安装抢先进入执行阶段，BitNet 会尝试恢复已更改的组件、设置和后台运行状态。错误提示中的 `Report` 指向恢复记录，`Log` 指向对应组件的 MSI 详细日志。以管理员身份执行的日志位于 `%ProgramData%\BitNetMaintenance\logs`，普通用户日志位于 `%LOCALAPPDATA%\BitNet\maintenance\logs`。日志可能含本机用户名和路径，分享前请核对内容。

开发分支的 MSI 跳过创建系统还原点，保留 Windows Installer 事务回滚。安装器通过固定的 `bitnet-maint` 动作检查、安装和完成设置，详见[安装维护与签名更新](dev/UPDATES.md)。

**开发分支（未发版）**：升级保留账号、设置、历史与启动项。安装器校验现有设置，备份原文件后移除已删除字段与未知键。中断后重装时，安装器会保留有效的当前设置，并在原目录单独保存中断时的备份。普通升级拒绝降级。

开发分支的 Setup 会跳过签名、产品或版本不匹配的旧回退包，并在完成页提示受影响的组件。若找到匹配副本，仍可自动回退。只有不匹配的副本时继续安装，相关组件在本轮安装期间缺少自动回退能力。完全缺少旧包且安装包中也没有与已装产品完全匹配的副本时，预检会提示补齐旧包。即将安装的 MSI 必须通过验签、产品和版本检查。

```powershell
# 静默安装为个人模式（无需管理员）
.\BitNetSetup-0.3.7-windows-x64.exe /S /MODE=user

# 静默安装为系统后台模式（调用者需已具备管理员权限）
.\BitNetSetup-0.3.7-windows-x64.exe /S /MODE=service
```

标准退出码 0 表示成功，3010 表示需要重启；服务步骤失败时返回失败码，已安装的客户端保留。

命令行程序未写入全局 PATH。可在 PowerShell 使用 `& "$env:LOCALAPPDATA\Programs\BitNet\bitnet-cli.exe" status`，或进入安装目录运行 `.\bitnet-tui.exe`。免安装 ZIP 提供同一组程序、许可文本及已签名的离线服务缓存；默认数据仍在 AppData。需要独立数据目录时，在启动前把 `BITNET_DATA_DIR` 设为绝对路径，只影响个人模式。

系统后台的凭据用该服务身份的用户范围 DPAPI 加密，数据 ACL 只允许服务身份、SYSTEM 与 Administrators。客户端与后台各自有独立的 ProductCode、UpgradeCode 与文件组件；卸载程序默认不删除账号数据。

`Client.msi` 内缓存 `packages/Service.msi` 和 `Service.msi.minisig`，离线可启用服务。维护工具用编译公钥验证缓存，提权后复制到管理员保护的暂存目录再次验证，再调用系统 MSI。不可用、损坏或缺少签名时拒绝安装。

**开发分支（未发版）维护命令**：客户端修复可在 Windows 已安装应用中选择修复，或执行 `msiexec /fa Client.msi /qn /norestart`。后台维护统一使用：

```powershell
bitnet-maint --scope system --action repair --interactive
bitnet-maint --scope system --action service-remove --interactive
```

**开发分支（未发版）卸载与回退说明**：卸载默认保留数据；显式 `--purge` 才请求删除对应应用数据。客户端完整卸载会在当前用户上下文删除固定两项 BitNet 启动值；重大版本升级保留这些值及用户设置。直接 MSI 默认阻止降级，只有经过验签的显式回退维护计划传入固定 `BITNET_ALLOW_DOWNGRADE=1`。Windows Installer 自带的恢复动作表存在上游已知限制；正常 NSIS/GUI 维护路径另以 SCM 原生接口设置恢复动作，直接安装 Service MSI 的实际恢复行为仍需虚拟机验收。

## Linux

Full 的 DEB 基线为 Ubuntu 22.04 amd64/arm64（systemd 249）。`bitnet-core` 提供后台、CLI 和维护工具，0.2.8 起同时提供 TUI 和 Web 日志查看器。`bitnet-gui` 提供桌面界面和托盘，依赖同版本 core。已安装两个包的机器请一并升级或回退。

```sh
sudo apt install ./bitnet-core_<版本>_<架构>.deb ./bitnet-gui_<版本>_<架构>.deb
```

core 首装时生成 32 字节 `/etc/bitnet/masterkey`（root:root、0600），修复与升级保留原密钥。系统服务以 DynamicUser 运行，使用 AES-256-GCM 加密账号库。服务成功打开账号库、解密现有记录并建立控制连接后进入就绪状态。

开发工作流提供 `bitnet-core_<版本>-legacy1_<架构>.deb`，可选 amd64、arm64、i386，用于 systemd 237 起的隔离验证。Ubuntu 18.04 和 20.04 由特权助手暂存主密钥，停服时 systemd 清理。支持 `LoadCredential=` 的环境走原生交付。Legacy DEB 由用户手动升级，与 Full 的 `bitnet-gui` 冲突。详细验证状态见 [凭据交付](dev/CREDENTIAL-DELIVERY.md)。

systemd 创建 `/run/bitnet` 为 0755；引擎创建 `control.sock` 为 0666，并按对端身份授权命令。目录不可由普通用户写入。此处没有 socket activation，避免与引擎重复绑定。

界面中的服务移除只停用服务与活动 unit，保留程序包、可信模板和账号数据以便重新启用；完整删除系统包仍需 `apt remove/purge`。DEB 的 purge 默认也保留账号密文及主密钥，只有明确的应用数据清理动作才删除对应数据。

Ubuntu 24.04 等支持 `LoadCredentialEncrypted=` 的系统可用 `systemd-creds --with-key=host encrypt` 生成加密文件，并通过 drop-in 为同一 `masterkey` 标识配置原生交付。保留离线恢复副本。包升级时会检查并按默认安装路径补齐缺失的主密钥文件。

个人模式解压后可在同一目录运行 `./bitnet-tui` 或 `./bitnet-cli`，Full 用户归档也提供 `./bitnet-gui`。Lite 开发归档名为 `bitnet-lite-<版本>-linux-<架构>.tar.gz`。目标为 glibc 2.27 的 amd64、arm64、i386（Pentium 4/SSE2）；i386 另在 Debian 12/glibc 2.36 测试。Lite 以静态 OpenSSL 提供 TLS。

保存个人账号需要 `libsecret-tools` 和已解锁的 Secret Service 提供程序，例如 GNOME Keyring 或启用 Secret Service 的 KeePassXC。缺少密钥环时，保存账号和依赖已保存账号的自动重连不可用。

## 其他安装方式

- [Windows 便捷模式](#windows-便捷模式)支持 `--silent` 启动至托盘。
- Linux AppImage 解压到用户私有数据目录的版本子目录，保障 GUI 退出后个人引擎和启动项仍可用。WSL 或无 FUSE 环境可使用 `--appimage-extract-and-run`。用 `--cli`、`--tui` 或 `--web` 进入对应程序，例如 `./BitNet.AppImage --cli status`。
- Linux RPM 将 GUI、CLI、TUI、Web 日志查看器与个人引擎安装至系统路径，需要 Fedora 等 RPM 发行版的桌面依赖和 Secret Service 提供程序。系统服务仍通过支持该路径的 DEB 分发。
- Cargo 安装面向具备平台编译依赖的个人模式。将所需程序安装到同一个 Cargo bin 目录。

```sh
cargo install --locked --git https://github.com/KJH-x/bitnet bitnet-runtime --bins
cargo install --locked --git https://github.com/KJH-x/bitnet bitnet-cli
cargo install --locked --git https://github.com/KJH-x/bitnet bitnet-gui
cargo install --locked --git https://github.com/KJH-x/bitnet bitnet-tui
cargo install --locked --git https://github.com/KJH-x/bitnet bitnet-web
```

Linux x86_64 和 aarch64 用户可执行 `nix run github:KJH-x/bitnet`。运行 TUI 或 Web 日志查看器时追加 `#tui` 或 `#web`。NixOS 或 Home Manager 的 flake 可分别导入 `inputs.bitnet.nixosModules.default` 或 `inputs.bitnet.homeManagerModules.default`。模块管理个人图形会话：

```nix
services.bitnet = {
  enable = true;
  autoStart = true;
  silentStart = true;
};
```

## macOS

DMG 内可拖拽 `BitNet.app` 运行个人模式。CLI、TUI 和 Web 日志查看器位于 App 的 `Contents/MacOS` 目录。需要开机无人值守时安装 DMG 内 Service PKG，安装器请求管理员授权。App 自带同一签名 Service.pkg 缓存；首装缺少维护 helper 时界面打开系统安装器，并提示完成安装后刷新，打开安装器不等于安装成功。Client.pkg 仅更新 App，Service.pkg 仅更新后台，个人模式更新不会顺带开启服务；完整组合 PKG 供明确选择完整安装时使用。

PKG 安装隐藏、禁止登录的 `_bitnet` 系统身份，后台 worker 使用该身份。按需 root Keychain broker 使用 launchd Sockets 激活，只有 root 或 `_bitnet` 可取得应用主密钥；普通用户仅通过管理 IPC 修改共享账号，不能取回密码。broker 每次启动先准备开机后重建的 `/var/run/bitnet`，再访问 System.keychain。维护模板与 helper 位于 root 控制的 `/Library/PrivilegedHelperTools`。

macOS Keychain 无交互解锁、应用签名 ACL、broker 启动、升级后访问和重启尚未真机验收。当前按免费分发约束使用项目 Minisign，可选自持代码签名；首次运行可能需要在 macOS 隐私与安全性中手动允许，Minisign 不会自动获得 Gatekeeper 信誉。构建成功不等于无人值守验证通过。Developer ID 与公证只是未来可选渠道。

## 安全恢复边界

密钥或凭据损坏时，账号密文保留，界面应提示重新录入或修复。服务已安装但不可用时不能悄悄启用个人引擎争抢认证。账号库、配置与程序升级分别受权限控制。共享管理 IPC 不返回已保存密码。

`BITNET_DATA_DIR` 只覆盖个人数据位置，可用于便携或隔离测试；系统服务绝不接受此覆盖。测试目录应位于项目 `.local/` 或 `target/`。
