use super::*;
use crate::service_detection::extract_maven_modules;

/// How a Java Main service's Maven project is compiled before launch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CompilePlan {
    /// Run `mvn -pl :<artifactId> -am compile` in the aggregator that declares the
    /// module, so upstream modules in the dependency chain are recompiled too.
    Aggregator { root: PathBuf, artifact_id: String },
    /// Run `mvn compile` in the module directory itself.
    Module,
    /// The working directory has no pom.xml; there is nothing ServicePilot can compile.
    NoPom,
}

pub(crate) fn should_compile_before_launch(service: &ServiceConfig) -> bool {
    service.compile_before_launch
        && matches!(service.service_kind, ServiceKind::Spring)
        && matches!(service.launch_type, LaunchType::JavaMain)
}

pub(crate) fn resolve_compile_plan(module_dir: &Path) -> CompilePlan {
    let Some(module_pom) = read_pom(module_dir) else {
        return CompilePlan::NoPom;
    };
    let module_pom = strip_xml_comments(&module_pom);
    // A module that aggregates others has no meaningful `-pl` target for itself.
    if !extract_maven_modules(&module_pom).is_empty() {
        return CompilePlan::Module;
    }
    let Some(artifact_id) = extract_first_maven_artifact_id(&module_pom) else {
        return CompilePlan::Module;
    };

    for ancestor in module_dir.ancestors().skip(1).take(MAX_AGGREGATOR_SEARCH_DEPTH) {
        let Some(ancestor_pom) = read_pom(ancestor).map(|pom| strip_xml_comments(&pom)) else {
            continue;
        };
        let declares_module = extract_maven_modules(&ancestor_pom).into_iter().any(|entry| {
            same_directory(ancestor.join(entry.trim()).as_path(), module_dir)
        });
        if declares_module {
            return CompilePlan::Aggregator {
                root: ancestor.to_path_buf(),
                artifact_id,
            };
        }
    }

    CompilePlan::Module
}

pub(crate) fn compile_command_args(settings: &AppSettings, plan: &CompilePlan) -> Vec<String> {
    let mut args = Vec::new();
    let settings_file = settings.maven_settings_file.trim();
    if !settings_file.is_empty() {
        args.push("-s".to_string());
        args.push(settings_file.to_string());
    }
    let local_repository = settings.maven_local_repository.trim();
    if !local_repository.is_empty() {
        args.push(format!("-Dmaven.repo.local={local_repository}"));
    }
    args.push("-DskipTests".to_string());
    if let CompilePlan::Aggregator { artifact_id, .. } = plan {
        args.push("-pl".to_string());
        args.push(format!(":{artifact_id}"));
        args.push("-am".to_string());
    }
    args.push("compile".to_string());
    args
}

/// The system log line explaining what a `CompilePlan::Module` run will compile.
pub(crate) fn module_plan_notice(module_dir: &Path) -> &'static str {
    let is_aggregator = read_pom(module_dir)
        .map(|pom| !extract_maven_modules(&strip_xml_comments(&pom)).is_empty())
        .unwrap_or(false);
    if is_aggregator {
        "This module is an aggregator POM. The whole project will be compiled."
    } else {
        "No aggregator POM found above this module. Only this module will be compiled."
    }
}

/// The directory `mvn` runs in: the aggregator root when one was found, else the module.
pub(crate) fn compile_working_dir<'a>(module_dir: &'a Path, plan: &'a CompilePlan) -> &'a Path {
    match plan {
        CompilePlan::Aggregator { root, .. } => root.as_path(),
        _ => module_dir,
    }
}

/// Reads a directory's pom.xml, returning `None` only when it is missing or cannot
/// be opened.
///
/// Decoding is deliberately lossy: Maven accepts poms in other encodings (a GBK pom
/// with Chinese comments is common on Chinese Windows), and only the ASCII
/// `<modules>` / `<artifactId>` tags are parsed, so mojibake in a comment is harmless.
/// Treating such a pom as missing would silently skip compilation.
fn read_pom(dir: &Path) -> Option<String> {
    std::fs::read(dir.join("pom.xml"))
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// Removes `<!-- ... -->` blocks so a commented-out `<modules>` declaration is not
/// mistaken for a real one.
fn strip_xml_comments(pom: &str) -> String {
    let mut stripped = String::with_capacity(pom.len());
    let mut remaining = pom;
    while let Some(start) = remaining.find("<!--") {
        stripped.push_str(&remaining[..start]);
        match remaining[start..].find("-->") {
            Some(end) => remaining = &remaining[start + end + "-->".len()..],
            // Unterminated comment: everything after the opener is comment.
            None => remaining = "",
        }
    }
    stripped.push_str(remaining);
    stripped
}

/// True when `declared` and `module_dir` point at the same directory. Both paths
/// come from the filesystem rather than user input, so a normalized lexical
/// comparison is enough; `canonicalize` would fail on case-only differences.
fn same_directory(declared: &Path, module_dir: &Path) -> bool {
    normalize_path(declared) == normalize_path(module_dir)
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Limits how far `resolve_compile_plan` walks up looking for an aggregator POM,
/// so a module placed deep in the tree never reaches the filesystem root.
const MAX_AGGREGATOR_SEARCH_DEPTH: usize = 8;

impl ServicePilotBackend {
    /// Compiles a Java Main service's Maven project before it is launched.
    ///
    /// Returns `Ok(true)` when the launch may continue, `Ok(false)` when the user
    /// stopped the service while it was compiling, and `Err` when compilation
    /// failed (the service is already marked as a compile failure).
    pub(crate) async fn compile_before_launch(
        &self,
        service_id: &str,
        service: &ServiceConfig,
        settings: &AppSettings,
    ) -> BackendResult<bool> {
        let module_dir = Path::new(&service.working_dir);
        let plan = resolve_compile_plan(module_dir);
        if matches!(plan, CompilePlan::NoPom) {
            self.append_log(
                service_id,
                LogSource::System,
                "No pom.xml found. Skipping compilation.".to_string(),
            )
            .await;
            return Ok(true);
        }

        self.mark_project_preparing(service_id, "Compiling project...".to_string())
            .await;
        if matches!(plan, CompilePlan::Module) {
            self.append_log(
                service_id,
                LogSource::System,
                module_plan_notice(module_dir).to_string(),
            )
            .await;
        }
        if self.startup_was_canceled(service_id).await {
            self.log_startup_canceled(service_id).await;
            return Ok(false);
        }

        let args = compile_command_args(settings, &plan);
        let launch = LaunchSpec {
            command: "mvn".to_string(),
            env: service.env.clone(),
            args: args.clone(),
            command_line: String::new(),
        };
        let (process_command, process_args) = prepare_spawn_command(&launch);
        let mut command = Command::new(&process_command);
        command
            .args(&process_args)
            .current_dir(compile_working_dir(module_dir, &plan))
            .envs(std::env::vars())
            .envs(&service.env)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);

        self.append_log(
            service_id,
            LogSource::System,
            format!("Compiling: {}", to_command_line("mvn", &args)),
        )
        .await;

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                if self.startup_was_canceled(service_id).await {
                    self.log_startup_canceled(service_id).await;
                    return Ok(false);
                }
                self.mark_process_failed(service_id, error.to_string(), FailureCategory::Compile)
                    .await;
                return Err(error.to_string());
            }
        };

        let pid = child.id().unwrap_or_default();
        if let Err(error) = self.assign_to_process_job(pid) {
            kill_process_tree(pid).await;
            let _ = child.wait().await;
            self.mark_process_failed(service_id, error.clone(), FailureCategory::Compile)
                .await;
            return Err(error);
        }
        if !self.track_startup_helper_process(service_id, pid).await {
            kill_process_tree(pid).await;
            let _ = child.wait().await;
            self.log_startup_canceled(service_id).await;
            return Ok(false);
        }

        // Drain both pipes while the process runs. Waiting first would deadlock once
        // Maven fills the pipe buffer, and would hold every line back until the end.
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let (status, (), ()) = tokio::join!(
            child.wait(),
            self.drain_stream_into_logs(service_id, stdout, LogSource::Stdout),
            self.drain_stream_into_logs(service_id, stderr, LogSource::Stderr),
        );

        self.untrack_startup_helper_process(service_id, pid).await;

        let status = match status {
            Ok(status) => status,
            Err(error) => {
                self.mark_process_failed(service_id, error.to_string(), FailureCategory::Compile)
                    .await;
                return Err(error.to_string());
            }
        };

        // A stop request kills the tracked process, which ends the pipes and this wait.
        if self.startup_was_canceled(service_id).await {
            self.log_startup_canceled(service_id).await;
            return Ok(false);
        }
        if !status.success() {
            self.mark_process_failed(
                service_id,
                compilation_failed_message(),
                FailureCategory::Compile,
            )
            .await;
            return Err(compilation_failed_message());
        }
        self.append_log(
            service_id,
            LogSource::System,
            "Compilation finished.".to_string(),
        )
        .await;

        Ok(true)
    }

    /// Reads a child's pipe line by line into the service log.
    async fn drain_stream_into_logs(
        &self,
        service_id: &str,
        stream: Option<impl tokio::io::AsyncRead + Unpin>,
        source: LogSource,
    ) {
        let Some(stream) = stream else {
            return;
        };
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        while let Ok(read) = read_limited_process_line(&mut reader, &mut bytes).await {
            if read == 0 {
                break;
            }
            let line = decode_process_line(&bytes);
            bytes.clear();
            // Not `append_log`: compile output must not feed the access-url and
            // startup detectors (see `append_log_entry`).
            self.append_log_entry(service_id, source.clone(), line).await;
        }
    }
}
