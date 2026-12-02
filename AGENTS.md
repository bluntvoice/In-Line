# In Line 项目协作规则

本文件适用于仓库根目录及全部子目录。执行任务时同时遵守用户机器上的全局 `AGENTS.md`；本文件只补充 In Line 项目约束。

## 1. 产品与文档来源

- 修改功能前，先阅读对应的 `docs/prd/*.md`，不得把 PRD 中“本版本不包含”或“后续可评估”内容当作当前需求实现。
- 功能、安装、更新或发布行为发生变化时，同步检查 `README.md`、`CHANGELOG.md`、`RELEASE_NOTES.md` 和对应 PRD 是否需要更新。
- 当前关键 PRD：
  - `docs/prd/work-calendar.md`：工作日历是基于真实历史的只读回顾视图，不是未来排期工具。
  - `docs/prd/app-update.md`：只有用户主动检查时访问 GitHub；只接受正式 Release，并强制校验 GitHub Asset 的 SHA-256 digest。
  - `docs/prd/release-testing.md`：开发构建、预发布和正式发布必须分层，开发安装包不得污染 Release。
  - `docs/prd/backup-restore.md`：备份导入采用一步校验与非破坏性恢复，结果必须可见、可跳转、可重试。

## 2. Git 与任务边界

- 开始前检查当前分支、`git status`、本地 `HEAD` 与 `origin/main`；同步只允许安全快进，存在未提交改动时先说明并保护改动。
- “同步到本地”不包含提交、推送、打 Tag 或创建 Release。
- “提交代码到 GitHub”仅表示检查范围、提交并推送当前分支；不得推断为创建 Tag、GitHub Release 或上传安装包。
- 禁止未经明确授权执行强制推送、硬重置、清理未跟踪文件或覆盖用户改动。
- 后续 v0.5.0 限定开发以 `codex/v050-f1-f2-f3` 上的产品验收提交 `786395b5352a2f76473198706583887a59bd3d7c` 和 Git tree `568fc0a80012af6cafadb70b8d764a49ee9ef0fb` 为默认起点。开始新需求时核对实际分支 HEAD、该基线及其后变更。纯文档提交可推进 HEAD，产品验收及 CI 仍按实际受验 SHA 记录。 [F4 限定开发基线](docs/prd/contact-department-association.md#阶段-4-r1-限定开发基线批准) [F1/F2/F3 历史基线](docs/prd/f1-f2-optimizations.md#阶段-4-r2-限定开发基线批准)
- F4 限定研发验收通过，附 T34 例外。T34 保留 FAIL，T36 保留 PARTIAL。回退必须先保全当前数据库及已提交数据，再准确配对旧程序与对应的迁移前备份。禁止历史 v8 程序直接使用 v16 数据库。F4 阶段 4-R2 和原阶段 4-R3 不启动，G00/I1 不解冻。后续功能和正式安装、真实数据迁移、合并及发布各需独立授权。 [例外与独立待办](docs/prd/contact-department-association.md#t34-限定例外与独立待办)

## 3. 版本与发布分层

- 版本号遵循 SemVer。测试 Release 仅使用 `-alpha.N`、`-beta.N`、`-rc.N`；不得使用 `test1`、`final`、`new` 等名称作为 Tag 或 Release 版本。
- 发布前确保以下版本一致：Git Tag、`package.json`、`package-lock.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/tauri.conf.json`。
- 开发构建：手动运行 `.github/workflows/dev-build.yml`，只生成短期 Actions Artifact，不创建 Tag 或 Release。
- Beta / RC：由标准预发布 Tag 触发 `.github/workflows/release.yml`，必须标记为 GitHub Pre-release，不进入应用内普通更新通道。
- 正式版本：由 `vMAJOR.MINOR.PATCH` Tag 触发，发布为 Latest；应用内检查更新只读取这一正式通道。
- 高风险改动（数据库迁移、更新机制、备份恢复、永久删除、安装器、MCP sidecar）原则上至少经过 Beta 或 RC。
- 同一版本号只能对应一个确定的发布二进制；发现问题时发布新 Patch，不得静默替换既有 Release Asset。

## 4. GitHub Actions 责任

- `.github/workflows/ci.yml`：验证 Push/PR，不生成可下载安装包。
- `.github/workflows/dev-build.yml`：手动生成开发 NSIS Artifact，不创建 Release。
- `.github/workflows/release.yml`：只由 Tag 触发；版本或测试不一致时必须失败；正式资产统一命名为 `In.Line_<version>_x64-setup.exe`，确保应用内更新器能够唯一选择并校验。
- 所有第三方 Actions 必须通过 `scripts/check-github-actions-runtime.ps1` 的运行时策略检查。

## 5. 本地验证

- Windows 命令使用全局规则指定的 PowerShell 7.6.4+ 与 UTF-8；本地 Tauri/NSIS 构建前确认 `cl.exe`、`link.exe` 和 `kernel32.lib` 来自 Visual Studio / Windows SDK。
- 常规代码改动至少运行：
  - `npm.cmd test`
  - `npm.cmd run build`
  - `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check`
  - `cargo test --locked --manifest-path src-tauri/Cargo.toml`
- 安装、更新、数据库迁移或 MCP 相关改动还应生成 NSIS 安装包，并实际验证安装/升级、旧数据库打开、用户数据保留、MCP sidecar 与安装包版本。
- 未执行的验证必须在交付说明中明确列出，不得把未验证结果描述为通过。

## 6. 发布确认

- 本地构建成功不等于授权发布。
- 提交、推送、Tag、Pre-release、正式 Release 分别属于独立动作；只执行用户明确授权的范围。
- 公开发布前，先向用户提供可编辑的 README / CHANGELOG / Release Notes 更新稿，并确认版本、发布层级和文案后再操作。

## 7. 原生 GUI 验收与证据保全

- 后续面向用户展示的合成测试样例原则上使用中文。事项标题、事项类型、对接部门、对接人、普通备注、父子事项、加急原因、统计与工作报告应贴近实际工作场景，全部采用合成数据。禁止使用真实业务资料或真实个人信息。底层协议字段、技术标识符、英文兼容性测试和有特殊测试目的的英文数据可沿用原样。
- 常规原生 GUI 验收优先最大化软件窗口后截图，尽可能完整显示当前界面、主要功能区域和实际验证结果。验证默认窗口尺寸、窗口恢复、窄窗口、最小尺寸、DPI 或其他窗口适配场景时，保留实际测试尺寸与缩放比例。
- 原始失败截图及相应日志应留档。禁止覆盖原图，禁止以裁切、拼接等处理掩盖缺陷。阶段 4-R2 及更早的验收截图、运行记录和测试样例保持原状。禁止为套用本规范补拍、重跑或追溯替换历史证据。本规范自后续实际验收开始执行。
