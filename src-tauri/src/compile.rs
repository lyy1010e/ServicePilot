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

/// The directory `mvn` runs in: the aggregator root when one was found, else the module.
pub(crate) fn compile_working_dir<'a>(module_dir: &'a Path, plan: &'a CompilePlan) -> &'a Path {
    match plan {
        CompilePlan::Aggregator { root, .. } => root.as_path(),
        _ => module_dir,
    }
}

/// Reads a directory's pom.xml, returning `None` when it is missing or unreadable.
fn read_pom(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("pom.xml")).ok()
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
