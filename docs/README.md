# 文档索引

本目录保存**当前有效**文档与**计划未实施**文档；历史材料已移出仓库并收折到文末「历史记录」。下表的「状态」列区分适用版本：`当前有效` 表示与当前主线/开发分支相关，`历史快照` 表示只保留当时证据。开发分支改动、未发版标注与最新本地要求记录在 [实现与验收状态](dev/STATUS.md) 及 `.local/` 入口。

## 快速入口

| 主题 | 入口 |
| --- | --- |
| 当前状态单一入口 | [实现与验收状态](dev/STATUS.md)（已发布 / 开发分支已提交 / 工作区未提交 / 计划未实施 / 历史） |
| 已发布基线 | [v0.3.7 已发布基线与功能](dev/STATUS.md#v037-已发布基线与功能) |
| 开发分支已提交 | [开发分支（基线 019a433）](dev/STATUS.md#开发分支基线-019a433)；[账号接替规则](dev/FRONTENDS.md#按网关用量自动切换账号)、[便捷模式](INSTALL.md#windows-便捷模式) |
| 开发分支更新（未发版） | [开发分支更新 · 2026-12-30](dev/STATUS.md#开发分支更新--2026-12-30)；本地记录见 `.local/REVISIONS.md`、`.local/ipv6-policy-20261230/IPV6-POLICY-UNIFY-20261230.md`、`.local/title-case-20261230/TITLE-CASE-METADATA-20261230.md` |
| 计划未实施 | [三平台加密诊断包](dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md) |
| 本地 Owner 功能文档 | `C:\Users\NSLC\Downloads\htmls\BitNet-DevDoc\index.html`（网页主入口 `index.html`；仓库外本地未跟踪） |

Windows 的[便捷模式](INSTALL.md#windows-便捷模式)列出单文件版、Setup 与完整 ZIP 的选择方法，页内按 v0.3.7 与开发分支分栏。[客户端识别](dev/FRONTENDS.md#windows-便捷模式)和[打包校验](dev/RELEASE.md#windows-便捷模式校验)说明开发分支的实现范围；这两处属于开发分支（未发版）。

每项修改按[开发与验收原则](dev/STATUS.md#开发与验收原则)记录行为、影响和验证结果。下一次公开发布须在下载表后注明[兼容性政策](dev/RELEASE.md#兼容性说明)。

## 面向使用者与运维

| 文档 | 状态 | 内容 |
| --- | --- | --- |
| [`INSTALL.md`](INSTALL.md) | 当前有效；按 v0.3.7 已发布与开发分支未发版分栏 | 安装、安装模式（为所有人 / 仅自己）、安装器页面流程、三个 Windows MSI、静默部署、升级与修复、卸载、产物命名与校验 |
| [`LICENSES.md`](LICENSES.md) | 当前有效 | 项目许可、网关注解、第三方依赖与字体许可（生成器说明） |

## 开发文档（`dev/`）

| 文档 | 状态 | 内容 | 维护时机 |
| --- | --- | --- | --- |
| [`dev/STATUS.md`](dev/STATUS.md) | 当前状态单一入口 | 实现与验收状态：已发布基线、开发分支提交与未验证项、计划入口、历史附录 | **每次发包与重要改动必更新** |
| [`dev/ARCHITECTURE.md`](dev/ARCHITECTURE.md) | 当前有效；浏览器/IPv6 开发分支改动尚未发版 | 架构与安全边界：进程模型、统一接口、网络与凭据、本地通信、发布原则，以及各 crate 的**关键接口契约** | 进程/模块边界、接口签名、安全约束变化时 |
| [`dev/UI-030-LAYOUT.md`](dev/UI-030-LAYOUT.md) | 当前有效；v0.3.7 基线，开发分支与工作区改动标注状态 | 桌面看板、紧凑面板与等待动画 | 桌面布局或数据源变化时 |
| [`dev/FRONTENDS.md`](dev/FRONTENDS.md) | 当前有效；开发分支，专项改动标注未发版 | GUI / TUI / CLI / Web 四个前端的职责、交互与生命周期、绘制后端 | 页面结构、按键、前端行为变化时 |
| [`dev/RELEASE.md`](dev/RELEASE.md) | 当前有效发布流程；旧构建证据收折为历史附录 | 构建、签名与分发：版本策略、打包脚本、产物命名、Minisign 与校验、平台产物 | 每次发包；版本号与产物名必须与此处一致 |
| [`dev/UPDATES.md`](dev/UPDATES.md) | 当前有效；开发分支说明与历史验证记录分节 | 安装维护与签名更新：维护动作清单、离线包验签、更新清单、回滚 | 维护动作或更新流程变化时 |
| [`dev/PLATFORM-PARITY.md`](dev/PLATFORM-PARITY.md) | 当前有效；v0.3.7/开发分支逐项标注，0.2.x 矩阵为历史快照附录 | 平台与发行对照：Windows / Linux / macOS 的实现差异与验证状态 | 支持范围或平台实现变化时 |
| [`dev/CREDENTIAL-DELIVERY.md`](dev/CREDENTIAL-DELIVERY.md) | 当前有效；实测记录标注版本与日期范围 | Linux 系统凭据交付、文件权限、服务就绪与隔离验证 | 凭据交付方式或 systemd 基线变化时 |

## 计划文档（未实施）

| 文档 | 状态 | 内容 | 维护时机 |
| --- | --- | --- | --- |
| [`dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md`](dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md) | 计划中，暂不实施；不属于当前功能清单 | 计划中的加密诊断包：检查项、导出流程、加密封装 | 计划状态变化时 |

## 本地未跟踪入口

以下文件位于仓库忽略目录 `.local/`，不随仓库分发，是开发分支、验收证据和最新规划的实际入口：

| 路径 | 用途 |
| --- | --- |
| `.local/REVISIONS.md` | 当前要求清单与修订记录（含未提交改动勾选状态） |
| `.local/ipv6-policy-20261230/IPV6-POLICY-UNIFY-20261230.md` | IPv6 策略统一决策、验证与待验项 |
| `.local/title-case-20261230/TITLE-CASE-METADATA-20261230.md` | 软件元数据 Title Case 问题登记与处理 |
| `C:\Users\NSLC\Downloads\htmls\BitNet-DevDoc\index.html` | 面向 Owner 的功能验收文档网页主入口（`index.html`） |

## 历史记录（已移出仓库跟踪）

以下文档反映当时状态，不再随代码更新。它们保留在本机 `.local/archive/docs-archive-20261206/`、`.local/archive/docs-archive-20261211/` 或 `.local/archive/docs-archive-20261230/`，仓库内的最后快照见所注 git 提交（链接均已指向该提交）：

| 文档 | 状态 | 原内容 |
| --- | --- | --- |
| `dev/FEATURE-MATRIX.md` | 历史快照（2026-10-31 原始需求审查，非当前能力清单）；本机 `.local/archive/docs-archive-20261230/FEATURE-MATRIX.md` | V1.0 原始需求覆盖与验证矩阵；最后快照见 [019a433](https://github.com/KJH-x/bitnet/blob/019a4334eecd546c1cbd3254920de60067e7811f/docs/dev/FEATURE-MATRIX.md) |
| `GUI.md` | 历史快照；见 `416d776` | 旧版 GUI 说明（Iced 0.14 / tiny-skia 时期），内容已并入 `dev/FRONTENDS.md` |
| `GUI-SMOKE.md` | 历史快照；见 `416d776` | 一次性的图形冒烟检查步骤 |
| `WINDOWS-FIRST-INSTALL-FEEDBACK.md` | 历史快照；见 `416d776` | 2026-11-16 的首次 Windows 安装反馈汇总 |
| `WINDOWS-UI-PREVIEW.md` | 历史快照；见 `416d776` | 早期界面预览说明 |
| `MYGO-UI-EVALUATION-2026-11-11.md` | 历史快照；见 `416d776` | 第三方 UI 评估记录 |
| `LIVE-READONLY-2026-10-31.md` | 历史快照；见 `416d776` | 2026-10-31 的只读现场核查 |
| `REQUIREMENTS.original.zh-CN.md` | 历史基线；见 `416d776` | 原始需求基线（200 个 ID），`dev/FEATURE-MATRIX.md`（已归档快照）引用的历史来源 |
| `build-source-provenance.json` | 历史快照；见 `416d776` | 2026-10-27 的构建来源快照 |
| `validation-2026-10-27.json` / `validation-2026-10-31.json` | 历史快照；见 `416d776` | 历史验证快照 |
| `DESIGN-AND-PROGRESS.md` | 历史初稿（本地未跟踪文件） | 目标与产品决策见根 `README.md`，排障设计来源见计划文档 `dev/PLANNED-ENCRYPTED-DIAGNOSTICS.md` |
| `COMPATIBILITY-FINDINGS.md` | 历史调查（本地未跟踪文件） | 2026-12-06 调查初稿，相关结论已并入平台矩阵、凭据交付和验收状态 |
| `CREDENTIAL-DELIVERY-before-implementation.md` | 历史设计稿（本地未跟踪文件） | Linux 双路径凭据交付实现前的设计稿 |
| [0.2.7 及更早的验收状态](https://github.com/KJH-x/bitnet/blob/1ac08a2e3298c2212d1b5e4ad870205518cbdb1e/docs/dev/STATUS.md) | 历史快照 | 旧版验收状态；当前版本状态集中在 `dev/STATUS.md`，旧版记录另存于本机 `.local/archive/docs-archive-20261211/` |

## 每轮发包前的文档同步清单

推送标签前先执行[GitHub 发布页验收](dev/RELEASE.md#github-发布页验收)，核对中文下载表、跨版本变化矩阵、分发包白名单与签名范围。内部构建记录留在 CI 或本地归档。

用户要求「签名并推送」之前，逐条核对并在提交里说明改了哪些文档：

1. **版本号一致**：`Cargo.toml` 的 `version`、根 `README.md` 的版本表述、`dev/RELEASE.md` 的「当前源码版本」与输出目录示例、`dist/` 实际目录名。
2. **`dev/STATUS.md` 有新版本段**：按「已发布 / 开发分支已提交 / 工作区未提交 / 计划未实施 / 历史」分层放置；包含门禁实际数字（`cargo test --locked --workspace` 的 passed/ignored 数、`iced_renderer` 项数）、打包产物与哈希前缀、以及**未验证项**；不同基线的数字不得混写。
3. **`INSTALL.md` 与实际产物一致**：按 v0.3.7 已发布与开发分支未发版分栏标注安装模式、页面流程、MSI 数量与文件名（Client / ClientMachine / Service）、静默参数、Setup 与 `bitnet-maint` 的交接方式。
4. **`dev/RELEASE.md` 证据段**：源码指纹、签名方式、产物清单、已失效的归档路径要么更新要么删除；历史构建证据与当前发布条件分节。
5. **`dev/PLATFORM-PARITY.md`**：基线版本、逐行状态标签与平台支持状态；`dev/STATUS.md` 只引用它，不重复写矩阵；0.2.x 表只作历史快照。
6. **历史快照收折**：不再维护 `dev/FEATURE-MATRIX.md` 当前矩阵；确需存档新的审查快照时写入本机 `.local/archive/docs-archive-<日期>/`，并在「历史记录」表登记最后跟踪提交。`dev/STATUS.md` 的旧版本记录只进入历史附录。
7. **`LICENSES.md` 与 `docs/licenses/`**：依赖变化后重跑 `scripts/generate-notices.py`，并确认 `upstream-provenance.json` 的名称/版本/提交与 `Cargo.lock` 一致。
8. **链接自检**：`README.md`、本文件、`docs/*.md`、`docs/dev/*.md` 中的相对链接和章节锚点都能打开；指向已归档文件的链接必须使用最后跟踪提交的绝对地址。
9. **`dev/CREDENTIAL-DELIVERY.md`**：systemd 最低版本、双路径实现状态、helper 与 unit 的实际内容是否与代码一致；凭据失败时是否仍然报告就绪；实测记录标注版本与日期范围。
10. **状态与历史边界检查**：`docs/README.md` 状态列与实际版本一致；未提交/未发版行为在 `ARCHITECTURE.md`、`FRONTENDS.md`、`UI-030-LAYOUT.md` 与 `PLATFORM-PARITY.md` 中有标注；`PLANNED-ENCRYPTED-DIAGNOSTICS.md` 等未实施计划不列入当前功能。
