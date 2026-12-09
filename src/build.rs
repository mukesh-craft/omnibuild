use crate::{
    adapter::{self, BuildContext, BuildResult},
    cache::{self, Cache, CacheEntry, CacheRecord},
    config::Config,
    detect::DetectionReport,
    exec::{self, CommandSpec},
    manifest::{
        self, CommandRecord, ReleaseManifest, ReleaseTarget, TargetManifest, TargetRecord,
        VerificationRecord,
    },
    plan::{self, ReadinessStatus},
    target::{self, TargetSpec},
    toolchain,
    verify::{self, ArtifactInfo, VerificationCheck},
};
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Serialize)]
pub struct BuildRun {
    pub build: BuildReport,
    pub release_manifest: ReleaseManifest,
    pub release_manifest_path: String,
}

#[derive(Debug, Serialize)]
pub struct BuildReport {
    pub schema_version: u32,
    pub project: String,
    pub source: String,
    pub generated_at_unix: u64,
    pub results: Vec<TargetResult>,
}

#[derive(Debug, Serialize)]
pub struct TargetResult {
    pub target: String,
    pub adapter: String,
    pub status: String,
    pub level: String,
    pub artifact: Option<ArtifactInfo>,
    pub checks: Vec<VerificationCheck>,
    pub commands: Vec<CommandRecord>,
    pub run: Option<CommandRecord>,
    pub test_run: Option<CommandRecord>,
    pub toolchain: BTreeMap<String, String>,
    pub cache: Option<CacheRecord>,
    pub error: Option<String>,
    pub manifest_path: Option<String>,
}

pub fn run(
    source: &Path,
    config: &Config,
    report: &DetectionReport,
    targets: &[&'static TargetSpec],
) -> Result<BuildRun> {
    if config.verification.require_target_execution && !config.verification.should_run_artifact() {
        anyhow::bail!(
            "verification.require_target_execution is true but artifact execution is disabled; set run_tests/run_artifact to true (and do not pass --no-run) or set require_target_execution to false"
        );
    }
    // Canonicalize the source once: every path derived from it (work dir,
    // artifact destination, cache root) is then absolute, so adapters and
    // the smoke-run can safely pass those paths to child processes whose
    // cwd is the project root. With a relative `--path`, a destination
    // like `src-tauri/dist/...` would otherwise be re-resolved against
    // `src-tauri/` by the child and double-prefixed (issues #1/#4).
    let source_buf = absolutize_path(source);
    let source = source_buf.as_path();
    let primary = plan::primary_project(report)
        .ok_or_else(|| anyhow!("no supported project detected in {}", report.source))?;
    let project_root = if primary.root == "." {
        source.to_path_buf()
    } else {
        source.join(&primary.root)
    };
    let display_name = if config.project.name.trim().is_empty() || config.project.name == "auto" {
        primary.name.clone()
    } else {
        config.project.name.clone()
    };
    let project_dist =
        artifacts_dir(source, &config.artifacts.directory).join(sanitize(&display_name));
    let source_record = manifest::source_record(source);
    let generated_at = manifest::now_unix();
    let timeout = Duration::from_secs(config.build.timeout_secs.max(1));
    let adapter = adapter::for_build_system(&primary.build_system);
    let needs_pkg_config = plan::project_needs_pkg_config(source, primary);
    let cache_store = Cache::new(source, config);
    let cache_root = cache_store.enabled(config).then(|| cache_store.root());

    let mut results = Vec::new();
    let mut release_targets = Vec::new();

    for spec in targets {
        let readiness = plan::target_readiness_for_project(
            spec,
            &primary.build_system,
            needs_pkg_config,
            &project_root,
        );
        if readiness.status != ReadinessStatus::Ready {
            results.push(skipped_result(
                spec,
                readiness
                    .reason
                    .unwrap_or_else(|| format!("target is {}", readiness.status.as_str())),
                &primary.build_system,
            ));
            continue;
        }

        let Some(adapter) = adapter.as_deref() else {
            results.push(skipped_result(
                spec,
                format!("`{}` adapter is not implemented", primary.build_system),
                &primary.build_system,
            ));
            continue;
        };

        let work_dir = project_dist.join(spec.id);
        fs::create_dir_all(&work_dir)?;
        let context = BuildContext {
            source,
            project: primary,
            root: &project_root,
            target: spec,
            mode: &config.build.mode,
            work_dir: &work_dir,
            cache_root,
            timeout,
        };

        let cache_key = if cache_store.enabled(config) {
            Some(cache_store.key(&cache::KeyInput {
                source,
                project_root: &project_root,
                project_name: &display_name,
                build_system: &primary.build_system,
                target: spec,
                config,
            })?)
        } else {
            None
        };
        let mut cache_record = cache_key.as_ref().map(|key| CacheRecord {
            key: key.clone(),
            hit: false,
            directory: cache_store.root().display().to_string(),
        });
        let cached = match &cache_key {
            Some(key) => cache_store.restore(key, &work_dir)?,
            None => None,
        };
        let from_cache = cached.is_some();
        if from_cache && let Some(record) = &mut cache_record {
            record.hit = true;
        }
        let build_result = match cached {
            Some(cached) => Ok(BuildResult {
                artifact: cached.artifact,
                commands: Vec::new(),
                toolchain: cached.toolchain,
            }),
            None => adapter.build(&context),
        };

        let result = match build_result {
            Ok(built) => {
                // Adapter artifact paths are built from the (possibly
                // relative) source path, i.e. relative to the invocation
                // directory. The smoke-run below spawns with
                // `project_root` as cwd, so a relative artifact would be
                // resolved against project_root and double-prefixed
                // (e.g. `src-tauri/src-tauri/dist/...`). Absolutize first.
                let artifact_path = absolutize_path(&built.artifact);
                let inspection = verify::inspect(&artifact_path, spec)?;
                let mut checks = inspection.checks.clone();
                let mut status = "success";
                let mut level = if inspection.passed() {
                    "inspected"
                } else {
                    "built"
                };
                let mut error = None;

                if !inspection.passed() {
                    status = "failed";
                    error = Some("artifact verification failed".to_string());
                }

                let mut run_record = None;
                if status == "success" && config.verification.should_run_artifact() {
                    let runtime = if inspection.artifact.format == "Archive" {
                        None
                    } else {
                        runtime_command(spec, &artifact_path, &project_root)
                    };
                    match runtime {
                        Some(mut run_spec) => {
                            run_spec.timeout(timeout);
                            let run_log = work_dir.join("run.log");
                            match exec::run(&run_spec, &run_log) {
                                Ok(output) => {
                                    if output.success {
                                        level = "executed";
                                        checks.push(VerificationCheck {
                                            name: "artifact execution".to_string(),
                                            passed: true,
                                            detail: format!(
                                                "exited with code {:?}",
                                                output.exit_code
                                            ),
                                        });
                                    } else {
                                        status = "failed";
                                        error = Some(format!(
                                            "artifact exited with code {:?} (artifact kept in manifest; level={level})",
                                            output.exit_code
                                        ));
                                        checks.push(VerificationCheck {
                                            name: "artifact execution".to_string(),
                                            passed: false,
                                            detail: format!(
                                                "exited with code {:?}",
                                                output.exit_code
                                            ),
                                        });
                                    }
                                    run_record = Some(CommandRecord::from(&output));
                                }
                                Err(run_error) => {
                                    status = "failed";
                                    error = Some(format!(
                                        "could not run artifact: {run_error:#} (artifact kept in manifest; level={level})"
                                    ));
                                    checks.push(VerificationCheck {
                                        name: "artifact execution".to_string(),
                                        passed: false,
                                        detail: format!("could not run artifact: {run_error:#}"),
                                    });
                                    run_record = Some(failed_spawn_record(&run_spec, &run_log));
                                }
                            }
                        }
                        None if config.verification.require_target_execution => {
                            status = "failed";
                            error = Some(missing_runtime_error(spec));
                            checks.push(VerificationCheck {
                                name: "artifact execution".to_string(),
                                passed: false,
                                detail: format!(
                                    "required by verification.require_target_execution but no runtime is available for `{}` on this host",
                                    spec.id
                                ),
                            });
                        }
                        None => {}
                    }
                }

                let mut test_record = None;
                if status == "success" && config.verification.run_project_tests {
                    match adapter.test_command(&context) {
                        Ok(Some(mut test_spec)) => {
                            test_spec.timeout(timeout);
                            let test_log = work_dir.join("test-suite.log");
                            match exec::run(&test_spec, &test_log) {
                                Ok(output) => {
                                    let passed = output.success;
                                    checks.push(VerificationCheck {
                                        name: "project test suite".to_string(),
                                        passed,
                                        detail: format!("exited with code {:?}", output.exit_code),
                                    });
                                    test_record = Some(CommandRecord::from(&output));
                                    if passed {
                                        level = "tested";
                                    } else {
                                        status = "failed";
                                        error = Some(format!(
                                            "project test suite failed with code {:?} (artifact kept in manifest; level={level})",
                                            output.exit_code
                                        ));
                                    }
                                }
                                Err(test_error) => {
                                    status = "failed";
                                    error = Some(format!(
                                        "could not run project test suite: {test_error:#} (artifact kept in manifest; level={level})"
                                    ));
                                    checks.push(VerificationCheck {
                                        name: "project test suite".to_string(),
                                        passed: false,
                                        detail: format!(
                                            "could not run project test suite: {test_error:#}"
                                        ),
                                    });
                                    test_record = Some(failed_spawn_record(&test_spec, &test_log));
                                }
                            }
                        }
                        Ok(None) => {
                            status = "failed";
                            error = Some(format!(
                                "project test suite requested but no test runner is available for the `{}` adapter on target `{}` (artifact kept in manifest; level={level})",
                                adapter.name(),
                                spec.id
                            ));
                            checks.push(VerificationCheck {
                                name: "project test suite".to_string(),
                                passed: false,
                                detail: "no test runner available for this adapter/target"
                                    .to_string(),
                            });
                        }
                        Err(test_error) => {
                            status = "failed";
                            error = Some(format!(
                                "could not run project test suite: {test_error:#} (artifact kept in manifest; level={level})"
                            ));
                            checks.push(VerificationCheck {
                                name: "project test suite".to_string(),
                                passed: false,
                                detail: format!("could not run project test suite: {test_error:#}"),
                            });
                        }
                    }
                }

                if status == "success"
                    && !from_cache
                    && let Some(key) = &cache_key
                {
                    let entry = CacheEntry {
                        schema_version: 1,
                        key: key.clone(),
                        project: display_name.clone(),
                        target: spec.id.to_string(),
                        abi: spec.abi.to_string(),
                        adapter: adapter.name().to_string(),
                        build_mode: config.build.mode.clone(),
                        artifact_file: String::new(),
                        artifact_sha256: String::new(),
                        level: level.to_string(),
                        toolchain: built.toolchain.clone(),
                        created_at_unix: 0,
                    };
                    cache_store.store(key, &artifact_path, entry)?;
                }

                TargetResult {
                    target: spec.id.to_string(),
                    adapter: adapter.name().to_string(),
                    status: status.to_string(),
                    level: level.to_string(),
                    artifact: Some(inspection.artifact.clone()),
                    checks,
                    commands: built.commands.iter().map(CommandRecord::from).collect(),
                    run: run_record,
                    test_run: test_record,
                    toolchain: built.toolchain.clone(),
                    cache: cache_record.clone(),
                    error,
                    manifest_path: None,
                }
            }
            Err(build_error) => TargetResult {
                target: spec.id.to_string(),
                adapter: adapter.name().to_string(),
                status: "failed".to_string(),
                level: "none".to_string(),
                artifact: None,
                checks: Vec::new(),
                commands: Vec::new(),
                run: None,
                test_run: None,
                toolchain: BTreeMap::new(),
                cache: cache_record.clone(),
                error: Some(format!("{build_error:#}")),
                manifest_path: None,
            },
        };

        let target_manifest = TargetManifest {
            schema_version: 1,
            project: display_name.clone(),
            adapter: result.adapter.clone(),
            target: target_record(spec),
            build_mode: config.build.mode.clone(),
            source: source_record.clone(),
            status: result.status.clone(),
            verification: VerificationRecord {
                level: result.level.clone(),
                checks: result.checks.clone(),
            },
            toolchain: result.toolchain.clone(),
            artifact: result.artifact.clone(),
            commands: result.commands.clone(),
            run: result.run.clone(),
            test_run: result.test_run.clone(),
            cache: result.cache.clone(),
            error: result.error.clone(),
            generated_at_unix: generated_at,
        };
        let manifest_path = work_dir.join("manifest.json");
        manifest::write(&manifest_path, &target_manifest)?;

        let mut result = result;
        result.manifest_path = Some(manifest_path.display().to_string());

        release_targets.push(ReleaseTarget {
            target: spec.id.to_string(),
            status: result.status.clone(),
            level: result.level.clone(),
            artifact: result
                .artifact
                .as_ref()
                .map(|artifact| artifact.path.clone()),
            sha256: result
                .artifact
                .as_ref()
                .map(|artifact| artifact.sha256.clone()),
            manifest: manifest_path.display().to_string(),
            cached: result
                .cache
                .as_ref()
                .map(|cache| cache.hit)
                .unwrap_or(false),
        });
        results.push(result);
    }

    let release_manifest = ReleaseManifest {
        schema_version: 1,
        project: display_name.clone(),
        source: source_record,
        generated_at_unix: generated_at,
        targets: release_targets,
    };
    let release_manifest_path = project_dist.join("manifest.json");
    manifest::write(&release_manifest_path, &release_manifest)?;

    Ok(BuildRun {
        build: BuildReport {
            schema_version: 1,
            project: display_name,
            source: report.source.clone(),
            generated_at_unix: generated_at,
            results,
        },
        release_manifest,
        release_manifest_path: release_manifest_path.display().to_string(),
    })
}

/// Resolve a possibly-relative artifact path against the invocation
/// directory (the process cwd), not against the child cwd used for the
/// smoke-run. Existing files are canonicalized; missing ones are joined
/// onto the current directory so the result is still absolute.
fn absolutize_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn failed_spawn_record(spec: &CommandSpec, log: &Path) -> CommandRecord {
    CommandRecord {
        program: spec.program.display().to_string(),
        args: spec.args.clone(),
        cwd: spec.cwd.display().to_string(),
        exit_code: None,
        success: false,
        timed_out: false,
        duration_ms: 0,
        log: log.display().to_string(),
    }
}

fn missing_runtime_error(spec: &TargetSpec) -> String {
    format!(
        "target execution is required (verification.require_target_execution=true) but no runtime is available for `{}` on this host; install qemu-x86_64/wasmtime as appropriate, or set verification.run_artifact: false with require_target_execution: false (artifact kept in manifest; level=inspected)",
        spec.id
    )
}

fn runtime_command(spec: &TargetSpec, artifact: &Path, cwd: &Path) -> Option<CommandSpec> {
    let host = target::host();
    let same_platform = host
        .map(|host| host.os == spec.os && host.arch == spec.arch)
        .unwrap_or(false);
    if spec.id == target::host_id() || same_platform {
        return Some(CommandSpec::new(artifact.to_path_buf(), cwd));
    }

    if spec.id == "linux-x86_64-musl" {
        let qemu = toolchain::check_tool("qemu-x86_64", None, None);
        if let Some(qemu_path) = qemu.path {
            let mut command = CommandSpec::new(PathBuf::from(qemu_path), cwd);
            command.arg(artifact.display().to_string());
            return Some(command);
        }
    }

    if spec.os == "wasi" {
        let wasmtime = toolchain::check_tool("wasmtime", None, None);
        if let Some(wasmtime_path) = wasmtime.path {
            let mut command = CommandSpec::new(PathBuf::from(wasmtime_path), cwd);
            command.arg("run");
            command.arg(artifact.display().to_string());
            return Some(command);
        }
    }

    None
}

fn skipped_result(spec: &TargetSpec, reason: String, adapter: &str) -> TargetResult {
    TargetResult {
        target: spec.id.to_string(),
        adapter: adapter.to_string(),
        status: "skipped".to_string(),
        level: "none".to_string(),
        artifact: None,
        checks: Vec::new(),
        commands: Vec::new(),
        run: None,
        test_run: None,
        toolchain: BTreeMap::new(),
        cache: None,
        error: Some(reason),
        manifest_path: None,
    }
}

fn target_record(spec: &TargetSpec) -> TargetRecord {
    TargetRecord {
        id: spec.id.to_string(),
        os: spec.os.to_string(),
        arch: spec.arch.to_string(),
        abi: spec.abi.to_string(),
        llvm_triple: spec.llvm_triple.to_string(),
        binary_format: spec.binary_format.to_string(),
    }
}

fn artifacts_dir(source: &Path, configured: &str) -> PathBuf {
    let path = PathBuf::from(configured);
    if path.is_absolute() {
        path
    } else {
        source.join(path)
    }
}

fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolutize_path_makes_relative_paths_absolute() {
        let absolute = absolutize_path(Path::new("src-tauri/dist/app/linux-x86_64/app"));
        assert!(absolute.is_absolute(), "{absolute:?} should be absolute");
        assert!(absolute.ends_with("src-tauri/dist/app/linux-x86_64/app"));
        let already_abs = std::env::temp_dir().join("omnibuild-abs-test");
        let already = absolutize_path(&already_abs);
        assert_eq!(already, already_abs);
    }

    #[test]
    fn absolutize_path_keeps_existing_file_reachable() {
        let resolved = absolutize_path(Path::new("Cargo.toml"));
        assert!(resolved.is_absolute());
        assert!(resolved.is_file(), "{resolved:?} should exist");
    }

    #[test]
    fn failed_spawn_record_preserves_program_and_log() {
        let mut spec = CommandSpec::new(
            PathBuf::from("src-tauri/dist/app/app"),
            PathBuf::from("src-tauri"),
        );
        spec.arg("--smoke");
        let record = failed_spawn_record(&spec, Path::new("dist/app/run.log"));
        assert!(!record.success);
        assert_eq!(record.exit_code, None);
        assert_eq!(record.program, "src-tauri/dist/app/app");
        assert_eq!(record.args, vec!["--smoke".to_string()]);
        assert!(record.log.ends_with("run.log"));
    }

    #[test]
    fn missing_runtime_error_names_require_flag() {
        let spec = target::by_id("windows-x86_64").expect("windows target");
        let error = missing_runtime_error(spec);
        assert!(error.contains("require_target_execution"));
        assert!(error.contains("windows-x86_64"));
    }
}
