# 文档索引

本目录只放**当前有效**的文档；历史材料已移出仓库（见文末「历史记录」）。改动代码后，同步更新受影响的文档，并跑一遍文末的清单。

开发分支的[账号接替规则](dev/FRONTENDS.md#按网关用量自动切换账号)和[发布页验收](dev/RELEASE.md#github-发布页验收)分别记录功能与发行条件。

Windows 的[便捷模式](INSTALL.md#windows-便捷模式)列出单文件版、Setup 与完整 ZIP 的选择方法。[客户端识别](dev/FRONTENDS.md#windows-便捷模式)和[打包校验](dev/RELEASE.md#windows-便捷模式校验)说明开发分支的实现范围。

定位 0.3.7 时，先看[验证结果与实机待办](dev/STATUS.md)，再按需查看[桌面交互](dev/UI-030-LAYOUT.md)、[平台范围](dev/PLATFORM-PARITY.md)和[签名与发布](dev/RELEASE.md)。

每项修改按[开发与验收原则](dev/STATUS.md#开发与验收原则)记录行为、影响和验证结果。下一次公开发布须在下载表后注明[兼容性政策](dev/RELEASE.md#兼容性说明)。

## 面向使用者与运维

| 文档 | 内容 |
| --- | --- |
| [`INSTALL.md`](INSTALL.md) | 安装、安装模式（为所有人 / 仅自己）、安装器页面流程、三个 Windows MSI、静默部署、升级与修复、卸载、产物命名与校验 |
| [`LICENSES.md`](LICENSES.md) | 项目许可、网关注解、第三方依赖与字体许可（生成器说明） |

## 开发文档（`dev/`）

| 文档 | 内容 | 维护时机 |
| --- | --- | --- |
| [`dev/ARCHITECTURE.md`](dev/ARCHITECTURE.md) | 架构与安全边界：进程模型、统一接口、网络与凭据、本地通信、发布原则，以及各 crate 的**关键接口契约** | 进程/模块边界、接口签名、安全约束变化时 |
| [`dev/UI-030-LAYOUT.md`](dev/UI-030-LAYOUT.md) | 桌面看板、紧凑面板与等待动画 | 桌面布局或数据源变化时 |
| [`dev/FRONTENDS.md`](dev/FRONTENDS.md) | GUI / TUI / CLI / Web 四个前端的职责、交互与生命周期、绘制后端 | 页面结构、按键、前端行为变化时 |
| [`dev/RELEASE.md`](dev/RELEASE.md) | 构建、签名与分发：版本策略、打包脚本、产物命名、Minisign 与校验、平台产物 | 每次发包；版本号与产物名必须与此处一致 |
| [`dev/UPDATES.md`](dev/UPDATES.md) | 安装维护与签名更新：维护动作清单、离线包验签、更新清单、回滚 | 维护动作或更新流程变化时 |
| [`dev/PLATFORM-PARITY.md`](dev/PLATFORM-PARITY.md) | 平台与发行对照：Windows / Linux / macOS 的实现差异与验证状态矩阵 | 支持范围或平台实现变化时 |
| [`dev/FEATURE-MATRIX.md`](dev/FEATURE-MATRIX.md) | 能力覆盖矩阵与验证快照（基线注在文首） | 能力增删时；只作快照，不替代实机验收 |
| [`dev/STATUS.md`](dev/STATUS.md) | 实现与验收状态：按版本时间序的证据、门禁数字、未验证项 | **每次发包必写一段** |
| [`dev/CREDENTIAL-DELIVERY.md`](dev/CREDENTIAL-DELIVERY.md) | Linux 系统凭据交付、文件权限、服务就绪与隔离验证 | 凭据交付方式或 systemd 基线变化时 |
| [`dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md`](dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md) | 计划中的加密诊断包：检查项、导出流程、加密封装 | 计划状态变化时 |

## 历史记录（已移出仓库跟踪）

以下文档反映当时状态，不再随代码更新。它们保留在本机 `.local/docs-archive-20261206/`，仓库内的最后快照见 git 提交 `416d776`（链接均已指向该提交）：

| 文档 | 原内容 |
| --- | --- |
| `GUI.md` | 旧版 GUI 说明（Iced 0.14 / tiny-skia 时期），已并入 `dev/FRONTENDS.md` |
| `GUI-SMOKE.md` | 一次性的图形冒烟检查步骤 |
| `WINDOWS-FIRST-INSTALL-FEEDBACK.md` | 2026-11-16 的首次 Windows 安装反馈汇总 |
| `WINDOWS-UI-PREVIEW.md` | 早期界面预览说明 |
| `MYGO-UI-EVALUATION-2026-11-11.md` | 第三方 UI 评估记录 |
| `LIVE-READONLY-2026-10-31.md` | 2026-10-31 的只读现场核查 |
| `REQUIREMENTS.original.zh-CN.md` | 原始需求基线（200 个 ID），`dev/FEATURE-MATRIX.md` 引用的历史来源 |
| `build-source-provenance.json` | 2026-10-27 的构建来源快照 |
| `validation-2026-10-27.json` / `validation-2026-10-31.json` | 历史验证快照 |
| `DESIGN-AND-PROGRESS.md` | 项目介绍初稿（本地未跟踪文件）；目标与产品决策已并入根 `README.md`，排障设计已并入 `dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md` |
| `COMPATIBILITY-FINDINGS.md` | 2026-12-06 本地调查初稿，相关结论并入平台矩阵、凭据交付和验收状态 |
| `CREDENTIAL-DELIVERY-before-implementation.md` | Linux 双路径凭据交付实现前的设计稿 |
| [0.2.7 及更早的验收状态](https://github.com/KJH-x/bitnet/blob/1ac08a2e3298c2212d1b5e4ad870205518cbdb1e/docs/dev/STATUS.md) | 当前版本的验收状态集中在 `dev/STATUS.md`。旧版记录另存于本机 `.local/docs-archive-20261211/`。 |

## 每轮发包前的文档同步清单

推送标签前先执行[GitHub 发布页验收](dev/RELEASE.md#github-发布页验收)，核对中文下载表、跨版本变化矩阵、分发包白名单与签名范围。内部构建记录留在 CI 或本地归档。

用户要求「签名并推送」之前，逐条核对并在提交里说明改了哪些文档：

1. **版本号一致**：`Cargo.toml` 的 `version`、根 `README.md` 的版本表述、`dev/RELEASE.md` 的「当前源码版本」与输出目录示例、`dist/` 实际目录名。
2. **`dev/STATUS.md` 有新版本段**：包含门禁实际数字（`cargo test --locked --workspace` 的 passed/ignored 数、`iced_renderer` 项数）、打包产物与哈希前缀、以及**未验证项**。
3. **`INSTALL.md` 与实际产物一致**：安装模式、MSI 数量与文件名（Client / ClientMachine / Service）、静默参数、Setup 与 `bitnet-maint` 的交接方式。
4. **`dev/RELEASE.md` 证据段**：源码指纹、签名方式、产物清单、已失效的归档路径要么更新要么删除。
5. **`dev/PLATFORM-PARITY.md`**：基线版本与平台支持状态；`dev/STATUS.md` 只引用它，不重复写矩阵。
6. **`dev/FEATURE-MATRIX.md`**：新增/移除能力同步勾选，快照声明里的复核日期更新；它不承担“现状态”职责。
7. **`LICENSES.md` 与 `docs/licenses/`**：依赖变化后重跑 `scripts/generate-notices.py`，并确认 `upstream-provenance.json` 的名称/版本/提交与 `Cargo.lock` 一致。
8. **链接自检**：`README.md`、本文件、`docs/*.md`、`docs/dev/*.md` 中的相对链接都能打开；指向已归档文件的链接必须使用 `416d776` 的绝对地址。
9. **`dev/CREDENTIAL-DELIVERY.md`**：systemd 最低版本、双路径实现状态、helper 与 unit 的实际内容是否与代码一致；凭据失败时是否仍然报告就绪。
