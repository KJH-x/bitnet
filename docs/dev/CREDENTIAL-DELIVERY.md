# Linux 系统凭据与服务就绪

Full DEB 以 systemd 249 为最低版本。Legacy 候选包 `bitnet-core_<版本>-legacy1_<架构>.deb` 以 systemd 237、glibc 2.27 为最低版本，静态链接 OpenSSL。它使用 Debian 版本 `<版本>~legacy1`，可选 amd64、arm64、i386。两种 DEB 共用同一 unit。个人 Lite 归档使用桌面 Secret Service。

## 交付路径

| 环境 | 引擎读入的主密钥 | 暂存 |
| --- | --- | --- |
| systemd 注入 `CREDENTIALS_DIRECTORY` | `$CREDENTIALS_DIRECTORY/masterkey` | systemd 原生交付 |
| Ubuntu 18.04 / 20.04 的 systemd 237 / 245 | `/run/bitnet/credentials/masterkey` | 服务启动前暂存，停服时自动清理 |

unit 使用 `ExecStartPre=!/usr/libexec/bitnet/bitnet-credential-helper`。`!` 让助手保留 root 身份并继续受 unit 的文件系统和进程约束。引擎以 DynamicUser 身份运行。237 会忽略未知的 `LoadCredential=` 且不传递 `RUNTIME_DIRECTORY`，因此助手和引擎使用固定的运行时目录。249 等原生交付环境由引擎读取、验证实际凭据，文件无效即退出。升级 OS 后由 systemd 提供原生路径。

## 文件与权限

| 文件 | 约束 |
| --- | --- |
| `/etc/bitnet` | root:root，0700 |
| 主密钥 `/etc/bitnet/masterkey` | root:root，0600，单链接普通文件，32 字节。DEB 初次配置时生成，升级和修复沿用 |
| `/run/bitnet` | 由 systemd 创建，服务所有，0755 |
| `/run/bitnet/credentials` | 0700，动态服务身份所有 |
| 暂存 `masterkey` | 0400，动态服务身份所有，32 字节，停服随 RuntimeDirectory 清理 |
| `/usr/libexec/bitnet/bitnet-credential-helper` | root:root，0755，零参数。安装与修复同时核验助手和 unit 的归属 |

助手逐级打开固定目录，拒绝符号链接、多链接文件和错误权限。暂存使用同目录独占文件，写入、设置权限及属主并同步后原子替换。内存中的临时密钥使用后清零。系统账号库格式仍为 AES-256-GCM。

## 就绪与维护

Linux 系统服务依次读取主密钥、解密并验证已有账号库、启动控制 IPC，然后向 systemd 发送 `READY=1`。首次安装的空库可就绪。密钥错误、账号库损坏或 IPC 无法监听会结束进程。unit 设有失败重启上限。

DEB 配置先核验引擎、凭据助手、unit 和模板的文件类型、属主、权限及链接数，再比对 unit 与模板内容。通过预检后，清理中断配置留下的私有密钥暂存文件，沿用或生成主密钥，最后通知 systemd。安装与维护兼容合并和未合并的 `/usr` 布局。DEB 升级仅重启正在运行的服务，沿用原有开机启动和手动停服状态。

[凭据实现](../../crates/bitnet-platform/src/linux_credentials.rs) · [服务定义](../../installers/linux/bitnet.service) · [DEB 配置](../../installers/linux/postinst)

## 实测记录

以下为 2026-12 开发阶段在隔离环境对 Bionic/Jammy 构建的验证结果，适用于 legacy-system 开发 DEB 与 Full 开发验证，不代表当前发行包或隔离虚拟机的实机验收状态；当前汇总见[实现与验收状态](STATUS.md)。

在隔离的 Ubuntu 18.04（systemd 237）和 20.04（245）运行 Bionic 构建的实际引擎与助手。空库启动和 IPC、暂存权限、普通用户访问限制、停启清理、账号库解密与密文保留通过。缺密钥、权限错误、长度错误、错误密钥、损坏账号库和 IPC 拒绝均在就绪前失败。

Ubuntu 22.04（249）验证了原生凭据交付、停启后的账号解密和同组故障用例。以 drop-in 改用其他原生密钥文件、移除默认源后，服务仍可用原生路径启动。

Linux 单测覆盖暂存密钥的原子替换与替换失败后的清理。隔离的 DEB 脚本测试覆盖拒绝缺失组件或不一致的 unit、清理中断遗留的密钥文件，以及沿用原密钥。实际发行包的首装、回退与系统重启在独立虚拟机验收。[实现与验收状态](STATUS.md)
