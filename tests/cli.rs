use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_omnibuild")
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn run(args: &[&str]) -> std::process::Output {
    Command::new(binary())
        .args(args)
        .output()
        .expect("run omnibuild")
}

#[test]
fn detect_reports_rust_project_as_json() {
    let path = fixture("rust-hello");
    let output = run(&[
        "detect",
        "--path",
        path.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(report["project_count"], 1);
    assert_eq!(report["projects"][0]["build_system"], "Cargo");
    assert_eq!(report["projects"][0]["name"], "rust-hello");
}

#[test]
fn targets_reports_the_registry() {
    let output = run(&["targets", "--format", "json"]);
    assert!(output.status.success());
    let targets: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let targets = targets.as_array().expect("array");
    assert!(targets.iter().any(|target| target["id"] == "linux-x86_64"));
    assert!(
        targets
            .iter()
            .any(|target| target["id"] == "linux-x86_64-musl")
    );
    assert!(targets.iter().any(|target| target["id"] == "macos-arm64"));
}

#[test]
fn plan_uses_the_host_target_when_none_is_configured() {
    let path = fixture("rust-hello");
    let output = run(&["plan", "--path", path.to_str().unwrap(), "--format", "json"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    assert_eq!(plan["schema_version"], 1);
    assert_eq!(plan["project"]["name"], "rust-hello");
    let targets = plan["targets"].as_array().expect("targets");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["readiness"]["status"], "ready");
}

#[test]
fn plan_rejects_unknown_targets() {
    let path = fixture("rust-hello");
    let output = run(&[
        "plan",
        "--path",
        path.to_str().unwrap(),
        "--target",
        "mips-unknown",
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown target"));
}

#[test]
fn release_builds_and_executes_rust_fixture() {
    let dir = temp_project("release-rust");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.toml"), dir.join("Cargo.toml")).unwrap();
    fs::copy(fixture("rust-hello/src/main.rs"), dir.join("src/main.rs")).unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "cargo");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");

    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        Path::new(artifact).is_file(),
        "artifact missing: {artifact}"
    );
    assert!(
        !result["artifact"]["sha256"]
            .as_str()
            .expect("sha256")
            .is_empty()
    );

    let manifest = report["release_manifest_path"]
        .as_str()
        .expect("release manifest path");
    assert!(
        Path::new(manifest).is_file(),
        "manifest missing: {manifest}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_flint_fixture_when_flintc_is_available() {
    let flintc = std::env::var_os("FLINTC").filter(|value| !value.is_empty());
    if flintc.is_none() && which::which("flintc").is_err() {
        return;
    }

    let dir = temp_project("release-flint");
    fs::write(
        dir.join("main.fl"),
        include_str!("fixtures/flint-hello/main.fl"),
    )
    .unwrap();

    let mut command = Command::new(binary());
    command.args([
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    if let Some(flintc) = flintc {
        command.env("FLINTC", flintc);
    }

    let output = command.output().expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "flint");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");

    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        Path::new(artifact).is_file(),
        "artifact missing: {artifact}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_reuses_a_cached_artifact_on_the_second_run() {
    let dir = temp_project("release-cache");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.toml"), dir.join("Cargo.toml")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.lock"), dir.join("Cargo.lock")).unwrap();
    fs::copy(fixture("rust-hello/src/main.rs"), dir.join("src/main.rs")).unwrap();

    let first = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_report: Value = serde_json::from_slice(&first.stdout).expect("valid json");
    let first_result = &first_report["build"]["results"][0];
    assert_eq!(first_result["status"], "success");
    assert_eq!(first_result["cache"]["hit"], false);
    let first_hash = first_result["artifact"]["sha256"]
        .as_str()
        .expect("sha256")
        .to_string();

    let second = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        second.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&second.stderr)
    );
    let second_report: Value = serde_json::from_slice(&second.stdout).expect("valid json");
    let second_result = &second_report["build"]["results"][0];
    assert_eq!(second_result["status"], "success");
    assert_eq!(second_result["level"], "executed");
    assert_eq!(second_result["cache"]["hit"], true);
    assert_eq!(second_result["commands"].as_array().unwrap().len(), 0);
    assert_eq!(second_result["artifact"]["sha256"], first_hash);
    assert_eq!(second_result["cache"]["key"], first_result["cache"]["key"]);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn package_writes_verified_tar_and_zip_archives() {
    if which::which("tar").is_err() {
        return;
    }

    let dir = temp_project("package-rust");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.toml"), dir.join("Cargo.toml")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.lock"), dir.join("Cargo.lock")).unwrap();
    fs::copy(fixture("rust-hello/src/main.rs"), dir.join("src/main.rs")).unwrap();

    let output = run(&[
        "package",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let archives = report["packages"]["archives"].as_array().expect("archives");
    assert!(!archives.is_empty(), "no archives produced");
    assert!(
        archives.iter().all(|archive| archive["sha256"]
            .as_str()
            .is_some_and(|hash| hash.len() == 64)),
        "archive hash"
    );

    let tar_archive = archives
        .iter()
        .find(|archive| archive["format"] == "tar.gz")
        .expect("tar.gz archive");
    let tar_path = tar_archive["archive"].as_str().expect("tar path");
    assert!(Path::new(tar_path).is_file(), "archive missing: {tar_path}");
    let listing = Command::new("tar")
        .args(["-tzf", tar_path])
        .output()
        .expect("list archive");
    assert!(listing.status.success(), "tar listing failed");
    let listing = String::from_utf8_lossy(&listing.stdout);
    assert!(listing.contains("manifest.json"));
    assert!(listing.contains("release.json"));
    assert!(listing.contains("SHA256SUMS"));
    assert!(!listing.contains("artifact/"));
    assert!(
        archives.iter().all(|archive| {
            archive["archive"]
                .as_str()
                .and_then(|path| Path::new(path).file_name())
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with(&format!("omnibuild-{}-", env!("CARGO_PKG_VERSION")))
                })
        }),
        "archive naming should use version-target layout"
    );

    if which::which("zip").is_ok() {
        let zip_archive = archives
            .iter()
            .find(|archive| archive["format"] == "zip")
            .expect("zip archive");
        let zip_path = zip_archive["archive"].as_str().expect("zip path");
        assert!(Path::new(zip_path).is_file(), "archive missing: {zip_path}");
        assert!(
            zip_archive["sha256"]
                .as_str()
                .is_some_and(|hash| hash.len() == 64),
            "zip hash"
        );
        if which::which("zipinfo").is_ok() {
            let listing = Command::new("zipinfo")
                .args(["-1", zip_path])
                .output()
                .expect("list zip");
            assert!(listing.status.success(), "zip listing failed");
            let listing = String::from_utf8_lossy(&listing.stdout);
            assert!(listing.contains("manifest.json"));
            assert!(listing.contains("release.json"));
            assert!(listing.contains("SHA256SUMS"));
            assert!(!listing.contains("artifact/"));
        }
    }

    let package_manifest = report["package_manifest_path"]
        .as_str()
        .expect("package manifest path");
    assert!(
        Path::new(package_manifest).is_file(),
        "package manifest missing: {package_manifest}"
    );
    let sums = fs::read_to_string(Path::new(package_manifest).with_file_name("SHA256SUMS"))
        .expect("package sums");
    for archive in archives {
        let name = Path::new(archive["archive"].as_str().expect("archive"))
            .file_name()
            .and_then(|name| name.to_str())
            .expect("archive name");
        assert!(sums.contains(name), "SHA256SUMS missing {name}");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_and_executes_wasm_cargo_target_when_tools_are_available() {
    if which::which("cargo").is_err() || which::which("wasmtime").is_err() {
        return;
    }
    if !rust_std_available("wasm32-wasip1") {
        return;
    }

    let dir = temp_project("release-wasm-rust");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.toml"), dir.join("Cargo.toml")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.lock"), dir.join("Cargo.lock")).unwrap();
    fs::copy(fixture("rust-hello/src/main.rs"), dir.join("src/main.rs")).unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "wasm32-wasi",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "wasm32-wasi");
    assert_eq!(result["adapter"], "cargo");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    assert_eq!(result["artifact"]["format"], "WebAssembly");
    assert_eq!(result["artifact"]["architecture"], "wasm32");
    assert_eq!(result["run"]["success"], true);
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        artifact.ends_with(".wasm"),
        "unexpected artifact: {artifact}"
    );
    assert!(Path::new(artifact).is_file());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_and_executes_rust_cross_target_when_tools_are_available() {
    for tool in ["cargo", "zig", "qemu-x86_64"] {
        if which::which(tool).is_err() {
            return;
        }
    }
    if !rust_src_available() {
        return;
    }

    let dir = temp_project("release-rust-cross");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.toml"), dir.join("Cargo.toml")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.lock"), dir.join("Cargo.lock")).unwrap();
    fs::copy(fixture("rust-hello/src/main.rs"), dir.join("src/main.rs")).unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "linux-x86_64-musl",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "linux-x86_64-musl");
    assert_eq!(result["adapter"], "cargo");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    assert_eq!(result["artifact"]["format"], "ELF");
    assert_eq!(result["artifact"]["architecture"], "x86_64");
    assert_eq!(result["run"]["success"], true);

    let _ = fs::remove_dir_all(&dir);
}

// The CMake zig toolchain uses POSIX shell compiler wrappers, which
// CMake cannot execute on Windows hosts; cross CMake is verified from
// Linux/macOS hosts instead (and Windows execution is covered by the
// cross-built artifact checks).
#[cfg(not(windows))]
#[test]
fn release_builds_and_executes_wasm_cmake_target_when_tools_are_available() {
    for tool in ["cmake", "zig", "wasmtime"] {
        if which::which(tool).is_err() {
            return;
        }
    }

    let dir = temp_project("release-wasm-cmake");
    fs::copy(
        fixture("c-hello/CMakeLists.txt"),
        dir.join("CMakeLists.txt"),
    )
    .unwrap();
    fs::copy(fixture("c-hello/main.c"), dir.join("main.c")).unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "wasm32-wasi",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "wasm32-wasi");
    assert_eq!(result["adapter"], "cmake");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    assert_eq!(result["artifact"]["format"], "WebAssembly");
    assert_eq!(result["artifact"]["architecture"], "wasm32");
    assert_eq!(result["run"]["success"], true);
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        artifact.ends_with(".wasm"),
        "unexpected artifact: {artifact}"
    );
    assert!(Path::new(artifact).is_file());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_and_executes_cmake_cross_target_when_tools_are_available() {
    for tool in ["cmake", "zig", "qemu-x86_64"] {
        if which::which(tool).is_err() {
            return;
        }
    }

    let dir = temp_project("release-cmake-cross");
    fs::copy(
        fixture("c-hello/CMakeLists.txt"),
        dir.join("CMakeLists.txt"),
    )
    .unwrap();
    fs::copy(fixture("c-hello/main.c"), dir.join("main.c")).unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "linux-x86_64-musl",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "linux-x86_64-musl");
    assert_eq!(result["adapter"], "cmake");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    assert_eq!(result["artifact"]["format"], "ELF");
    assert_eq!(result["artifact"]["architecture"], "x86_64");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_inspects_windows_cmake_target_when_zig_is_available() {
    for tool in ["cmake", "zig"] {
        if which::which(tool).is_err() {
            return;
        }
    }

    let dir = temp_project("release-cmake-windows");
    fs::copy(
        fixture("c-hello/CMakeLists.txt"),
        dir.join("CMakeLists.txt"),
    )
    .unwrap();
    fs::copy(fixture("c-hello/main.c"), dir.join("main.c")).unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "windows-x86_64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "windows-x86_64");
    assert_eq!(result["status"], "success");
    // On a Windows host this is a native build and the artifact executes;
    // cross hosts stop at inspected.
    assert_eq!(
        result["level"],
        if cfg!(windows) {
            "executed"
        } else {
            "inspected"
        }
    );
    assert_eq!(result["artifact"]["format"], "PE");
    assert_eq!(result["artifact"]["architecture"], "x86_64");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_and_executes_flint_cross_target_when_tools_are_available() {
    if which::which("zig").is_err() || which::which("qemu-x86_64").is_err() {
        return;
    }
    let Some(flintc) = flintc_path() else {
        return;
    };
    let runtime = flintc.parent().map(|root| root.join("runtime"));
    if !runtime
        .map(|runtime| runtime.join("runtime.c").is_file())
        .unwrap_or(false)
    {
        return;
    }

    let dir = temp_project("release-flint-cross");
    fs::write(
        dir.join("main.fl"),
        include_str!("fixtures/flint-hello/main.fl"),
    )
    .unwrap();

    let mut command = Command::new(binary());
    command.env("FLINTC", &flintc);
    command.args([
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "linux-x86_64-musl",
        "--format",
        "json",
    ]);

    let output = command.output().expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "linux-x86_64-musl");
    assert_eq!(result["adapter"], "flint");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    assert_eq!(result["artifact"]["format"], "ELF");
    assert_eq!(result["artifact"]["architecture"], "x86_64");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_flint_riscv_target_when_tools_are_available() {
    if which::which("zig").is_err() {
        return;
    }
    let Some(flintc) = flintc_path() else {
        return;
    };
    let runtime = flintc.parent().map(|root| root.join("runtime"));
    if !runtime
        .as_ref()
        .map(|runtime| runtime.join("runtime.c").is_file())
        .unwrap_or(false)
    {
        return;
    }

    let dir = temp_project("release-flint-riscv");
    fs::write(
        dir.join("main.fl"),
        include_str!("fixtures/flint-hello/main.fl"),
    )
    .unwrap();

    let mut command = Command::new(binary());
    command.env("FLINTC", &flintc);
    command.args([
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "linux-riscv64",
        "--format",
        "json",
    ]);

    let output = command.output().expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "linux-riscv64");
    assert_eq!(result["adapter"], "flint");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "inspected");
    assert_eq!(result["artifact"]["format"], "ELF");
    assert_eq!(result["artifact"]["architecture"], "riscv64");

    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    if let Ok(header) = Command::new("readelf").args(["-h", artifact]).output()
        && header.status.success()
    {
        let text = String::from_utf8_lossy(&header.stdout);
        assert!(
            text.contains("double-float ABI"),
            "Flint RISC-V artifact must use the lp64d ABI: {text}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_flint_windows_target_when_tools_are_available() {
    if which::which("zig").is_err() {
        return;
    }
    let Some(flintc) = flintc_path() else {
        return;
    };
    let runtime = flintc.parent().map(|root| root.join("runtime"));
    if !runtime
        .as_ref()
        .map(|runtime| runtime.join("runtime.c").is_file())
        .unwrap_or(false)
    {
        return;
    }

    let dir = temp_project("release-flint-windows");
    fs::write(
        dir.join("main.fl"),
        include_str!("fixtures/flint-hello/main.fl"),
    )
    .unwrap();

    let mut command = Command::new(binary());
    command.env("FLINTC", &flintc);
    command.args([
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "windows-x86_64",
        "--format",
        "json",
    ]);

    let output = command.output().expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "windows-x86_64");
    assert_eq!(result["adapter"], "flint");
    assert_eq!(result["status"], "success");
    assert_eq!(
        result["level"],
        if std::env::consts::OS == "windows" {
            "executed"
        } else {
            "inspected"
        }
    );
    assert_eq!(result["artifact"]["format"], "PE");
    assert_eq!(result["artifact"]["architecture"], "x86_64");
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        artifact.ends_with(".exe"),
        "unexpected artifact: {artifact}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_flint_macos_target_when_tools_are_available() {
    if which::which("zig").is_err()
        || (which::which("rcodesign").is_err() && which::which("codesign").is_err())
    {
        return;
    }
    let Some(flintc) = flintc_path() else {
        return;
    };
    let runtime = flintc.parent().map(|root| root.join("runtime"));
    if !runtime
        .as_ref()
        .map(|runtime| runtime.join("runtime.c").is_file())
        .unwrap_or(false)
    {
        return;
    }

    let dir = temp_project("release-flint-macos");
    fs::write(
        dir.join("main.fl"),
        include_str!("fixtures/flint-hello/main.fl"),
    )
    .unwrap();

    let mut command = Command::new(binary());
    command.env("FLINTC", &flintc);
    command.args([
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "macos-arm64",
        "--format",
        "json",
    ]);

    let output = command.output().expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "macos-arm64");
    assert_eq!(result["adapter"], "flint");
    assert_eq!(result["status"], "success");
    assert_eq!(
        result["level"],
        if std::env::consts::OS == "macos" && std::env::consts::ARCH == "aarch64" {
            "executed"
        } else {
            "inspected"
        }
    );
    assert_eq!(result["artifact"]["format"], "Mach-O");
    assert_eq!(result["artifact"]["architecture"], "aarch64");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_and_executes_flint_wasi_target_when_tools_are_available() {
    if which::which("zig").is_err() || which::which("wasmtime").is_err() {
        return;
    }
    let Some(flintc) = flintc_path() else {
        return;
    };
    let runtime = flintc.parent().map(|root| root.join("runtime"));
    if !runtime
        .as_ref()
        .map(|runtime| runtime.join("runtime.c").is_file())
        .unwrap_or(false)
    {
        return;
    }

    let dir = temp_project("release-flint-wasi");
    fs::write(
        dir.join("main.fl"),
        include_str!("fixtures/flint-hello/main.fl"),
    )
    .unwrap();

    let mut command = Command::new(binary());
    command.env("FLINTC", &flintc);
    command.args([
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "wasm32-wasi",
        "--format",
        "json",
    ]);

    let output = command.output().expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["target"], "wasm32-wasi");
    assert_eq!(result["adapter"], "flint");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    assert_eq!(result["artifact"]["format"], "WebAssembly");
    assert_eq!(result["artifact"]["architecture"], "wasm32");
    assert_eq!(result["run"]["success"], true);
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        artifact.ends_with(".wasm"),
        "unexpected artifact: {artifact}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_executes_project_in_subdirectory_when_path_is_relative() {
    // Regression for #1: artifact paths derived from a relative --path
    // must not be re-resolved against project_root when spawning.
    let workspace = temp_project("release-subdir");
    let inner = workspace.join("inner");
    fs::create_dir_all(inner.join("src")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.toml"), inner.join("Cargo.toml")).unwrap();
    fs::copy(fixture("rust-hello/src/main.rs"), inner.join("src/main.rs")).unwrap();

    let output = Command::new(binary())
        .current_dir(&workspace)
        .args(["release", "--path", "inner", "--format", "json"])
        .output()
        .expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        Path::new(artifact).is_absolute(),
        "artifact should be absolute: {artifact}"
    );
    assert!(
        Path::new(artifact).is_file(),
        "artifact missing: {artifact}"
    );
    let _ = fs::remove_dir_all(&workspace);
}

fn failing_rust_project(tag: &str) -> PathBuf {
    let dir = temp_project(tag);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::copy(fixture("rust-hello/Cargo.toml"), dir.join("Cargo.toml")).unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn main() { std::process::exit(3); }\n",
    )
    .unwrap();
    dir
}

#[test]
fn failed_smoke_run_keeps_artifact_in_manifest() {
    let dir = failing_rust_project("release-run-fails");
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        !output.status.success(),
        "failing artifact must fail the build"
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "failed");
    assert_eq!(result["level"], "inspected");
    let artifact = result["artifact"]["path"]
        .as_str()
        .expect("artifact must be kept");
    assert!(
        Path::new(artifact).is_file(),
        "artifact missing: {artifact}"
    );
    assert_eq!(result["run"]["success"], false);
    let checks = result["checks"].as_array().expect("checks");
    assert!(
        checks
            .iter()
            .any(|check| check["name"] == "artifact execution" && check["passed"] == false)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn no_run_flag_opts_out_of_smoke_run_but_keeps_inspection() {
    let dir = failing_rust_project("release-no-run");
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--no-run",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "inspected");
    assert!(
        result["run"].is_null(),
        "no run expected: {}",
        result["run"]
    );
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(Path::new(artifact).is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn run_artifact_false_in_config_opts_out_of_smoke_run() {
    let dir = failing_rust_project("release-config-no-run");
    fs::write(dir.join("omnibuild.yaml"), "version: 1\nverification:\n  run_tests: true\n  run_artifact: false\n  require_target_execution: false\n").unwrap();
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "inspected");
    assert!(result["run"].is_null());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn no_run_conflicts_with_require_target_execution() {
    let dir = failing_rust_project("release-require-conflict");
    fs::write(
        dir.join("omnibuild.yaml"),
        "version: 1\nverification:\n  require_target_execution: true\n",
    )
    .unwrap();
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--no-run",
        "--format",
        "json",
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("require_target_execution"),
        "stderr: {stderr}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_cross_builds_c_dependency_with_zig_cc_when_tools_are_available() {
    // Issue #3: a build script that compiles C code the way cc-rs does
    // (via CC_<target>/AR_<target>, passing --target=<rust triple>) must
    // work on a cross build. Windows is covered by the same code path but
    // its final link is blocked by issue #2, so this uses linux-x86_64.
    if which::which("zig").is_err() {
        return;
    }
    if !rust_std_available("x86_64-unknown-linux-gnu") {
        return;
    }
    if target_host_is("linux-x86_64") {
        return; // native: CC_<target> is intentionally not exported
    }

    let dir = temp_project("release-c-dep");
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"cdep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        "fn main() { println!(\"hello\"); }\n",
    )
    .unwrap();
    fs::write(
        dir.join("native.c"),
        "int omnibuild_answer(void) { return 42; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("build.rs"),
        r#"use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=native.c");
    let target = env::var("TARGET").unwrap();
    let suffix = target.replace('-', "_");
    let cc = env::var(format!("CC_{suffix}")).or_else(|_| env::var("TARGET_CC")).expect("CC_<target> not set");
    let ar = env::var(format!("AR_{suffix}")).or_else(|_| env::var("TARGET_AR")).expect("AR_<target> not set");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj = out.join("native.o");
    let st = Command::new(&cc).arg(format!("--target={target}")).arg("-c").arg("native.c").arg("-o").arg(&obj).status().expect("run cc");
    assert!(st.success(), "cc failed");
    let st = Command::new(&ar).arg("crus").arg(out.join("libnative.a")).arg(&obj).status().expect("run ar");
    assert!(st.success(), "ar failed");
}
"#,
    )
    .unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "linux-x86_64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert!(result["level"] == "inspected" || result["level"] == "executed");
    assert_eq!(result["artifact"]["format"], "ELF");
    let lib = dir.join("target/x86_64-unknown-linux-gnu/release/build");
    let archived = walk_files(&lib)
        .iter()
        .any(|path| path.ends_with("libnative.a"));
    assert!(
        archived,
        "build script should have archived libnative.a via AR_<target>"
    );
    let _ = fs::remove_dir_all(&dir);
}

fn target_host_is(id: &str) -> bool {
    // `omnibuild targets` is overkill here; the env this suite runs in has
    // a known host triple from rustc, which maps 1:1 for the linux case.
    let _ = id;
    std::env::consts::OS == "linux" && std::env::consts::ARCH == "x86_64"
}

fn walk_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk_files(&path));
            } else {
                out.push(path.display().to_string());
            }
        }
    }
    out
}

fn windows_cross_available() -> bool {
    // The zig linker wrapper only applies to cross builds; on a Windows
    // host the native MSVC/MinGW toolchain handles these cases itself.
    std::env::consts::OS != "windows"
        && which::which("zig").is_ok()
        && rust_std_available("x86_64-pc-windows-gnu")
}

fn rust_project_files(dir: &Path, main_rs: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/main.rs"), main_rs).unwrap();
}

#[test]
fn release_inspects_windows_hello_when_tools_are_available() {
    if !windows_cross_available() {
        return;
    }
    let dir = temp_project("release-windows-hello");
    rust_project_files(&dir, "fn main() { println!(\"hello\"); }\n");
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "windows-x86_64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "inspected");
    assert_eq!(result["artifact"]["format"], "PE");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_inspects_windows_cdylib_with_def_when_tools_are_available() {
    // Issue #2.1: rustc passes `-Wl,<path>.def`; the wrapper must turn it
    // into a bare `.def` positional for zig.
    if !windows_cross_available() {
        return;
    }
    let dir = temp_project("release-windows-cdylib");
    rust_project_files(&dir, "fn main() {}\n");
    fs::remove_file(dir.join("src/main.rs")).unwrap();
    fs::write(
        dir.join("src/lib.rs"),
        "#[no_mangle]\npub extern \"C\" fn answer() -> i32 { 42 }\n",
    )
    .unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"cdy\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n",
    )
    .unwrap();
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "windows-x86_64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["artifact"]["format"], "PE");
    assert_eq!(result["artifact"]["kind"], "dynamic");
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        artifact.ends_with(".dll"),
        "unexpected artifact: {artifact}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_inspects_windows_versioned_and_dll_verbatim_libs() {
    // Issue #2.2: `-lwindows.0.53.0` (import lib from windows-targets)
    // and `-lWebView2Loader.dll` must resolve via the -L dirs even
    // though rustc emits the -L arguments after the -l arguments.
    if !windows_cross_available() {
        return;
    }
    let zig = which::which("zig").expect("zig");
    let dir = temp_project("release-windows-winlib");
    rust_project_files(
        &dir,
        "extern \"C\" {\n    fn WakeByAddressSingle(addr: *const u8) -> u32;\n    fn CreateCoreWebView2Environment(a: *const u8) -> u32;\n}\nfn main() { unsafe { let x = 0u8; WakeByAddressSingle(&x); CreateCoreWebView2Environment(&x); } }\n",
    );
    let libs = dir.join("native-libs");
    fs::create_dir_all(&libs).unwrap();
    fs::write(
        dir.join("sync.def"),
        "LIBRARY Synchronization.dll\nEXPORTS\nWakeByAddressSingle\n",
    )
    .unwrap();
    let dlltool = Command::new(&zig)
        .args([
            "dlltool",
            "-d",
            dir.join("sync.def").to_str().unwrap(),
            "-l",
            libs.join("libwindows.0.53.0.a").to_str().unwrap(),
            "-m",
            "i386:x86-64",
        ])
        .output()
        .expect("run zig dlltool");
    assert!(dlltool.status.success(), "zig dlltool failed");
    fs::write(
        dir.join("wv.c"),
        "unsigned CreateCoreWebView2Environment(const void* a) { (void)a; return 0; }\n",
    )
    .unwrap();
    let shared = Command::new(&zig)
        .args([
            "cc",
            "-target",
            "x86_64-windows-gnu",
            "-shared",
            dir.join("wv.c").to_str().unwrap(),
            "-o",
            libs.join("WebView2Loader.dll").to_str().unwrap(),
        ])
        .output()
        .expect("run zig cc -shared");
    assert!(
        shared.status.success(),
        "zig cc -shared failed: {}",
        String::from_utf8_lossy(&shared.stderr)
    );
    fs::write(
        dir.join("build.rs"),
        "fn main() {\n    println!(\"cargo:rustc-link-search=native=native-libs\");\n    println!(\"cargo:rustc-link-lib=dylib=windows.0.53.0\");\n    println!(\"cargo:rustc-link-lib=dylib=WebView2Loader.dll\");\n}\n",
    )
    .unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "windows-x86_64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["artifact"]["format"], "PE");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn release_windows_build_uses_windres_shim_without_mingw() {
    // Issue #2.3: with only zig on PATH (no MinGW windres), omnibuild
    // must provide `<prefix>-windres` (zig rc translation) so crates
    // like tauri-winres/embed-resource can compile resources.
    if !windows_cross_available() {
        return;
    }
    let zig = which::which("zig").expect("zig");
    let cargo = which::which("cargo").expect("cargo");
    let dir = temp_project("release-windows-windres");
    rust_project_files(&dir, "fn main() { println!(\"hello\"); }\n");
    fs::write(
        dir.join("app.rc"),
        "1 VERSIONINFO\nFILEVERSION 1,0,0,0\nPRODUCTVERSION 1,0,0,0\nBEGIN\n  BLOCK \"StringFileInfo\"\n  BEGIN\n    BLOCK \"040904b0\"\n    BEGIN\n      VALUE \"FileDescription\", \"hello\"\n    END\n  END\nEND\n",
    )
    .unwrap();
    fs::write(
        dir.join("build.rs"),
        concat!(
            "use std::{env, path::PathBuf, process::Command};\n",
            "fn main() {\n",
            "    println!(\"cargo:rerun-if-changed=app.rc\");\n",
            "    let out = PathBuf::from(env::var(\"OUT_DIR\").unwrap()).join(\"app.res.o\");\n",
            "    let st = Command::new(\"x86_64-w64-mingw32-windres\")\n",
            "        .args([\"-i\", \"app.rc\", \"-O\", \"coff\", \"-o\"]).arg(&out)\n",
            "        .status().expect(\"run windres shim\");\n",
            "    assert!(st.success(), \"windres shim failed\");\n",
            "    println!(\"cargo:rustc-link-arg={}\", out.display());\n",
            "}\n",
        ),
    )
    .unwrap();

    // PATH with zig (symlinked) + cargo/rustc, but no MinGW tools.
    let shim_bin = dir.join("shim-bin");
    fs::create_dir_all(&shim_bin).unwrap();
    std::os::unix::fs::symlink(&zig, shim_bin.join("zig")).unwrap();
    let cargo_bin = cargo.parent().expect("cargo parent").to_path_buf();
    let path_env = format!(
        "{}:/usr/bin:/bin:{}",
        shim_bin.display(),
        cargo_bin.display()
    );
    let output = Command::new(binary())
        .env("PATH", &path_env)
        .args([
            "release",
            "--path",
            dir.to_str().unwrap(),
            "--target",
            "windows-x86_64",
            "--format",
            "json",
        ])
        .output()
        .expect("run omnibuild");
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["artifact"]["format"], "PE");
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn bare_invocation_prints_help_and_exits_zero() {
    // The smoke-run executes artifacts with no arguments; omnibuild must
    // exit 0 bare or `omnibuild release` cannot build OmniBuild itself.
    let output = run(&[]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Usage:"), "help missing: {stdout}");
}

#[test]
fn release_inspects_android_with_ndk_when_available() {
    // Issue #6: with an NDK sysroot present, android cross must link
    // (NDK clang driver or zig + NDK stub dir) and inspect as ELF.
    let ndk_env = ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"]
        .iter()
        .any(|var| std::env::var_os(var).is_some_and(|v| !v.is_empty()));
    if !ndk_env {
        return;
    }
    let dir = temp_project("release-android-ndk");
    rust_project_files(&dir, "fn main() { println!(\"hello\"); }\n");
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "android-arm64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {} buildlog: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout),
        dump_build_log(&dir)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["artifact"]["format"], "ELF");
    assert_eq!(result["artifact"]["architecture"], "aarch64");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn release_inspects_windows_arm64_with_llvm_mingw_when_available() {
    // Issue #7: gnullvm needs LLVM-MinGW clang; without it plan reports
    // Experimental and this test skips.
    let has_llvm_mingw = std::env::var_os("LLVM_MINGW_DIR")
        .map(|dir| {
            Path::new(&dir)
                .join("bin/aarch64-w64-mingw32-clang")
                .is_file()
        })
        .unwrap_or(false)
        || which::which("aarch64-w64-mingw32-clang").is_ok();
    if !has_llvm_mingw || std::env::consts::OS == "windows" {
        return;
    }
    let dir = temp_project("release-windows-arm64");
    rust_project_files(&dir, "fn main() { println!(\"hello\"); }\n");
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "windows-arm64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["artifact"]["format"], "PE");
    assert_eq!(result["artifact"]["architecture"], "aarch64");
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn project_tests_mark_cargo_project_tested_when_passing() {
    let dir = temp_project("project-tests-pass");
    rust_project_files(
        &dir,
        "fn main() { println!(\"hello\"); }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_works() { assert_eq!(2 + 2, 4); }\n}\n",
    );
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "tested");
    assert_eq!(result["test_run"]["success"], true);
    let checks = result["checks"].as_array().expect("checks");
    assert!(
        checks
            .iter()
            .any(|c| c["name"] == "project test suite" && c["passed"] == true)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn project_tests_fail_build_when_test_fails() {
    let dir = temp_project("project-tests-fail");
    rust_project_files(
        &dir,
        "fn main() { println!(\"hello\"); }\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it_fails() { assert_eq!(2 + 2, 5); }\n}\n",
    );
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        !output.status.success(),
        "failing project tests must fail the build"
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "failed");
    // Native smoke-run still executed before the test suite ran.
    assert_eq!(result["level"], "executed");
    assert_eq!(result["test_run"]["success"], false);
    assert!(
        result["artifact"]["path"]
            .as_str()
            .is_some_and(|p| Path::new(p).is_file())
    );
    let _ = fs::remove_dir_all(&dir);
}

fn go_project(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("go.mod"), "module example.com/hello\n\ngo 1.21\n").unwrap();
    fs::write(
        dir.join("main.go"),
        "package main\n\nimport \"fmt\"\n\nfunc greet() string { return \"hello\" }\n\nfunc main() { fmt.Println(greet()) }\n",
    )
    .unwrap();
    fs::write(
        dir.join("main_test.go"),
        "package main\n\nimport \"testing\"\n\nfunc TestGreet(t *testing.T) {\n\tif greet() != \"hello\" {\n\t\tt.Fatal(\"unexpected greeting\")\n\t}\n}\n",
    )
    .unwrap();
}

#[test]
fn go_builds_executes_and_tests_when_go_available() {
    if which::which("go").is_err() {
        return;
    }
    let dir = temp_project("go-hello");
    go_project(&dir);

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "go");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["level"], "tested");
    assert_eq!(result["test_run"]["success"], true);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn go_cross_builds_windows_when_go_available() {
    if which::which("go").is_err() || std::env::consts::OS == "windows" {
        return;
    }
    let dir = temp_project("go-windows");
    go_project(&dir);
    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--target",
        "windows-x86_64",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "inspected");
    assert_eq!(result["artifact"]["format"], "PE");
    assert_eq!(result["artifact"]["architecture"], "x86_64");
    let _ = fs::remove_dir_all(&dir);
}
#[test]
fn swift_builds_executes_and_tests_when_swift_available() {
    if which::which("swift").is_err() {
        return;
    }
    let dir = temp_project("swift-hello");
    fs::create_dir_all(dir.join("Sources/hello")).unwrap();
    fs::create_dir_all(dir.join("Tests/helloTests")).unwrap();
    fs::write(
        dir.join("Package.swift"),
        "// swift-tools-version:5.9\nimport PackageDescription\nlet package = Package(name: \"hello\", products: [.executable(name: \"hello\", targets: [\"hello\"])], targets: [.executableTarget(name: \"hello\", path: \"Sources/hello\"), .testTarget(name: \"helloTests\", dependencies: [\"hello\"], path: \"Tests/helloTests\")])\n",
    )
    .unwrap();
    fs::write(
        dir.join("Sources/hello/main.swift"),
        "func greet() -> String { return \"hello\" }\nprint(greet())\n",
    )
    .unwrap();
    fs::write(
        dir.join("Tests/helloTests/helloTests.swift"),
        "import XCTest\n@testable import hello\nfinal class HelloTests: XCTestCase {\n    func testGreet() { XCTAssertEqual(greet(), \"hello\") }\n}\n",
    )
    .unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "swift");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "executed");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn npm_packs_and_tests_when_node_available() {
    if which::which("npm").is_err() {
        return;
    }
    let dir = temp_project("npm-hello");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("package.json"),
        "{\"name\":\"hello\",\"version\":\"0.1.0\",\"scripts\":{\"build\":\"node -e \\\"require('fs').mkdirSync('dist',{recursive:true});require('fs').writeFileSync('dist/out.txt','hi')\\\"\",\"test\":\"node -e \\\"process.exit(0)\\\"\"}}\n",
    )
    .unwrap();
    fs::write(dir.join("index.js"), "console.log('hello');\n").unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "npm");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "inspected");
    assert_eq!(result["artifact"]["format"], "Archive");
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        artifact.ends_with(".tgz"),
        "unexpected artifact: {artifact}"
    );

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["level"], "tested");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn python_builds_wheel_and_tests_when_python_available() {
    if which::which("python3").is_err() {
        return;
    }
    let dir = temp_project("python-hello");
    fs::create_dir_all(dir.join("demo")).unwrap();
    fs::create_dir_all(dir.join("tests")).unwrap();
    fs::write(
        dir.join("pyproject.toml"),
        "[build-system]\nrequires = [\"setuptools>=61\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("demo/__init__.py"),
        "def greet():\n    return \"hello\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("tests/test_demo.py"),
        "import unittest\nimport demo\n\nclass TestDemo(unittest.TestCase):\n    def test_greet(self):\n        self.assertEqual(demo.greet(), \"hello\")\n",
    )
    .unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "python");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "inspected");
    assert_eq!(result["artifact"]["format"], "Archive");
    let artifact = result["artifact"]["path"].as_str().expect("artifact path");
    assert!(
        artifact.ends_with(".whl"),
        "unexpected artifact: {artifact}"
    );

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["level"], "tested");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn maven_builds_jar_and_tests_when_maven_available() {
    if which::which("mvn").is_err() && which::which("java").is_err() {
        return;
    }
    if which::which("mvn").is_err() {
        return;
    }
    let dir = temp_project("maven-hello");
    fs::create_dir_all(dir.join("src/main/java/demo")).unwrap();
    fs::create_dir_all(dir.join("src/test/java/demo")).unwrap();
    fs::write(
        dir.join("pom.xml"),
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<project xmlns=\"http://maven.apache.org/POM/4.0.0\"><modelVersion>4.0.0</modelVersion><groupId>demo</groupId><artifactId>demo</artifactId><version>0.1.0</version><properties><maven.compiler.source>17</maven.compiler.source><maven.compiler.target>17</maven.compiler.target><project.build.sourceEncoding>UTF-8</project.build.sourceEncoding></properties><dependencies><dependency><groupId>org.junit.jupiter</groupId><artifactId>junit-jupiter</artifactId><version>5.10.2</version><scope>test</scope></dependency></dependencies><build><plugins><plugin><groupId>org.apache.maven.plugins</groupId><artifactId>maven-surefire-plugin</artifactId><version>3.2.5</version></plugin></plugins></build></project>\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main/java/demo/App.java"),
        "package demo;\npublic class App {\n    public static String greet() { return \"hello\"; }\n    public static void main(String[] args) { System.out.println(greet()); }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/test/java/demo/AppTest.java"),
        "package demo;\nimport org.junit.jupiter.api.Test;\nimport static org.junit.jupiter.api.Assertions.assertEquals;\nclass AppTest {\n    @Test void testGreet() { assertEquals(\"hello\", App.greet()); }\n}\n",
    )
    .unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "maven");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "tested");
    assert_eq!(result["artifact"]["format"], "Archive");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn gradle_builds_jar_and_tests_when_gradle_available() {
    if which::which("gradle").is_err() {
        return;
    }
    let dir = temp_project("gradle-hello");
    fs::create_dir_all(dir.join("src/main/java/demo")).unwrap();
    fs::create_dir_all(dir.join("src/test/java/demo")).unwrap();
    fs::write(
        dir.join("build.gradle"),
        "plugins { id 'java' }\nrepositories { mavenCentral() }\ndependencies { testImplementation 'org.junit.jupiter:junit-jupiter:5.10.2'; testRuntimeOnly 'org.junit.platform:junit-platform-launcher:1.10.2' }\ntasks.named('test') { useJUnitPlatform() }\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/main/java/demo/App.java"),
        "package demo;\npublic class App {\n    public static String greet() { return \"hello\"; }\n    public static void main(String[] args) { System.out.println(greet()); }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/test/java/demo/AppTest.java"),
        "package demo;\nimport org.junit.jupiter.api.Test;\nimport static org.junit.jupiter.api.Assertions.assertEquals;\nclass AppTest {\n    @Test void testGreet() { assertEquals(\"hello\", App.greet()); }\n}\n",
    )
    .unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "gradle");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "tested");
    assert_eq!(result["artifact"]["format"], "Archive");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dotnet_builds_and_tests_when_dotnet_available() {
    if which::which("dotnet").is_err() {
        return;
    }
    let dir = temp_project("dotnet-hello");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("demo.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    <OutputType>Exe</OutputType>\n    <TargetFramework>net8.0</TargetFramework>\n    <ImplicitUsings>enable</ImplicitUsings>\n    <Nullable>enable</Nullable>\n  </PropertyGroup>\n  <ItemGroup>\n    <PackageReference Include=\"Microsoft.NET.Test.Sdk\" Version=\"17.9.0\" />\n    <PackageReference Include=\"xunit\" Version=\"2.7.0\" />\n    <PackageReference Include=\"xunit.runner.visualstudio\" Version=\"2.5.7\" />\n  </ItemGroup>\n</Project>\n",
    )
    .unwrap();
    fs::write(
        dir.join("Program.cs"),
        "Console.WriteLine(Greeter.Greet());\npublic static class Greeter { public static string Greet() => \"hello\"; }\n",
    )
    .unwrap();
    fs::write(
        dir.join("GreeterTests.cs"),
        "using Xunit;\npublic class GreeterTests {\n    [Fact] public void TestGreet() { Assert.Equal(\"hello\", Greeter.Greet()); }\n}\n",
    )
    .unwrap();

    let output = run(&[
        "release",
        "--path",
        dir.to_str().unwrap(),
        "--project-tests",
        "--format",
        "json",
    ]);
    assert!(
        output.status.success(),
        "stderr: {} stdout: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let report: Value = serde_json::from_slice(&output.stdout).expect("valid json");
    let result = &report["build"]["results"][0];
    assert_eq!(result["adapter"], "dotnet");
    assert_eq!(result["status"], "success");
    assert_eq!(result["level"], "tested");
    let _ = fs::remove_dir_all(&dir);
}
fn dump_build_log(dir: &Path) -> String {
    let mut out = String::new();
    for log in walk_files(&dir.join("dist")) {
        if log.ends_with(".log")
            && let Ok(text) = fs::read_to_string(&log)
        {
            out.push_str(&format!("--- {log} ---\n"));
            // Linker invocation lines can be enormous; surface the error
            // lines themselves plus a bounded tail for context.
            for line in text.lines().filter(|line| {
                let lower = line.to_ascii_lowercase();
                lower.contains("error") && !line.contains("error: could not compile")
            }) {
                out.push_str(&format!("{}\n", &line[..line.len().min(300)]));
            }
            let tail: String = text.chars().rev().take(1500).collect();
            out.push_str(&tail.chars().rev().collect::<String>());
            out.push('\n');
        }
    }
    out
}

fn flintc_path() -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("FLINTC").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(value));
    }
    which::which("flintc").ok()
}

fn rust_src_available() -> bool {
    let Ok(output) = Command::new("rustc").args(["--print", "sysroot"]).output() else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let sysroot = String::from_utf8_lossy(&output.stdout);
    Path::new(sysroot.trim())
        .join("lib/rustlib/src/rust/library/std")
        .is_dir()
}

fn rust_std_available(triple: &str) -> bool {
    let Ok(output) = Command::new("rustc")
        .args(["--print", "target-libdir", "--target", triple])
        .output()
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let path = String::from_utf8_lossy(&output.stdout);
    Path::new(path.trim()).is_dir()
}

fn temp_project(tag: &str) -> PathBuf {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp"));
    fs::create_dir_all(&base).expect("create test temp base");
    let dir = base.join(format!("{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create test temp dir");
    dir
}
