# Java Main 启动前编译 设计

## 背景与意图

Java Main 服务通过 `java -cp target/classes ...` 直接运行磁盘上已有的 class 文件，启动前不触发编译。用户修改代码后如果没有在 IDEA 里 Build，启动的仍然是旧版本代码。

Maven（`spring-boot:run`）、Cargo（`cargo run`）启动本身带编译，前端 dev server 有热更新，都不存在这个问题。

多模块项目还叠加一层：兄弟模块的 `target/classes` 会直接进入 classpath（见 `find_local_maven_module_classes`），所以只重编当前模块不够，上游模块改了也要重编。

目标：Java Main 服务每次启动都运行最新代码，用户不需要记住先编译。

## 方案

1. **每个服务一个开关「启动前编译」，Java Main 默认开（已选）**。启动、重启、分组启动、开机恢复都会先编译。改完代码点启动一定是新的，代价是每次启动多等编译耗时，想跳过时可以关掉开关。
2. 只加一个手动「编译」按钮。启动保持快，但忘了点还是会跑旧版本，没有解决「忘了编译跑旧版」的根因。
3. 开关和按钮都有。按钮属于额外范围，当前不需要。

## 行为

- `ServiceConfig` 新增字段 `compile_before_launch`（JSON 为 `compileBeforeLaunch`），`#[serde(default = "default_true")]`。老配置文件没有这个字段，读取后为 `true`，升级后自动生效。
- 只对 `service_kind = Spring` 且 `launch_type = JavaMain` 的服务生效。
- 启动流程（`start_service`）：状态置为 Starting，日志输出 "Compiling project..." → 运行 Maven 编译 → 失败则标记为 `FailureCategory::Compile` 并返回错误、不启动 → 成功后继续原有的 classpath 准备与进程启动。
- 重启、分组启动、开机恢复都经过 `start_service`，自动覆盖。
- 编译过程中点击停止：复用现有 helper 进程跟踪（`track_startup_helper_process`），Maven 进程被杀，状态回到 Stopped，不继续启动。
- 编译输出逐行写入服务日志（stdout 写入 `LogSource::Stdout`，stderr 写入 `LogSource::Stderr`），而不是等进程结束后一次性写入，编译失败时可以直接看到报错位置。
- 编译成功后日志输出 "Compilation finished."。

## 编译命令

- 在服务的工作目录运行 `mvn`，沿用设置里的 `-s <settings>` 和 `-Dmaven.repo.local=<repo>`。
- 参数固定包含 `-DskipTests` 和 `compile`，不带 `-q`，保留 Maven 自身的错误输出。
- 上游模块：从模块目录向上查找最近的、`<modules>` 中包含本模块的 `pom.xml`。
  - 找到：在该聚合根目录运行 `mvn -pl :<模块 artifactId> -am compile -DskipTests`，上游模块一起重编。
  - 未找到：在模块目录运行 `mvn compile -DskipTests`，并输出系统日志 "No aggregator POM found above this module. Only this module will be compiled."。
- 聚合根判定只处理 `<modules>` 里声明的目录名（含相对路径，例如 `app/web`），向上最多查 8 层，避免在磁盘根目录附近无限查找。

## UI

- 服务表单在 Java Main 启动方式下新增勾选项「启动前编译」（英文 "Compile before launch"），位于 JVM 参数附近。提示文案：「启动前执行 mvn compile，确保运行的是最新代码」。
- 保存时仅当 `serviceKind === 'spring' && launchType === 'java-main'` 时传该值，其余情况传 `false`。

## 非目标

- 不提供手动「编译」按钮。
- 不做增量判断，Maven 自身是增量的，没有改动时耗时很短。
- 不改动 Maven、Cargo、前端启动方式。
- 不支持 Gradle 项目。

## 测试

- Rust 单元测试覆盖：
  - `find_maven_aggregator_root`：能找到聚合根、能处理相对路径模块、找不到时返回 `None`。
  - `build_compile_args`：参数包含 `-pl`、`-am`、`compile`、`-DskipTests`。
- 前端测试覆盖表单字段默认值与保存 payload 的取值。

## 涉及文件

- `src-tauri/src/models.rs`：`ServiceConfig`、`SaveServiceInput` 新增字段。
- `src-tauri/src/runtime.rs`：`start_service` 中接入编译步骤。
- `src-tauri/src/runtime_support.rs`：新增聚合根查找与编译命令构造。
- `src-tauri/src/services.rs`、`src-tauri/src/tests.rs`：补齐新字段。
- `src/shared/models.ts`、`src/renderer/features/services/service-forms.ts`、`src/renderer/App.tsx`：表单字段与文案。
