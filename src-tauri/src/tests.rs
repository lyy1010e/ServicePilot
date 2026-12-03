use super::*;
use serde_json::json;
use crate::runtime::local_port_warning;
use crate::services::merge_imported_idea_settings;
use crate::store::snapshot_emit_delay;

fn service(
    launch_type: LaunchType,
    service_kind: ServiceKind,
    command: &str,
    args: &[&str],
) -> ServiceConfig {
    ServiceConfig {
        id: "service-1".to_string(),
        name: "service".to_string(),
        service_kind,
        framework: None,
        launch_type,
        working_dir: "D:\\workspace\\service".to_string(),
        command: command.to_string(),
        args: args.iter().map(|arg| (*arg).to_string()).collect(),
        env: HashMap::new(),
        profiles: Vec::new(),
        port: None,
        url: None,
        frontend_script: None,
        maven_force_update: false,
        maven_debug_mode: false,
        maven_disable_fork: false,
        compile_before_launch: true,
        main_class: None,
        classpath: None,
        jvm_args: Vec::new(),
    }
}

fn package_with_scripts(scripts: &[(&str, serde_json::Value)]) -> PackageJson {
    PackageJson {
        name: Some("fixture".to_string()),
        scripts: scripts
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.clone()))
            .collect(),
        dependencies: HashMap::new(),
        dev_dependencies: HashMap::new(),
        peer_dependencies: HashMap::new(),
    }
}

#[test]
fn settings_default_service_restoration_to_disabled_for_existing_state_files() {
    let settings = serde_json::from_value::<AppSettings>(json!({
        "language": "zh-CN",
        "mavenSettingsFile": "",
        "mavenLocalRepository": "",
        "clearLogsOnRestart": true
    }))
    .unwrap();

    assert!(!settings.resume_services_on_launch);
    assert!(!default_settings().resume_services_on_launch);
}

#[test]
fn resume_service_ids_keep_managed_and_existing_services_in_order() {
    let mut first = service(LaunchType::JavaMain, ServiceKind::Spring, "java", &[]);
    first.id = "first".to_string();
    let mut second = first.clone();
    second.id = "second".to_string();
    let services = vec![first, second];
    let processes = HashMap::from([("second".to_string(), ManagedProcess { pid: 2 })]);

    assert_eq!(
        ServicePilotBackend::managed_service_ids(&services, &processes),
        vec!["second".to_string()]
    );
    assert!(ServicePilotBackend::managed_process_matches(&processes, "second", 2));
    assert!(!ServicePilotBackend::managed_process_matches(&processes, "second", 1));
    assert_eq!(
        ServicePilotBackend::filter_resume_service_ids(
            vec![
                "second".to_string(),
                "deleted".to_string(),
                "first".to_string(),
                "second".to_string(),
            ],
            &services,
        ),
        vec!["second".to_string(), "first".to_string()]
    );
}

#[test]
fn local_port_health_warning_requires_repeated_failures() {
    assert_eq!(local_port_warning(8080, HEALTH_CHECK_FAILURE_THRESHOLD - 1), None);
    assert_eq!(
        local_port_warning(8080, HEALTH_CHECK_FAILURE_THRESHOLD).as_deref(),
        Some("Local port 8080 is not accepting connections.")
    );
}

#[test]
fn snapshot_throttle_defers_instead_of_dropping_recent_updates() {
    assert_eq!(
        snapshot_emit_delay(Duration::from_millis(12)),
        Some(Duration::from_millis(38))
    );
    assert_eq!(snapshot_emit_delay(Duration::from_millis(50)), None);
}

#[test]
fn idea_import_resolves_main_class_through_declared_maven_modules_only() {
    let root = std::env::temp_dir().join(format!("service-pilot-test-{}", new_id()));
    let application = root.join("platform").join("application");
    let source = application.join("src/main/java/com/example/Application.java");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(
        root.join("pom.xml"),
        "<project><modules><module>platform</module></modules></project>",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("platform")).unwrap();
    std::fs::write(
        root.join("platform/pom.xml"),
        "<project><modules><module>application</module></modules></project>",
    )
    .unwrap();
    std::fs::write(application.join("pom.xml"), "<project />").unwrap();
    std::fs::write(&source, "class Application {} ").unwrap();

    assert_eq!(
        find_module_dir_by_main_class(&root, "com.example.Application"),
        Some(application)
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn idea_import_settings_use_one_current_settings_snapshot() {
    let current = AppSettings {
        language: AppLanguage::EnUs,
        maven_settings_file: "C:\\maven\\settings.xml".to_string(),
        maven_local_repository: "D:\\maven-repo".to_string(),
        clear_logs_on_restart: false,
        resume_services_on_launch: true,
    };
    let imported = AppSettings {
        language: AppLanguage::ZhCn,
        maven_settings_file: String::new(),
        maven_local_repository: "E:\\idea-repo".to_string(),
        clear_logs_on_restart: true,
        resume_services_on_launch: false,
    };

    let merged = merge_imported_idea_settings(&current, &imported);
    assert!(matches!(merged.language, AppLanguage::ZhCn));
    assert_eq!(merged.maven_settings_file, "C:\\maven\\settings.xml");
    assert_eq!(merged.maven_local_repository, "E:\\idea-repo");
    assert!(!merged.clear_logs_on_restart);
    assert!(merged.resume_services_on_launch);
}

#[tokio::test]
async fn resume_state_is_replaced_and_consumed_once() {
    let directory = std::env::temp_dir().join(format!("service-pilot-test-{}", new_id()));
    let resume_file = directory.join("service-pilot-resume.json");

    store::save_resume_state_file(&resume_file, vec!["first".to_string()])
        .await
        .unwrap();
    store::save_resume_state_file(&resume_file, vec!["second".to_string()])
        .await
        .unwrap();

    assert_eq!(
        store::consume_resume_state_file(&resume_file).await.unwrap(),
        vec!["second".to_string()]
    );
    assert!(!resume_file.exists());
    assert!(store::consume_resume_state_file(&resume_file)
        .await
        .unwrap()
        .is_empty());

    let _ = fs::remove_dir_all(directory).await;
}

#[test]
fn safe_launch_policy_allows_local_development_commands() {
    let maven = service(
        LaunchType::Maven,
        ServiceKind::Spring,
        "mvn",
        &["spring-boot:run"],
    );
    assert!(validate_safe_launch_policy(&maven).is_ok());

    let java = service(
        LaunchType::JavaMain,
        ServiceKind::Spring,
        "java",
        &["-cp", "target/classes", "com.example.Application"],
    );
    assert!(validate_safe_launch_policy(&java).is_ok());

    let mut npm = service(
        LaunchType::VuePreset,
        ServiceKind::Vue,
        "npm",
        &["run", "dev"],
    );
    npm.frontend_script = Some("dev".to_string());
    assert!(validate_safe_launch_policy(&npm).is_ok());

    let mut pnpm = service(
        LaunchType::VuePreset,
        ServiceKind::Vue,
        "pnpm",
        &["run", "dev"],
    );
    pnpm.frontend_script = Some("dev".to_string());
    assert!(validate_safe_launch_policy(&pnpm).is_ok());
}

#[test]
fn safe_launch_policy_blocks_dangerous_commands() {
    let cases = [
        service(LaunchType::Custom, ServiceKind::Spring, "git", &["push"]),
        service(LaunchType::Maven, ServiceKind::Spring, "mvn", &["install"]),
        service(LaunchType::Maven, ServiceKind::Spring, "mvn", &["deploy"]),
        service(
            LaunchType::Custom,
            ServiceKind::Spring,
            "gradle",
            &["publish"],
        ),
        service(LaunchType::VuePreset, ServiceKind::Vue, "npm", &["install"]),
        service(LaunchType::VuePreset, ServiceKind::Vue, "npm", &["publish"]),
        service(LaunchType::Custom, ServiceKind::Vue, "kubectl", &["apply"]),
        service(LaunchType::Custom, ServiceKind::Vue, "ssh", &["host"]),
        service(
            LaunchType::Custom,
            ServiceKind::Vue,
            "docker",
            &["push", "repo/image"],
        ),
        service(LaunchType::Custom, ServiceKind::Vue, "docker", &["login"]),
    ];

    for case in cases {
        assert!(
            validate_safe_launch_policy(&case).is_err(),
            "expected command to be blocked: {} {:?}",
            case.command,
            case.args
        );
    }
}

#[test]
fn maven_launch_spec_includes_managed_local_startup_args() {
    let mut maven = service(LaunchType::Maven, ServiceKind::Spring, "", &["-DskipTests"]);
    maven.maven_force_update = true;
    maven.profiles = vec!["dev".to_string(), "local".to_string()];
    maven.port = Some(8080);

    let settings = AppSettings {
        language: AppLanguage::ZhCn,
        maven_settings_file: "D:\\environment\\settings.xml".to_string(),
        maven_local_repository: "D:\\environment\\repository".to_string(),
        clear_logs_on_restart: true,
        resume_services_on_launch: false,
    };
    let launch = create_launch_spec(&maven, &settings);

    assert_eq!(launch.command, "mvn");
    assert!(launch.args.contains(&"-s".to_string()));
    assert!(launch
        .args
        .contains(&"D:\\environment\\settings.xml".to_string()));
    assert!(launch
        .args
        .contains(&"-Dmaven.repo.local=D:\\environment\\repository".to_string()));
    assert!(launch.args.contains(&"-U".to_string()));
    assert!(launch.args.contains(&"spring-boot:run".to_string()));
    assert!(launch
        .args
        .contains(&"-Dspring-boot.run.profiles=dev,local".to_string()));
    assert!(launch
        .args
        .contains(&"-Dspring-boot.run.arguments=--server.port=8080".to_string()));
    assert!(launch
        .args
        .contains(&"-Dspring-boot.run.fork=false".to_string()));
    assert_eq!(
        launch.env.get("MAVEN_OPTS"),
        Some(&"-Dfile.encoding=UTF-8".to_string())
    );
}

#[test]
fn java_main_launch_spec_includes_classpath_main_class_profiles_and_port() {
    let mut java = service(LaunchType::JavaMain, ServiceKind::Spring, "", &["--debug"]);
    java.main_class = Some("com.example.Application".to_string());
    java.classpath = Some("target/classes;target/dependency/*".to_string());
    java.jvm_args = vec!["-Xmx512m".to_string()];
    java.profiles = vec!["dev".to_string()];
    java.port = Some(9090);

    let launch = create_launch_spec(&java, &default_settings());

    assert_eq!(launch.command, "java");
    assert_eq!(
        launch.args,
        vec![
            "-Dfile.encoding=UTF-8",
            "-Xmx512m",
            "-cp",
            "target/classes;target/dependency/*",
            "com.example.Application",
            "--spring.profiles.active=dev",
            "--server.port=9090",
            "--debug"
        ]
    );
}

#[test]
fn default_spring_heap_args_are_added_only_when_missing() {
    let mut args = vec!["-Dfile.encoding=UTF-8".to_string()];
    add_default_spring_heap_args_if_missing(&mut args);
    assert!(args.contains(&"-Xms128m".to_string()));
    assert!(args.contains(&"-Xmx512m".to_string()));

    let mut configured = vec!["-Xms256m".to_string(), "-Xmx1024m".to_string()];
    add_default_spring_heap_args_if_missing(&mut configured);
    assert_eq!(configured, vec!["-Xms256m", "-Xmx1024m"]);
}

#[test]
fn vue_preset_launch_spec_adds_script_args_and_port_env() {
    let mut vue = service(
        LaunchType::VuePreset,
        ServiceKind::Vue,
        "pnpm",
        &["--", "--host", "127.0.0.1"],
    );
    vue.frontend_script = Some("dev".to_string());
    vue.port = Some(5173);

    let launch = create_launch_spec(&vue, &default_settings());

    assert_eq!(launch.command, "pnpm");
    assert_eq!(
        launch.args,
        vec!["run", "dev", "--", "--host", "127.0.0.1", "--port", "5173"]
    );
    assert_eq!(launch.env.get("PORT"), Some(&"5173".to_string()));
    assert!(launch.command_line.contains("pnpm run dev"));
}

#[test]
fn frontend_script_selection_prefers_safe_development_scripts() {
    let package = package_with_scripts(&[
        ("build", json!("vite build")),
        ("dev", json!("vite --host 127.0.0.1")),
        ("serve", json!("vite preview")),
    ]);
    assert_eq!(select_frontend_script(&package), Some("dev".to_string()));

    let package = package_with_scripts(&[
        ("start", json!("next dev")),
        ("storybook", json!("storybook dev -p 6006")),
    ]);
    assert_eq!(select_frontend_script(&package), Some("start".to_string()));
}

#[test]
fn frontend_script_selection_rejects_mutating_or_publish_scripts() {
    let package = package_with_scripts(&[
        ("install", json!("npm install")),
        ("build", json!("vite build")),
        ("deploy", json!("kubectl apply -f deployment.yaml")),
        ("publish", json!("npm publish")),
    ]);
    assert_eq!(select_frontend_script(&package), None);
}

#[test]
fn frontend_package_manager_detection_uses_lockfiles() {
    let root = std::env::temp_dir().join(format!("service-pilot-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).expect("create temp project");
    assert_eq!(detect_frontend_package_manager(&root), "npm");

    std::fs::write(root.join("pnpm-lock.yaml"), "").expect("write pnpm lock");
    assert_eq!(detect_frontend_package_manager(&root), "pnpm");
}

#[test]
fn log_parsing_extracts_local_urls_and_ports() {
    assert_eq!(
        extract_url("  Local:   http://localhost:5173/  "),
        Some("http://localhost:5173".to_string())
    );
    assert_eq!(
        extract_url(
            "Tomcat started on port(s): 8080 (http) with context path '' http://127.0.0.1:8080/api"
        ),
        Some("http://127.0.0.1:8080/api".to_string())
    );
    assert_eq!(
        extract_port("Tomcat started on port(s): 8080 (http)"),
        Some(8080)
    );
    assert_eq!(extract_port("Local: http://localhost:5173/"), Some(5173));
}

#[test]
fn log_parsing_ignores_unrelated_urls_and_ports() {
    assert_eq!(
        extract_url("remote api available at https://example.com/service"),
        None
    );
    assert_eq!(extract_port("management.server.port=9001"), None);
}

#[test]
fn spring_started_line_matches_standard_and_service_specific_logs() {
    assert!(is_spring_started_line(
        "Started Application in 9.234 seconds (JVM running for 10.001)",
        "CapfSealServiceApplication",
        Some("com.azt.easysign.capf.seal.service.CapfSealServiceApplication")
    ));
    assert!(is_spring_started_line(
        "Started CapfSealServiceApplication",
        "CapfSealServiceApplication",
        Some("com.azt.easysign.capf.seal.service.CapfSealServiceApplication")
    ));
    assert!(is_spring_started_line(
        "Started capf seal service",
        "Capf Seal Service",
        None
    ));
    assert!(!is_spring_started_line(
        "Starting CapfSealServiceApplication",
        "CapfSealServiceApplication",
        Some("com.azt.easysign.capf.seal.service.CapfSealServiceApplication")
    ));
}

#[test]
fn first_maven_artifact_id_skips_parent_block() {
    let pom = "<project><parent><groupId>g</groupId><artifactId>parent-app</artifactId></parent>\
               <artifactId>child-module</artifactId></project>";

    assert_eq!(
        extract_first_maven_artifact_id(pom),
        Some("child-module".to_string())
    );
    assert_eq!(
        extract_first_maven_artifact_id("<project><artifactId>solo</artifactId></project>"),
        Some("solo".to_string())
    );
}

#[tokio::test]
async fn local_maven_module_classes_only_include_declared_dependencies() {
    let root = std::env::temp_dir().join(format!("service-pilot-test-{}", new_id()));
    let write_module = |name: &str, deps: &[&str]| {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join("target").join("classes")).unwrap();
        let dependencies = deps
            .iter()
            .map(|dep| format!("<dependency><artifactId>{dep}</artifactId></dependency>"))
            .collect::<String>();
        std::fs::write(
            dir.join("pom.xml"),
            format!(
                "<project><parent><artifactId>root-app</artifactId></parent>\
                 <artifactId>{name}</artifactId><dependencies>{dependencies}</dependencies></project>"
            ),
        )
        .unwrap();
        dir
    };

    let web_launcher = write_module("web-launcher", &["web"]);
    write_module("web", &["app"]);
    write_module("app", &["common"]);
    write_module("common", &[]);
    write_module("task-launcher", &["task"]);
    write_module("task", &["app"]);

    let classes = find_local_maven_module_classes(web_launcher.to_str().unwrap())
        .await
        .unwrap();

    // Modules reached through the dependency chain are included (so stale jars in the local
    // Maven repository are not used), but unrelated siblings sharing the same <parent>
    // (task-launcher, task) must not leak into the classpath.
    let expected = ["app", "common", "web"]
        .iter()
        .map(|name| {
            (
                name.to_string(),
                root.join(name)
                    .join("target")
                    .join("classes")
                    .to_string_lossy()
                    .to_string(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(classes, expected);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn local_module_repository_jars_are_dropped_but_third_party_jars_are_kept() {
    let local = HashSet::from(["scp-infra".to_string(), "scp-web".to_string()]);
    let repo = "C:\\Users\\me\\.m2\\repository";

    assert!(is_local_module_repository_jar(
        &format!("{repo}\\com\\anker\\hzero\\scp-infra\\1.0.0-SNAPSHOT\\scp-infra-1.0.0-SNAPSHOT.jar"),
        &local
    ));
    assert!(is_local_module_repository_jar(
        &format!("{repo}\\com\\anker\\hzero\\scp-web\\1.0.0-SNAPSHOT\\scp-web-1.0.0-SNAPSHOT.jar"),
        &local
    ));
    assert!(!is_local_module_repository_jar(
        &format!("{repo}\\org\\springframework\\spring-web\\5.3.0\\spring-web-5.3.0.jar"),
        &local
    ));
    assert!(!is_local_module_repository_jar(
        &format!("{repo}\\com\\anker\\hzero\\scp-task\\1.0.0-SNAPSHOT\\scp-task-1.0.0-SNAPSHOT.jar"),
        &local
    ));
}

#[test]
fn compile_before_launch_defaults_to_true_for_existing_configs() {
    let config = serde_json::from_value::<ServiceConfig>(json!({
        "id": "service-1",
        "name": "service",
        "serviceKind": "spring",
        "launchType": "java-main",
        "workingDir": "D:\\workspace\\service",
        "command": "java",
        "port": null,
        "url": null,
        "frontendScript": null,
        "mainClass": "com.example.Application",
        "classpath": null
    }))
    .unwrap();

    assert!(config.compile_before_launch);
}

#[test]
fn compile_before_launch_only_applies_to_spring_java_main_services() {
    let mut java = service(LaunchType::JavaMain, ServiceKind::Spring, "java", &[]);
    assert!(should_compile_before_launch(&java));

    java.compile_before_launch = false;
    assert!(!should_compile_before_launch(&java));

    let mut maven = service(LaunchType::Maven, ServiceKind::Spring, "mvn", &[]);
    maven.compile_before_launch = true;
    assert!(!should_compile_before_launch(&maven));
}

fn write_aggregator_fixture() -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("service-pilot-test-{}", new_id()));
    let module = root.join("platform").join("application");
    std::fs::create_dir_all(&module).unwrap();
    std::fs::write(
        root.join("pom.xml"),
        "<project><artifactId>root-app</artifactId>\
         <modules><module>platform</module></modules></project>",
    )
    .unwrap();
    std::fs::write(
        root.join("platform").join("pom.xml"),
        "<project><artifactId>platform-app</artifactId>\
         <modules><module>application</module></modules></project>",
    )
    .unwrap();
    std::fs::write(
        module.join("pom.xml"),
        "<project><parent><artifactId>platform-app</artifactId></parent>\
         <artifactId>application</artifactId></project>",
    )
    .unwrap();
    (root, module)
}

#[test]
fn compile_plan_is_no_pom_when_module_has_no_pom() {
    let root = std::env::temp_dir().join(format!("service-pilot-test-{}", new_id()));
    std::fs::create_dir_all(&root).unwrap();

    assert!(matches!(
        resolve_compile_plan(&root),
        CompilePlan::NoPom
    ));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn compile_plan_falls_back_when_module_is_itself_an_aggregator() {
    let (root, module) = write_aggregator_fixture();
    std::fs::write(
        module.join("pom.xml"),
        "<project><artifactId>application</artifactId>\
         <modules><module>api</module></modules></project>",
    )
    .unwrap();

    assert!(matches!(resolve_compile_plan(&module), CompilePlan::Module));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn aggregator_root_is_nearest_ancestor_declaring_the_module() {
    let (root, module) = write_aggregator_fixture();

    // The nearest ancestor declaring the module wins, and the module's own
    // artifactId (not its <parent>) is what -pl targets.
    assert_eq!(
        resolve_compile_plan(&module),
        CompilePlan::Aggregator {
            root: root.join("platform"),
            artifact_id: "application".to_string(),
        }
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn aggregator_root_matches_relative_module_paths() {
    let (root, module) = write_aggregator_fixture();
    std::fs::write(
        root.join("platform").join("pom.xml"),
        "<project><artifactId>platform-app</artifactId>\
         <modules><module>./application</module></modules></project>",
    )
    .unwrap();

    assert_eq!(
        resolve_compile_plan(&module),
        CompilePlan::Aggregator {
            root: root.join("platform"),
            artifact_id: "application".to_string(),
        }
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn aggregator_root_ignores_modules_inside_xml_comments() {
    let (root, module) = write_aggregator_fixture();
    std::fs::write(
        root.join("platform").join("pom.xml"),
        "<project><artifactId>platform-app</artifactId>\
         <!-- <modules><module>application</module></modules> --></project>",
    )
    .unwrap();

    assert_eq!(resolve_compile_plan(&module), CompilePlan::Module);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn compile_plan_reads_poms_that_are_not_utf8() {
    let (root, module) = write_aggregator_fixture();
    // A pom in the platform ANSI code page (GBK) with a Chinese comment: valid for
    // Maven, but not valid UTF-8. It must still be recognised as an aggregator.
    // "中文" in GBK is D6 D0 CE C4; the same text in UTF-8 would not reproduce this.
    let gbk_comment = [0xD6, 0xD0, 0xCE, 0xC4];
    let mut pom = b"<project><artifactId>platform-app</artifactId><!-- ".to_vec();
    pom.extend_from_slice(&gbk_comment);
    pom.extend_from_slice(b" --><modules><module>application</module></modules></project>");
    std::fs::write(root.join("platform").join("pom.xml"), pom).unwrap();

    assert_eq!(
        resolve_compile_plan(&module),
        CompilePlan::Aggregator {
            root: root.join("platform"),
            artifact_id: "application".to_string(),
        }
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn module_plan_notice_distinguishes_standalone_from_self_aggregating() {
    // No pom above declares this module and it has no <modules> of its own.
    let (root, module) = write_aggregator_fixture();
    std::fs::write(
        root.join("platform").join("pom.xml"),
        "<project><artifactId>platform-app</artifactId></project>",
    )
    .unwrap();
    assert_eq!(
        module_plan_notice(&module),
        "No aggregator POM found above this module. Only this module will be compiled."
    );

    // The module aggregates others itself, so Maven compiles the whole project.
    std::fs::write(
        module.join("pom.xml"),
        "<project><artifactId>application</artifactId>\
         <modules><module>api</module></modules></project>",
    )
    .unwrap();
    assert_eq!(
        module_plan_notice(&module),
        "This module is an aggregator POM. The whole project will be compiled."
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn maven_mirror_output_would_read_as_an_access_signal() {
    // Why compile output is logged through `append_log_entry` and not `append_log`:
    // the access detector matches any `http://localhost:` substring before its
    // marker gate, so a Maven mirror line is indistinguishable from a Spring
    // "started on port" line. If this ever stops holding, the bypass may be removed.
    let line = "Downloading from nexus: http://localhost:8081/repository/public/";

    assert_eq!(
        extract_url(line),
        Some("http://localhost:8081/repository/public".to_string())
    );
    assert_eq!(extract_port(line), Some(8081));
    assert!(is_spring_startup_access_signal(
        &RuntimeStatus::Starting,
        &ServiceKind::Spring,
        extract_url(line).as_deref(),
        extract_port(line),
    ));
}

#[test]
fn compile_args_omit_empty_maven_settings() {
    let mut settings = default_settings();
    settings.maven_settings_file = "   ".to_string();
    settings.maven_local_repository = String::new();

    assert_eq!(
        compile_command_args(
            &settings,
            &CompilePlan::Module
        ),
        vec!["-DskipTests".to_string(), "compile".to_string()]
    );
}

#[test]
fn compile_args_include_maven_settings_and_aggregator_selection() {
    let settings = AppSettings {
        language: AppLanguage::ZhCn,
        maven_settings_file: "D:\\environment\\settings.xml".to_string(),
        maven_local_repository: "D:\\environment\\repository".to_string(),
        clear_logs_on_restart: true,
        resume_services_on_launch: false,
    };

    let args = compile_command_args(
        &settings,
        &CompilePlan::Aggregator {
            root: PathBuf::from("D:\\workspace"),
            artifact_id: "application".to_string(),
        },
    );

    assert_eq!(
        args,
        vec![
            "-s",
            "D:\\environment\\settings.xml",
            "-Dmaven.repo.local=D:\\environment\\repository",
            "-DskipTests",
            "-pl",
            ":application",
            "-am",
            "compile",
        ]
    );
}

#[test]
fn compilation_failed_message_is_stable() {
    assert_eq!(
        compilation_failed_message(),
        "Compilation failed. See service logs for details."
    );
}

#[test]
fn spring_startup_access_signal_marks_only_starting_spring_services_ready() {
    assert!(is_spring_startup_access_signal(
        &RuntimeStatus::Starting,
        &ServiceKind::Spring,
        None,
        Some(9001)
    ));
    assert!(is_spring_startup_access_signal(
        &RuntimeStatus::Starting,
        &ServiceKind::Spring,
        Some("http://localhost:9001"),
        None
    ));
    assert!(!is_spring_startup_access_signal(
        &RuntimeStatus::Running,
        &ServiceKind::Spring,
        None,
        Some(9001)
    ));
    assert!(!is_spring_startup_access_signal(
        &RuntimeStatus::Starting,
        &ServiceKind::Vue,
        None,
        Some(5173)
    ));
}
