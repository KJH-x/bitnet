# 安装与维护

0.2.9 的 GitHub Release 资产使用 `SHA256SUMS` 和 `SHA256SUMS.minisig2` 统一验签。先用 Minisign 2.0.0 与 [项目公钥](bitnet-release.minisign2.pub) 验证清单，再比对下载文件的 SHA-256。

已有开发包与各平台的隔离安装记录见 [实现与验收状态](dev/STATUS.md)。

## Windows

普通用户运行 `BitNetSetup-<版本>-windows-<架构>.exe`。安装器以普通用户权限启动，只有系统后台相关动作才逐次请求管理员授权。

### 安装模式

| 模式 | 静默参数 | 结果 |
| --- | --- | --- |
| 为所有人安装（推荐） | `/MODE=service` | per-machine 客户端与系统后台服务；Windows 登录前即可连网；系统动作按次授权 |
| 仅为自己安装（公用电脑适用） | `/MODE=user` | per-user 客户端与个人引擎；登录 Windows 后才能连网；不注册服务 |

首装时在模式页选择，之后可在界面的「后台服务」页启用或移除系统后台。静默安装必须显式给出 `/MODE`，省略时以状态码 2 退出；`/MODE` 与已安装模式不一致时安装器拒绝继续，并提示应使用的值。

### 页面流程

新装：欢迎 → 安装模式 → 组件确认（只读，说明当前模式必须或无需系统后台）→ 复制文件 → 完成。

已有安装：欢迎 → 升级或修复确认（显示已装版本与安装包版本）→ 发现运行实例时的进程确认 → 复制文件 → 完成。升级与修复跳过模式页和组件页，沿用已安装模式。

完成页默认勾选全部选项：打开界面、启动后台服务（仅系统后台模式）、开机自启、添加桌面快捷方式。开机自启在系统后台模式下设置服务启动类型，在个人模式下设置当前用户的登录启动项，界面不区分这两种情况。静默安装不打开界面，其余完成动作照常执行。发现运行实例时先列出将被关闭的进程，确认后由安装器关闭再替换文件；涉及其他登录会话的图形前端时，安装器在停止前说明该会话无法自动恢复。

### 产物与权限边界

Windows x64 开发包中的独立文件名为 `BitNet-0.3.3-windows-x64-Client.msi`、`BitNet-0.3.3-windows-x64-ClientMachine.msi` 和 `BitNet-0.3.3-windows-x64-Service.msi`。Setup 内部使用以下短文件名。

`Client.msi` 安装到当前用户 `%LOCALAPPDATA%\Programs\BitNet`，`ClientMachine.msi` 安装到 Program Files（与 Client 同一源文件，`Scope=perMachine`、`ALLUSERS=1`、安装相同文件），`Service.msi` 安装固定服务名 `BitNet`，身份为 `NT SERVICE\BitNet`，系统数据位于 `%ProgramData%\BitNet`。三者 ProductCode 与 UpgradeCode 各自独立；Setup 内嵌三个 MSI 及其签名，发行目录同时提供独立 MSI。个人数据位于 `%LOCALAPPDATA%\BitNet`，与程序文件分开。程序采用静态 CRT，不要求另装 VC++ 运行库。

安装、升级和修复由固定维护动作执行，安装器本身不直接调用 `msiexec` 提权：预检用只读的 `bitmaint --scope user --action setup-probe` 取已装版本、组件、运行实例与服务状态，安装阶段用 `setup-install --mode user|service`，完成阶段用 `setup-finish --mode … --desktop/--launch/--autostart/--start-service`。动作清单与其他维护命令见 [安装维护与签名更新](dev/UPDATES.md)。

升级保留账户、设置、历史与启动项。升级前安装器把旧配置按当前字段白名单规整：保留有效字段，丢弃已删除字段与未知键，并在回退副本中保留原字节；缺少本次涉及的前版安装包时停在预检。降级需要显式回退计划，普通升级路径拒绝较旧版本。

```powershell
# 静默安装为个人模式（无需管理员）
.\BitNetSetup-0.3.3-windows-x64.exe /S /MODE=user

# 静默安装为系统后台模式（调用者需已具备管理员权限）
.\BitNetSetup-0.3.3-windows-x64.exe /S /MODE=service
```

标准退出码 0 表示成功，3010 表示需要重启；服务步骤失败时返回失败码，已安装的客户端保留。

命令行程序未写入全局 PATH。可在 PowerShell 使用 `& "$env:LOCALAPPDATA\Programs\BitNet\bitctl.exe" status`，或进入安装目录运行 `.\bitnet-tui.exe`。免安装 ZIP 提供同一组程序、许可文本及已签名的离线服务缓存；默认数据仍在 AppData。需要独立数据目录时，在启动前把 `BITNET_DATA_DIR` 设为绝对路径，只影响个人模式。

系统后台的凭据用该服务身份的用户范围 DPAPI 加密，数据 ACL 只允许服务身份、SYSTEM 与 Administrators。客户端与后台各自有独立的 ProductCode、UpgradeCode 与文件组件；卸载程序默认不删除账号数据。

`Client.msi` 内缓存 `packages/Service.msi` 和 `Service.msi.minisig`，离线可启用服务。维护工具用编译公钥验证缓存，提权后复制到管理员保护的暂存目录再次验证，再调用系统 MSI。不可用、损坏或缺少签名时拒绝安装。

客户端修复可在 Windows 已安装应用中选择修复，或执行 `msiexec /fa Client.msi /qn /norestart`。后台维护统一使用：

```powershell
bitmaint --scope system --action repair --interactive
bitmaint --scope system --action service-remove --interactive
```

卸载默认保留数据；显式 `--purge` 才请求删除对应应用数据。客户端完整卸载会在当前用户上下文删除固定两项 BitNet 启动值；重大版本升级保留这些值及用户设置。直接 MSI 默认阻止降级，只有经过验签的显式回退维护计划传入固定 `BITNET_ALLOW_DOWNGRADE=1`。Windows Installer 自带的恢复动作表存在上游已知限制；正常 NSIS/GUI 维护路径另以 SCM 原生接口设置恢复动作，直接安装 Service MSI 的实际恢复行为仍需虚拟机验收。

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

个人模式解压后可在同一目录运行 `./bitnet-tui` 或 `./bitctl`，Full 用户归档也提供 `./bitnet-gui`。Lite 开发归档名为 `bitnet-lite-<版本>-linux-<架构>.tar.gz`。目标为 glibc 2.27 的 amd64、arm64、i386（Pentium 4/SSE2）；i386 另在 Debian 12/glibc 2.36 测试。Lite 以静态 OpenSSL 提供 TLS。

保存个人账号需要 `libsecret-tools` 和已解锁的 Secret Service 提供程序，例如 GNOME Keyring 或启用 Secret Service 的 KeePassXC。缺少密钥环时，保存账号和依赖已保存账号的自动重连不可用。

## 其他安装方式

- Windows 的 `BitNetPortable-<版本>-windows-<架构>.exe` 双击运行，在当前用户的本地应用数据目录展开独立引擎与桌面程序。支持 `--silent`。需要离线系统服务时使用安装器或完整 ZIP。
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
