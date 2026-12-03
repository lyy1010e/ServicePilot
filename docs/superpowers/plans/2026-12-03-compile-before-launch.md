# Java Main 启动前编译 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Java Main 服务每次启动前自动执行 Maven 编译，保证运行的是最新代码。

**Architecture:** `ServiceConfig` 增加 `compile_before_launch` 字段（默认 `true`）。`start_service` 在准备 classpath 之前插入编译步骤：有聚合根时在聚合根运行 `mvn -pl :<artifactId> -am compile -DskipTests`，否则在模块目录运行 `mvn compile -DskipTests`。输出逐行写入服务日志，失败时标记 `FailureCategory::Compile` 并中止启动。编译相关逻辑集中在新文件 `compile.rs`。

**Tech Stack:** Rust（Tauri 2、tokio）、React 19、TypeScript、Vitest、cargo test。

**Spec:** `docs/superpowers/specs/2026-12-03-compile-before-launch-design.md`

## Global Constraints

- 字段名：Rust `compile_before_launch`，JSON/TS `compileBeforeLaunch`，默认 `true`。
- 仅当 `service_kind = Spring` 且 `launch_type = JavaMain` 时生效。
- 编译命令固定使用 `mvn`，沿用设置里的 `-s` 与 `-Dmaven.repo.local=`，固定包含 `-DskipTests` 和 `compile`，不带 `-q`。
- 聚合根查找向上最多 8 层，只匹配 `<modules>` 中声明的目录名或相对路径，忽略 XML 注释里的 `<modules>`。
- 日志文案（system，英文）：`Compiling project...`、`Compilation finished.`、`No aggregator POM found above this module. Only this module will be compiled.`、`No pom.xml found. Skipping compilation.`；失败消息 `Compilation failed. See service logs for details.`。
- 不提供手动「编译」按钮，不做增量判断，不改 Maven / Cargo / 前端启动方式。

## Review Focus

1. 服务目录没有 `pom.xml`：跳过编译并打系统日志，不让 Maven 报错卡住启动（Task 2）。
2. 模块自身就是聚合根：`-pl` 指向自己无意义，退回在自身目录运行整项目编译（Task 1）。
3. `<modules>` 只出现在 XML 注释里：不算聚合根（Task 1）。
4. 设置项为空：不产生空的 `-s` 或 `-Dmaven.repo.local=`（Task 1）。
5. 老配置缺字段：读取为 `true`（Task 1）。

---

### Task 1: 模型字段、编译计划与命令构造

**Files:**
- Modify: `src-tauri/src/models.rs`、`src-tauri/src/services.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/tests.rs`
- Create: `src-tauri/src/compile.rs`

**Interfaces:**
- `ServiceConfig.compile_before_launch: bool`（`#[serde(default = "default_true")]`），`SaveServiceInput.compile_before_launch: Option<bool>`
- `pub(crate) fn should_compile_before_launch(service: &ServiceConfig) -> bool`
- `pub(crate) enum CompilePlan { Aggregator { root: PathBuf, artifact_id: String }, Module, NoPom }`
- `pub(crate) fn resolve_compile_plan(module_dir: &Path) -> CompilePlan`（同步读盘）
- `pub(crate) fn compile_command_args(settings: &AppSettings, plan: &CompilePlan) -> Vec<String>`
- `pub(crate) fn compile_working_dir<'a>(module_dir: &'a Path, plan: &CompilePlan) -> &'a Path`

**Steps:**
1. 写失败测试（`tests.rs`）：老配置缺字段读为 `true`；只有 Spring + JavaMain 且开关为真才返回真；模块目录无 `pom.xml` 返回 `NoPom`；模块自身含 `<modules>` 返回 `Module`；最近一层声明本模块的目录为聚合根并带出模块 artifactId；`<module>./application</module>` 也能匹配；`<modules>` 在注释里不算；设置项为空时参数恰为 `["-DskipTests", "compile"]`，有值时含 `-s`、路径、`-Dmaven.repo.local=...`，聚合根时含 `-pl`、`:application`、`-am`。
2. 运行 `cargo test --manifest-path src-tauri/Cargo.toml`，确认编译失败。
3. 实现：两个结构体加字段并补齐 `services.rs` 的 4 处构造（导入路径填 `true`，`normalize_service` 用 `unwrap_or(true)`）；新建 `compile.rs` 并在 `lib.rs` 注册模块。聚合根查找从模块父目录向上最多 8 层，去掉 XML 注释后用 `extract_maven_modules`，条目按路径拼接后与模块目录比较；模块 artifactId 用 `extract_first_maven_artifact_id`。
4. 运行测试，确认全部通过。
5. 提交 `feat: add compileBeforeLaunch config and Maven compile plan`。

---

### Task 2: 启动流程接入编译

**Files:**
- Modify: `src-tauri/src/compile.rs`、`src-tauri/src/runtime.rs`（`start_service`，classpath 准备之前）、`src-tauri/src/common.rs`

**Interfaces:**
- `ServicePilotBackend::compile_before_launch(&self, service_id: &str, service: &ServiceConfig, settings: &AppSettings) -> BackendResult<bool>`：返回 `Ok(true)` 可继续启动，`Ok(false)` 已被用户取消，`Err` 编译失败（已标记 `FailureCategory::Compile`）。
- `pub(crate) fn compilation_failed_message() -> String`

**Steps:**
1. 写失败测试：`compilation_failed_message()` 等于约定文案；`resolve_compile_plan` 对无 `pom.xml` 的目录返回 `NoPom`（保证跳过分支可达）。
2. 运行测试，确认编译失败。
3. 实现 `compile_before_launch`：`NoPom` 时打 `No pom.xml found. Skipping compilation.` 并返回 `Ok(true)`；否则 `mark_project_preparing(service_id, "Compiling project...")`，`Module` 时打无聚合根提示；在 `compile_working_dir` 下用 `prepare_spawn_command` 构造 `mvn` 命令（环境为 `std::env::vars()` 叠加 `service.env`，stdout/stderr 为 `piped`，Windows 加 `CREATE_NO_WINDOW`），用现有 `run_startup_helper_command` 的模式启动但改成逐行读取输出并 `append_log`（stdout 进 `Stdout`，stderr 进 `Stderr`）。退出后失败则 `mark_process_failed(.., FailureCategory::Compile)` 并返回 `Err`；取消则 `log_startup_canceled` 并返回 `Ok(false)`；成功打 `Compilation finished.`。在 `start_service` 里 classpath 准备之前调用，返回 `false` 或 `Err` 时直接返回。
4. 运行测试，确认全部通过。
5. 提交 `feat: compile Java Main services before launch`。

---

### Task 3: 前端表单

**Files:**
- Modify: `src/shared/models.ts`、`src/renderer/features/services/service-forms.ts`、`src/renderer/App.tsx`
- Test: `src/renderer/features/services/service-forms.test.ts`

**Steps:**
1. 写失败测试：`buildServiceForm()` 的 `compileBeforeLaunch` 为 `true`；已有服务值为 `false` 时保留 `false`；勾选为默认值时不影响 `isSimpleDirectoryImportForm`。
2. 运行 `npx vitest run src/renderer/features/services`，确认失败。
3. 实现：`ServiceConfig` 加 `compileBeforeLaunch?: boolean`；表单状态加 `compileBeforeLaunch`；`App.tsx` 在 JVM 参数之后、`serviceKind === 'spring' && launchType === 'java-main'` 时渲染复选框，文案「启动前编译」/ "Compile before launch"，提示「启动前执行 mvn compile，确保运行的是最新代码」/ "Run mvn compile before launch so the service always starts from current code"；保存 payload 仅在该条件下传值，否则传 `false`。
4. 运行 `npm run lint && npm run test:unit`，确认通过。
5. 提交 `feat: add compile before launch option to service form`。
