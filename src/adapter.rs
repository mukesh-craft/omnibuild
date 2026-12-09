use crate::{
    detect::Detection,
    exec::{self, CommandOutput, CommandSpec},
    target::{self, TargetSpec},
    toolchain,
};
use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

pub struct BuildContext<'a> {
    pub source: &'a Path,
    pub project: &'a Detection,
    pub root: &'a Path,
    pub target: &'static TargetSpec,
    pub mode: &'a str,
    pub work_dir: &'a Path,
    pub cache_root: Option<&'a Path>,
    pub timeout: Duration,
}

pub struct BuildResult {
    pub artifact: PathBuf,
    pub commands: Vec<CommandOutput>,
    pub toolchain: BTreeMap<String, String>,
}

pub trait Adapter {
    fn name(&self) -> &'static str;
    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult>;
    /// Command for the project's own test suite, when this adapter/target
    /// combination can run one on this host. `None` means no runner is
    /// available (e.g. cross target without an emulator).
    fn test_command(&self, _context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        Ok(None)
    }
}

pub fn for_build_system(build_system: &str) -> Option<Box<dyn Adapter>> {
    match build_system {
        "Cargo" => Some(Box::new(CargoAdapter)),
        "CMake" => Some(Box::new(CMakeAdapter)),
        "Flint" => Some(Box::new(FlintAdapter)),
        "Go" => Some(Box::new(GoAdapter)),
        "Maven" => Some(Box::new(MavenAdapter)),
        "Gradle" => Some(Box::new(GradleAdapter)),
        "SwiftPM" => Some(Box::new(SwiftAdapter)),
        "dotnet" => Some(Box::new(DotnetAdapter)),
        "npm" => Some(Box::new(NpmAdapter)),
        "Python" => Some(Box::new(PythonAdapter)),
        _ => None,
    }
}

struct CargoAdapter;
struct CMakeAdapter;
struct FlintAdapter;
struct GoAdapter;
struct MavenAdapter;
struct GradleAdapter;
struct SwiftAdapter;
struct DotnetAdapter;
struct NpmAdapter;
struct PythonAdapter;

fn cargo_command(context: &BuildContext<'_>, test: bool) -> Result<(CommandSpec, bool)> {
    let cross = context.target.id != target::host_id();
    let wasi = context.target.os == "wasi";
    let cargo = toolchain::check_tool("cargo", None, None);
    let Some(cargo_path) = cargo.path else {
        bail!("cargo not found; install a Rust toolchain");
    };

    fs::create_dir_all(context.work_dir)
        .with_context(|| format!("cannot create {}", context.work_dir.display()))?;

    let std_installed = !cross || toolchain::rust_std_installed(context.target.rust_triple);
    let build_std = cross && !std_installed;
    if build_std && !toolchain::rust_src_installed() {
        bail!(
            "Rust std for `{}` is not installed and rust-src is missing; install the target std or rust-src",
            context.target.rust_triple
        );
    }
    if cross
        && context.target.os == "windows"
        && context.target.arch == "aarch64"
        && toolchain::find_llvm_mingw(context.target.arch).is_none()
    {
        bail!(
            "Rust aarch64-pc-windows-gnullvm expects an LLVM-MinGW (lld-link/ucrt) linker; install LLVM-MinGW or set LLVM_MINGW_DIR (zig cc provides a MinGW-gnu link instead)"
        );
    }
    if cross
        && context.target.os == "android"
        && toolchain::android_ndk_lib_dir(context.target).is_none()
    {
        bail!(
            "cross-building for Android needs an Android NDK sysroot (libdl/liblog/libm stubs): set ANDROID_NDK_HOME or install the NDK under $ANDROID_SDK_ROOT/ndk, or run OmniBuild on Android (Termux) instead"
        );
    }
    if build_std && wasi {
        // Fail fast instead of compiling std for minutes and dying
        // in rust-lld: a build-std sysroot has no WASI crt1/libc.a.
        bail!(
            "Rust std for `{}` is not installed and `-Z build-std` cannot link WASI binaries (no crt1-command.o/libc.a in a build-std sysroot); install the target std with `rustup target add {}`",
            context.target.rust_triple,
            context.target.rust_triple
        );
    }

    let mut spec = CommandSpec::new(PathBuf::from(cargo_path), context.root);
    spec.arg(if test { "test" } else { "build" });
    let release = context.mode != "debug";
    if release {
        spec.arg("--release");
    }
    if cross {
        spec.arg("--target");
        spec.arg(context.target.rust_triple);
    }
    if build_std {
        spec.arg("-Z");
        spec.arg("build-std=std,panic_abort");
        spec.env("RUSTC_BOOTSTRAP", "1");
    }
    if cross && !wasi {
        let linker = write_cross_linker(context)?;
        spec.env(cargo_linker_env(context.target.rust_triple), linker);
        if context.target.abi == "musl" {
            let flags = std::env::var("RUSTFLAGS").unwrap_or_default();
            spec.env(
                "RUSTFLAGS",
                format!("{} -C link-self-contained=no", flags).trim(),
            );
        }
    }
    // Issue #3: export per-target CC/CXX/AR (zig cc/c++/ar wrappers) so
    // cc-rs C dependencies cross-compile instead of looking for a
    // host-prefixed mingw gcc that does not exist. For WASI, zig is
    // optional (pure-Rust WASI builds must not regress).
    if cross && let Some(tools) = write_cargo_cross_tools(context, !wasi)? {
        for (tool, path) in [("CC", &tools.cc), ("CXX", &tools.cxx), ("AR", &tools.ar)] {
            for name in cc_env_names(context.target.rust_triple, tool) {
                if std::env::var_os(&name).is_none() {
                    spec.env(name, path.clone());
                }
            }
        }
    }
    if test && cross {
        let runner = if context.target.id == "linux-x86_64-musl" {
            toolchain::check_tool("qemu-x86_64", None, None).path
        } else if wasi {
            toolchain::check_tool("wasmtime", None, None).path
        } else {
            None
        };
        if let Some(runner) = runner {
            spec.env(
                format!(
                    "CARGO_TARGET_{}_RUNNER",
                    context
                        .target
                        .rust_triple
                        .replace(['-', '.'], "_")
                        .to_uppercase()
                ),
                runner,
            );
        }
    }
    if context.target.os == "windows"
        && let Some(path) = write_windows_binutils(context)?
    {
        let current = std::env::var("PATH").unwrap_or_default();
        let joined = std::env::join_paths(
            std::iter::once(std::path::PathBuf::from(&path)).chain(std::env::split_paths(&current)),
        )
        .context("cannot construct PATH for Windows cross-tools")?;
        spec.env("PATH", joined.to_string_lossy().to_string());
    }
    if context.target.os == "windows" {
        let epoch = std::env::var("SOURCE_DATE_EPOCH").unwrap_or_else(|_| "0".to_string());
        spec.env("SOURCE_DATE_EPOCH", epoch);
    }
    if context.root.join("Cargo.lock").exists() {
        spec.arg("--locked");
    }
    spec.env("CARGO_TERM_COLOR", "never");
    Ok((spec, build_std))
}

impl Adapter for CargoAdapter {
    fn name(&self) -> &'static str {
        "cargo"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let cross = context.target.id != target::host_id();
        let wasi = context.target.os == "wasi";
        let (mut spec, build_std) = cargo_command(context, false)?;
        let release = context.mode != "debug";
        spec.timeout(context.timeout);

        let log_path = context.work_dir.join("build.log");
        let command = exec::run(&spec, &log_path)?;
        if !command.success {
            bail!(
                "cargo build failed{}; see {}",
                if command.timed_out {
                    " (timed out)"
                } else {
                    ""
                },
                log_path.display()
            );
        }

        let profile = if release { "release" } else { "debug" };
        let profile_dir = if cross {
            context
                .root
                .join("target")
                .join(context.target.rust_triple)
                .join(profile)
        } else {
            context.root.join("target").join(profile)
        };
        let artifact = if wasi {
            find_wasm_artifact(&profile_dir, &context.project.name)?
        } else {
            find_executable(&profile_dir, &context.project.name)?
        };
        let destination = context
            .work_dir
            .join(artifact.file_name().unwrap_or_default());
        fs::copy(&artifact, &destination).with_context(|| {
            format!(
                "cannot copy artifact {} to {}",
                artifact.display(),
                destination.display()
            )
        })?;

        let mut commands = vec![command];
        if context.target.os == "macos" {
            commands.push(sign_macos_artifact(context, &destination)?);
        }

        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of("cargo", &["--version"]) {
            versions.insert("cargo".to_string(), version);
        }
        if let Some(version) = toolchain::version_of("rustc", &["--version"]) {
            versions.insert("rustc".to_string(), version);
        }
        if build_std {
            versions.insert("rust_std".to_string(), "built from rust-src".to_string());
        }
        if context.target.os == "macos" {
            for signer in ["rcodesign", "codesign"] {
                if let Some(version) = toolchain::version_of(signer, &["--version"]) {
                    versions.insert(signer.to_string(), version);
                    break;
                }
            }
        }

        Ok(BuildResult {
            artifact: destination,
            commands,
            toolchain: versions,
        })
    }
    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        let cross = context.target.id != target::host_id();
        if cross {
            let runner_available = if context.target.id == "linux-x86_64-musl" {
                toolchain::check_tool("qemu-x86_64", None, None).available
            } else if context.target.os == "wasi" {
                toolchain::check_tool("wasmtime", None, None).available
            } else {
                false
            };
            if !runner_available {
                return Ok(None);
            }
        }
        let (mut spec, _) = cargo_command(context, true)?;
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

impl Adapter for CMakeAdapter {
    fn name(&self) -> &'static str {
        "cmake"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let cross = context.target.id != target::host_id();
        let cmake = toolchain::check_tool("cmake", None, Some(&toolchain::install_hint("cmake")));
        let Some(cmake_path) = cmake.path else {
            bail!("cmake not found; install it to use the CMake adapter");
        };

        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;

        let build_dir = context.work_dir.join("build");
        let build_type = if context.mode == "debug" {
            "Debug"
        } else {
            "Release"
        };

        let mut configure = CommandSpec::new(PathBuf::from(&cmake_path), context.root);
        configure.arg("-S");
        configure.arg(context.root.display().to_string());
        configure.arg("-B");
        configure.arg(build_dir.display().to_string());
        // Ninja on Windows needs a cl.exe-capable environment (vcvars)
        // that plain shells do not have; the default generator (Visual
        // Studio) discovers the compiler itself there.
        if !cfg!(windows) && toolchain::check_tool("ninja", None, None).available {
            configure.arg("-G");
            configure.arg("Ninja");
        }
        configure.arg(format!("-DCMAKE_BUILD_TYPE={build_type}"));

        let mut versions = BTreeMap::new();
        if cross {
            if !matches!(context.target.os, "linux" | "windows" | "wasi") {
                bail!(
                    "CMake cross-build for `{}` is not implemented yet",
                    context.target.os
                );
            }
            let zig = toolchain::check_tool("zig", None, Some(&toolchain::install_hint("zig")));
            let Some(zig_path) = zig.path else {
                bail!("zig not found; cross C/C++ requires zig");
            };
            let toolchain_file = write_cmake_toolchain(context, &zig_path)?;
            configure.arg(format!(
                "-DCMAKE_TOOLCHAIN_FILE={}",
                toolchain_file.display()
            ));
            if let Some(version) = toolchain::version_of(&zig_path, &["version"]) {
                versions.insert("zig".to_string(), version);
            }
        }

        configure.timeout(context.timeout);
        let configure_log = context.work_dir.join("configure.log");
        let configure_output = exec::run(&configure, &configure_log)?;
        if !configure_output.success {
            bail!(
                "cmake configure failed{}; see {}",
                if configure_output.timed_out {
                    " (timed out)"
                } else {
                    ""
                },
                configure_log.display()
            );
        }

        let mut build = CommandSpec::new(PathBuf::from(&cmake_path), context.root);
        build.arg("--build");
        build.arg(build_dir.display().to_string());
        build.arg("--config");
        build.arg(build_type);
        build.arg("--parallel");
        build.timeout(context.timeout);
        let build_log = context.work_dir.join("build.log");
        let build_output = exec::run(&build, &build_log)?;
        if !build_output.success {
            bail!(
                "cmake build failed{}; see {}",
                if build_output.timed_out {
                    " (timed out)"
                } else {
                    ""
                },
                build_log.display()
            );
        }

        let artifact = find_cmake_artifact(&build_dir, &context.project.name)?;
        let destination = context
            .work_dir
            .join(artifact.file_name().unwrap_or_default());
        let destination =
            if context.target.binary_format == "WebAssembly" && destination.extension().is_none() {
                destination.with_extension("wasm")
            } else {
                destination
            };
        fs::copy(&artifact, &destination).with_context(|| {
            format!(
                "cannot copy artifact {} to {}",
                artifact.display(),
                destination.display()
            )
        })?;

        if let Some(version) = toolchain::version_of(&cmake_path, &["--version"]) {
            versions.insert("cmake".to_string(), version);
        }

        Ok(BuildResult {
            artifact: destination,
            commands: vec![configure_output, build_output],
            toolchain: versions,
        })
    }
    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        if context.target.id != target::host_id() {
            // ctest cross runs need an emulator/setup this adapter does
            // not configure; only native test suites are supported.
            return Ok(None);
        }
        let ctest = toolchain::check_tool("ctest", None, Some(&toolchain::install_hint("cmake")));
        let Some(ctest_path) = ctest.path else {
            bail!("ctest not found; install CMake to run the test suite");
        };
        let mut spec = CommandSpec::new(PathBuf::from(ctest_path), context.root);
        spec.arg("--test-dir");
        spec.arg(context.work_dir.join("build").display().to_string());
        spec.arg("--output-on-failure");
        if cfg!(windows) {
            spec.arg("--build-config");
            spec.arg(if context.mode == "debug" {
                "Debug"
            } else {
                "Release"
            });
        }
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

fn write_cmake_toolchain(context: &BuildContext<'_>, zig: &str) -> Result<PathBuf> {
    let dir = context.work_dir.join("zig-toolchain");
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;

    write_wrapper(
        &dir.join("zig-cc"),
        zig,
        &["cc", "-target", context.target.zig_triple],
    )?;
    write_wrapper(
        &dir.join("zig-c++"),
        zig,
        &["c++", "-target", context.target.zig_triple],
    )?;
    write_wrapper(&dir.join("zig-ar"), zig, &["ar"])?;
    write_wrapper(&dir.join("zig-ranlib"), zig, &["ranlib"])?;

    let system = match context.target.os {
        "linux" => "Linux",
        "windows" => "Windows",
        "wasi" => "WASI",
        other => bail!("unsupported CMake cross system `{other}`"),
    };

    let mut toolchain = String::new();
    toolchain.push_str(&format!("set(CMAKE_SYSTEM_NAME {system})\n"));
    toolchain.push_str(&format!(
        "set(CMAKE_SYSTEM_PROCESSOR {})\n",
        context.target.arch
    ));
    toolchain.push_str(&format!(
        "set(CMAKE_C_COMPILER \"{}\")\n",
        dir.join("zig-cc").display()
    ));
    toolchain.push_str(&format!(
        "set(CMAKE_CXX_COMPILER \"{}\")\n",
        dir.join("zig-c++").display()
    ));
    toolchain.push_str(&format!(
        "set(CMAKE_AR \"{}\")\n",
        dir.join("zig-ar").display()
    ));
    toolchain.push_str(&format!(
        "set(CMAKE_RANLIB \"{}\")\n",
        dir.join("zig-ranlib").display()
    ));
    toolchain.push_str("set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)\n");
    if context.target.abi == "musl" {
        toolchain.push_str("set(CMAKE_EXE_LINKER_FLAGS_INIT \"-static\")\n");
    }

    let path = dir.join("toolchain.cmake");
    fs::write(&path, toolchain).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(path)
}

fn write_wrapper(path: &Path, program: &str, args: &[&str]) -> Result<()> {
    let mut script = String::from("#!/bin/sh\nexec ");
    script.push_str(&shell_quote(program));
    for arg in args {
        script.push(' ');
        script.push_str(&shell_quote(arg));
    }
    script.push_str(" \"$@\"\n");
    fs::write(path, script).with_context(|| format!("cannot write {}", path.display()))?;
    make_executable(path)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path)
        .with_context(|| format!("cannot stat {}", path.display()))?
        .permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)
        .with_context(|| format!("cannot mark {} executable", path.display()))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> Result<()> {
    Ok(())
}

fn find_cmake_artifact(dir: &Path, name: &str) -> Result<PathBuf> {
    let names = [
        name.to_string(),
        format!("{name}.exe"),
        format!("{name}.wasm"),
    ];
    for candidate in &names {
        let path = dir.join(candidate);
        if path.is_file() {
            return Ok(path);
        }
    }

    let mut matches = Vec::new();
    for entry in walkdir::WalkDir::new(dir)
        .max_depth(4)
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.into_path();
        if path
            .components()
            .any(|component| component.as_os_str() == "CMakeFiles")
        {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if names.iter().any(|candidate| candidate == file_name) {
            matches.push(path);
        }
    }
    matches.sort();
    matches.into_iter().next().ok_or_else(|| {
        anyhow!(
            "no CMake artifact named `{name}` found under {}",
            dir.display()
        )
    })
}

pub(crate) fn go_os_arch(spec: &TargetSpec) -> Result<(&'static str, &'static str)> {
    let goos = match spec.os {
        "linux" => "linux",
        "windows" => "windows",
        "macos" => "darwin",
        "android" => "android",
        "wasi" => "wasip1",
        other => bail!("Go cross-build for OS `{other}` is not supported"),
    };
    let goarch = match spec.arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "riscv64" => "riscv64",
        "wasm32" => "wasm",
        "arm" => "arm",
        other => bail!("Go cross-build for architecture `{other}` is not supported"),
    };
    Ok((goos, goarch))
}

impl Adapter for GoAdapter {
    fn name(&self) -> &'static str {
        "go"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let go = toolchain::check_tool("go", None, Some(&toolchain::install_hint("go")));
        let Some(go_path) = go.path else {
            bail!("go not found; install the Go toolchain");
        };
        let (goos, goarch) = go_os_arch(context.target)?;
        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
        let artifact_name = if context.target.os == "windows" {
            format!("{}.exe", context.project.name)
        } else {
            context.project.name.clone()
        };
        let destination = context.work_dir.join(&artifact_name);
        let mut spec = CommandSpec::new(PathBuf::from(go_path), context.root);
        spec.arg("build");
        spec.arg("-trimpath");
        spec.arg("-o");
        spec.arg(destination.display().to_string());
        spec.arg(".");
        spec.env("GOOS", goos);
        spec.env("GOARCH", goarch);
        spec.env("CGO_ENABLED", "0");
        spec.timeout(context.timeout);
        let log_path = context.work_dir.join("build.log");
        let command = exec::run(&spec, &log_path)?;
        if !command.success {
            bail!(
                "go build failed{}; see {}",
                if command.timed_out {
                    " (timed out)"
                } else {
                    ""
                },
                log_path.display()
            );
        }
        if !destination.is_file() {
            bail!(
                "go build reported success but no artifact exists at {}",
                destination.display()
            );
        }
        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of("go", &["version"]) {
            versions.insert("go".to_string(), version);
        }
        Ok(BuildResult {
            artifact: destination,
            commands: vec![command],
            toolchain: versions,
        })
    }

    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        if context.target.id != target::host_id() {
            // Cross test binaries cannot run without an emulator/runner.
            return Ok(None);
        }
        let go = toolchain::check_tool("go", None, Some(&toolchain::install_hint("go")));
        let Some(go_path) = go.path else {
            bail!("go not found; install the Go toolchain");
        };
        let (goos, goarch) = go_os_arch(context.target)?;
        let mut spec = CommandSpec::new(PathBuf::from(go_path), context.root);
        spec.arg("test");
        spec.arg("./...");
        spec.env("GOOS", goos);
        spec.env("GOARCH", goarch);
        spec.env("CGO_ENABLED", "0");
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

fn exec_checked(spec: &CommandSpec, log_path: &Path, what: &str) -> Result<CommandOutput> {
    let command = exec::run(spec, log_path)?;
    if !command.success {
        bail!(
            "{what} failed{}; see {}",
            if command.timed_out {
                " (timed out)"
            } else {
                ""
            },
            log_path.display()
        );
    }
    Ok(command)
}

fn copy_to_work_dir(context: &BuildContext<'_>, src: &Path) -> Result<PathBuf> {
    let file_name = src
        .file_name()
        .ok_or_else(|| anyhow!("artifact {} has no file name", src.display()))?;
    let destination = context.work_dir.join(file_name);
    fs::copy(src, &destination).with_context(|| {
        format!(
            "cannot copy artifact {} to {}",
            src.display(),
            destination.display()
        )
    })?;
    Ok(destination)
}

fn maven_program(context: &BuildContext<'_>) -> Result<PathBuf> {
    let wrapper = context.root.join("mvnw");
    if wrapper.is_file() {
        return Ok(wrapper);
    }
    toolchain::check_tool("mvn", None, Some(&toolchain::install_hint("maven")))
        .path
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("mvn not found; install Maven (or commit mvnw)"))
}

fn gradle_program(context: &BuildContext<'_>) -> Result<PathBuf> {
    let wrapper = context.root.join("gradlew");
    if wrapper.is_file() {
        return Ok(wrapper);
    }
    toolchain::check_tool("gradle", None, Some(&toolchain::install_hint("gradle")))
        .path
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("gradle not found; install Gradle (or commit gradlew)"))
}

fn find_jar_artifact(dir: &Path) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            if path.is_file()
                && name.ends_with(".jar")
                && !name.ends_with("-sources.jar")
                && !name.ends_with("-javadoc.jar")
            {
                candidates.push(path);
            }
        }
    }
    candidates.sort();
    // Prefer a fat/shadow jar when the build produced one.
    if let Some(fat) = candidates.iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("-all.jar"))
    }) {
        return Ok(fat.clone());
    }
    candidates
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no jar artifact found under {}", dir.display()))
}

impl Adapter for MavenAdapter {
    fn name(&self) -> &'static str {
        "maven"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let program = maven_program(context)?;
        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
        let mut spec = CommandSpec::new(program.clone(), context.root);
        spec.arg("-B");
        spec.arg("-DskipTests");
        spec.arg("package");
        spec.timeout(context.timeout);
        let log_path = context.work_dir.join("build.log");
        let command = exec_checked(&spec, &log_path, "mvn package")?;
        let artifact_src = find_jar_artifact(&context.root.join("target"))?;
        let destination = copy_to_work_dir(context, &artifact_src)?;
        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of(&program.display().to_string(), &["--version"])
        {
            versions.insert("maven".to_string(), version);
        }
        Ok(BuildResult {
            artifact: destination,
            commands: vec![command],
            toolchain: versions,
        })
    }

    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        let program = maven_program(context)?;
        let mut spec = CommandSpec::new(program, context.root);
        spec.arg("-B");
        spec.arg("test");
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

impl Adapter for GradleAdapter {
    fn name(&self) -> &'static str {
        "gradle"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let program = gradle_program(context)?;
        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
        let mut spec = CommandSpec::new(program.clone(), context.root);
        spec.arg("build");
        spec.arg("-x");
        spec.arg("test");
        spec.arg("--console=plain");
        spec.arg("--no-daemon");
        spec.timeout(context.timeout);
        let log_path = context.work_dir.join("build.log");
        let command = exec_checked(&spec, &log_path, "gradle build")?;
        let artifact_src = find_jar_artifact(&context.root.join("build/libs"))?;
        let destination = copy_to_work_dir(context, &artifact_src)?;
        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of(&program.display().to_string(), &["--version"])
        {
            versions.insert("gradle".to_string(), version);
        }
        Ok(BuildResult {
            artifact: destination,
            commands: vec![command],
            toolchain: versions,
        })
    }

    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        let program = gradle_program(context)?;
        let mut spec = CommandSpec::new(program, context.root);
        spec.arg("test");
        spec.arg("--console=plain");
        spec.arg("--no-daemon");
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

impl Adapter for SwiftAdapter {
    fn name(&self) -> &'static str {
        "swift"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        if context.target.id != target::host_id() {
            bail!(
                "Swift cross-builds need an explicit SDK (--swift-sdk); only native Swift builds are supported"
            );
        }
        let swift = toolchain::check_tool("swift", None, Some(&toolchain::install_hint("swift")));
        let Some(swift_path) = swift.path else {
            bail!("swift not found; install a Swift toolchain");
        };
        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
        let configuration = if context.mode == "debug" {
            "debug"
        } else {
            "release"
        };
        let mut spec = CommandSpec::new(PathBuf::from(swift_path), context.root);
        spec.arg("build");
        spec.arg("-c");
        spec.arg(configuration);
        spec.timeout(context.timeout);
        let log_path = context.work_dir.join("build.log");
        let command = exec_checked(&spec, &log_path, "swift build")?;
        let build_dir = context.root.join(".build").join(configuration);
        let preferred = build_dir.join(&context.project.name);
        let artifact_src = if preferred.is_file() {
            preferred
        } else {
            find_swift_executable(&build_dir)?
        };
        let destination = copy_to_work_dir(context, &artifact_src)?;
        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of("swift", &["--version"]) {
            versions.insert("swift".to_string(), version);
        }
        Ok(BuildResult {
            artifact: destination,
            commands: vec![command],
            toolchain: versions,
        })
    }

    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        if context.target.id != target::host_id() {
            return Ok(None);
        }
        let swift = toolchain::check_tool("swift", None, Some(&toolchain::install_hint("swift")));
        let Some(swift_path) = swift.path else {
            bail!("swift not found; install a Swift toolchain");
        };
        let mut spec = CommandSpec::new(PathBuf::from(swift_path), context.root);
        spec.arg("test");
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

fn find_swift_executable(dir: &Path) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(md) = entry.metadata()
                    && md.permissions().mode() & 0o111 == 0
                {
                    continue;
                }
            }
            candidates.push(path);
        }
    }
    candidates.sort();
    candidates
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no Swift executable artifact found under {}", dir.display()))
}

pub(crate) fn dotnet_rid(spec: &TargetSpec) -> Result<&'static str> {
    match (spec.os, spec.arch) {
        ("linux", "x86_64") => Ok("linux-x64"),
        ("linux", "aarch64") => Ok("linux-arm64"),
        ("windows", "x86_64") => Ok("win-x64"),
        ("windows", "aarch64") => Ok("win-arm64"),
        ("macos", "aarch64") => Ok("osx-arm64"),
        ("macos", "x86_64") => Ok("osx-x64"),
        _ => bail!(
            "dotnet publish for `{}` needs a supported runtime identifier (linux/windows/macos x64/arm64)",
            spec.id
        ),
    }
}

fn dotnet_project_file(root: &Path) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    for entry in fs::read_dir(root).with_context(|| format!("cannot read {}", root.display()))? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        if path.is_file() && (name.ends_with(".csproj") || name.ends_with(".sln")) {
            candidates.push(path);
        }
    }
    candidates.sort();
    candidates
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no .csproj or .sln found under {}", root.display()))
}

impl Adapter for DotnetAdapter {
    fn name(&self) -> &'static str {
        "dotnet"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let dotnet =
            toolchain::check_tool("dotnet", None, Some(&toolchain::install_hint("dotnet")));
        let Some(dotnet_path) = dotnet.path else {
            bail!("dotnet not found; install the .NET SDK");
        };
        let rid = dotnet_rid(context.target)?;
        let project = dotnet_project_file(context.root)?;
        let stem = project
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&context.project.name)
            .to_string();
        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
        let publish_dir = context.work_dir.join("publish");
        let configuration = if context.mode == "debug" {
            "Debug"
        } else {
            "Release"
        };
        let mut spec = CommandSpec::new(PathBuf::from(dotnet_path), context.root);
        spec.arg("publish");
        spec.arg(project.display().to_string());
        spec.arg("-c");
        spec.arg(configuration);
        spec.arg("-r");
        spec.arg(rid);
        // Self-contained single-file: the artifact must run standalone
        // (a framework-dependent apphost dies without its dll/config).
        spec.arg("--self-contained");
        spec.arg("true");
        spec.arg("-p:PublishSingleFile=true");
        spec.arg("-o");
        spec.arg(publish_dir.display().to_string());
        spec.timeout(context.timeout);
        let log_path = context.work_dir.join("build.log");
        let command = exec_checked(&spec, &log_path, "dotnet publish")?;
        let apphost_name = if context.target.os == "windows" {
            format!("{stem}.exe")
        } else {
            stem.clone()
        };
        let apphost = publish_dir.join(&apphost_name);
        let artifact_src = if apphost.is_file() {
            apphost
        } else {
            publish_dir.join(format!("{stem}.dll"))
        };
        if !artifact_src.is_file() {
            bail!(
                "dotnet publish reported success but no apphost/dll exists at {}",
                artifact_src.display()
            );
        }
        let destination = copy_to_work_dir(context, &artifact_src)?;
        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of("dotnet", &["--version"]) {
            versions.insert("dotnet".to_string(), version);
        }
        Ok(BuildResult {
            artifact: destination,
            commands: vec![command],
            toolchain: versions,
        })
    }

    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        if context.target.id != target::host_id() {
            return Ok(None);
        }
        let dotnet =
            toolchain::check_tool("dotnet", None, Some(&toolchain::install_hint("dotnet")));
        let Some(dotnet_path) = dotnet.path else {
            bail!("dotnet not found; install the .NET SDK");
        };
        let project = dotnet_project_file(context.root)?;
        let mut spec = CommandSpec::new(PathBuf::from(dotnet_path), context.root);
        spec.arg("test");
        spec.arg(project.display().to_string());
        spec.arg("-c");
        spec.arg(if context.mode == "debug" {
            "Debug"
        } else {
            "Release"
        });
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

fn package_json_script(root: &Path, script: &str) -> bool {
    let Ok(text) = fs::read_to_string(root.join("package.json")) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    value.get("scripts").and_then(|s| s.get(script)).is_some()
}

impl Adapter for NpmAdapter {
    fn name(&self) -> &'static str {
        "npm"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let npm = toolchain::check_tool("npm", None, Some(&toolchain::install_hint("npm")));
        let Some(npm_path) = npm.path else {
            bail!("npm not found; install Node.js");
        };
        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
        let mut commands = Vec::new();
        let mut install = CommandSpec::new(PathBuf::from(&npm_path), context.root);
        if context.root.join("package-lock.json").is_file() {
            install.arg("ci");
        } else {
            install.arg("install");
        }
        install.timeout(context.timeout);
        let install_log = context.work_dir.join("npm-install.log");
        commands.push(exec_checked(&install, &install_log, "npm install")?);
        if package_json_script(context.root, "build") {
            let mut build = CommandSpec::new(PathBuf::from(&npm_path), context.root);
            build.arg("run");
            build.arg("build");
            build.timeout(context.timeout);
            let build_log = context.work_dir.join("build.log");
            commands.push(exec_checked(&build, &build_log, "npm run build")?);
        }
        let mut pack = CommandSpec::new(PathBuf::from(&npm_path), context.root);
        pack.arg("pack");
        pack.arg("--pack-destination");
        pack.arg(context.work_dir.display().to_string());
        pack.timeout(context.timeout);
        let pack_log = context.work_dir.join("npm-pack.log");
        commands.push(exec_checked(&pack, &pack_log, "npm pack")?);
        let mut tarballs: Vec<PathBuf> = fs::read_dir(context.work_dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e == "tgz" || e == "tar.gz")
                    || p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.ends_with(".tgz"))
            })
            .collect();
        tarballs.sort();
        let destination = tarballs.into_iter().next().ok_or_else(|| {
            anyhow!(
                "npm pack reported success but no tarball exists in {}",
                context.work_dir.display()
            )
        })?;
        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of("npm", &["--version"]) {
            versions.insert("npm".to_string(), version);
        }
        Ok(BuildResult {
            artifact: destination,
            commands,
            toolchain: versions,
        })
    }

    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        if !package_json_script(context.root, "test") {
            return Ok(None);
        }
        let npm = toolchain::check_tool("npm", None, Some(&toolchain::install_hint("npm")));
        let Some(npm_path) = npm.path else {
            bail!("npm not found; install Node.js");
        };
        let mut spec = CommandSpec::new(PathBuf::from(npm_path), context.root);
        spec.arg("test");
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

impl Adapter for PythonAdapter {
    fn name(&self) -> &'static str {
        "python"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        let python =
            toolchain::check_tool("python3", None, Some(&toolchain::install_hint("python3")));
        let Some(python_path) = python.path else {
            bail!("python3 not found; install Python 3");
        };
        fs::create_dir_all(context.work_dir)
            .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
        let wheel_dir = context.work_dir.join("wheelhouse");
        fs::create_dir_all(&wheel_dir)?;
        let mut spec = CommandSpec::new(PathBuf::from(python_path), context.root);
        spec.arg("-m");
        spec.arg("pip");
        spec.arg("wheel");
        spec.arg(".");
        spec.arg("-w");
        spec.arg(wheel_dir.display().to_string());
        spec.arg("--no-deps");
        spec.timeout(context.timeout);
        let log_path = context.work_dir.join("build.log");
        let command = exec_checked(&spec, &log_path, "pip wheel")?;
        let mut wheels: Vec<PathBuf> = fs::read_dir(&wheel_dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e == "whl")
            })
            .collect();
        wheels.sort();
        let wheel_src = wheels.into_iter().next().ok_or_else(|| {
            anyhow!(
                "pip wheel reported success but no wheel exists in {}",
                wheel_dir.display()
            )
        })?;
        let destination = copy_to_work_dir(context, &wheel_src)?;
        let mut versions = BTreeMap::new();
        if let Some(version) = toolchain::version_of("python3", &["--version"]) {
            versions.insert("python3".to_string(), version);
        }
        Ok(BuildResult {
            artifact: destination,
            commands: vec![command],
            toolchain: versions,
        })
    }

    fn test_command(&self, context: &BuildContext<'_>) -> Result<Option<CommandSpec>> {
        let python =
            toolchain::check_tool("python3", None, Some(&toolchain::install_hint("python3")));
        let Some(python_path) = python.path else {
            bail!("python3 not found; install Python 3");
        };
        let pytest_ok = std::process::Command::new(&python_path)
            .args(["-m", "pytest", "--version"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let mut spec = CommandSpec::new(PathBuf::from(python_path), context.root);
        if pytest_ok {
            spec.arg("-m");
            spec.arg("pytest");
            spec.arg("-q");
        } else {
            spec.arg("-m");
            spec.arg("unittest");
            spec.arg("discover");
            // Discover from tests/ when present: `discover -s .` does not
            // descend into a non-package tests/ directory (0 tests ran,
            // which is a silent pass on old Pythons and exit 5 on 3.12+).
            let start_dir = if context.root.join("tests").is_dir() {
                "tests"
            } else {
                "."
            };
            spec.arg("-s");
            spec.arg(start_dir);
            spec.arg("-p");
            spec.arg("test_*.py");
            if start_dir == "." {
                spec.arg("-t");
                spec.arg(".");
            }
        }
        spec.timeout(context.timeout);
        Ok(Some(spec))
    }
}

impl Adapter for FlintAdapter {
    fn name(&self) -> &'static str {
        "flint"
    }

    fn build(&self, context: &BuildContext<'_>) -> Result<BuildResult> {
        if context.target.os == "wasi" {
            build_flint_wasi(context)
        } else if context.target.id == target::host_id() {
            build_flint_native(context)
        } else {
            build_flint_cross(context)
        }
    }
}

fn build_flint_native(context: &BuildContext<'_>) -> Result<BuildResult> {
    let flintc = toolchain::check_tool(
        "flintc",
        Some("FLINTC"),
        Some("set FLINTC or add flintc to PATH"),
    );
    let Some(flintc_path) = flintc.path else {
        bail!("flintc not found; set FLINTC or add flintc to PATH");
    };

    fs::create_dir_all(context.work_dir)
        .with_context(|| format!("cannot create {}", context.work_dir.display()))?;

    let main = flint_main(context)?;
    let mut artifact = context.work_dir.join(&context.project.name);
    if cfg!(windows) {
        artifact.set_extension("exe");
    }

    let mut spec = CommandSpec::new(PathBuf::from(flintc_path), context.root);
    spec.arg(main.display().to_string());
    spec.arg("-o");
    spec.arg(artifact.display().to_string());
    spec.arg("--no-run");
    spec.timeout(context.timeout);

    let log_path = context.work_dir.join("build.log");
    let command = exec::run(&spec, &log_path)?;
    if !command.success {
        bail!(
            "flintc build failed{}; see {}",
            if command.timed_out {
                " (timed out)"
            } else {
                ""
            },
            log_path.display()
        );
    }
    if !artifact.is_file() {
        bail!(
            "flintc reported success but no artifact exists at {}",
            artifact.display()
        );
    }

    let mut versions = BTreeMap::new();
    if let Some(version) = toolchain::version_of("flintc", &["--version"]) {
        versions.insert("flintc".to_string(), version);
    }
    if let Some(version) = toolchain::version_of("clang", &["--version"]) {
        versions.insert("clang".to_string(), version);
    }

    Ok(BuildResult {
        artifact,
        commands: vec![command],
        toolchain: versions,
    })
}

fn build_flint_cross(context: &BuildContext<'_>) -> Result<BuildResult> {
    if !matches!(context.target.os, "linux" | "windows" | "macos") {
        bail!(
            "Flint cross-link is implemented for Linux, Windows and macOS targets; `{}` needs a native Flint runtime",
            context.target.id
        );
    }

    let flintc = toolchain::check_tool(
        "flintc",
        Some("FLINTC"),
        Some("set FLINTC or add flintc to PATH"),
    );
    let Some(flintc_path) = flintc.path else {
        bail!("flintc not found; set FLINTC or add flintc to PATH");
    };
    let zig = toolchain::check_tool("zig", None, Some(&toolchain::install_hint("zig")));
    let Some(zig_path) = zig.path else {
        bail!("zig not found; Flint cross-link needs zig");
    };

    let flint_root = Path::new(&flintc_path)
        .parent()
        .ok_or_else(|| anyhow!("cannot locate the Flint source tree from {flintc_path}"))?;
    let runtime_dir = flint_root.join("runtime");
    for source in ["runtime.c", "flint_aegis.c"] {
        let path = runtime_dir.join(source);
        if !path.is_file() {
            bail!("Flint runtime source missing: {}", path.display());
        }
    }

    fs::create_dir_all(context.work_dir)
        .with_context(|| format!("cannot create {}", context.work_dir.display()))?;
    let scratch = context.work_dir.join("flint");
    reset_dir(&scratch)?;

    let artifact = if context.target.os == "windows" {
        context
            .work_dir
            .join(format!("{}.exe", context.project.name))
    } else {
        context.work_dir.join(&context.project.name)
    };
    if artifact.exists() {
        fs::remove_file(&artifact)
            .with_context(|| format!("cannot clear stale artifact {}", artifact.display()))?;
    }

    let main = flint_main(context)?;
    let mut commands = Vec::new();
    let mut main_objects = Vec::new();
    let use_ir = context.target.os != "linux" || context.target.arch == "riscv64";

    if !use_ir {
        let object = scratch.join("main.o");
        let mut emit = CommandSpec::new(PathBuf::from(&flintc_path), context.root);
        emit.arg(main.display().to_string());
        emit.arg("--target");
        emit.arg(context.target.flint_triple);
        emit.arg("-o");
        emit.arg(object.display().to_string());
        emit.arg("--no-run");
        emit.timeout(context.timeout);
        isolate_flint_tool(&mut emit, &scratch, context.cache_root);

        let emit_log = context.work_dir.join("emit.log");
        let emit_output = exec::run(&emit, &emit_log)?;
        if !emit_output.success {
            bail!(
                "flintc cross-emit failed{}; see {}",
                if emit_output.timed_out {
                    " (timed out)"
                } else {
                    ""
                },
                emit_log.display()
            );
        }
        if !object.is_file() {
            bail!(
                "flintc reported success but no object exists at {}",
                object.display()
            );
        }
        commands.push(emit_output);
        main_objects.push(object);
    } else {
        let ir = scratch.join("main.ll");
        let mut emit = CommandSpec::new(PathBuf::from(&flintc_path), context.root);
        emit.arg(main.display().to_string());
        emit.arg("--target");
        emit.arg(context.target.flint_triple);
        emit.arg("--emit-llvm");
        emit.arg("-o");
        emit.arg(ir.display().to_string());
        emit.arg("--no-run");
        emit.timeout(context.timeout);
        isolate_flint_tool(&mut emit, &scratch, context.cache_root);

        let emit_log = context.work_dir.join("emit.log");
        let emit_output = exec::run(&emit, &emit_log)?;
        if !emit_output.success {
            bail!(
                "flintc cross IR emission failed{}; see {}",
                if emit_output.timed_out {
                    " (timed out)"
                } else {
                    ""
                },
                emit_log.display()
            );
        }
        commands.push(emit_output);

        let ir_text = fs::read_to_string(&ir)
            .with_context(|| format!("cannot read emitted IR {}", ir.display()))?;
        let ir_text = sanitize_flint_cross_ir(&ir_text, context.target);
        fs::write(&ir, ir_text).with_context(|| format!("cannot rewrite {}", ir.display()))?;

        let object = scratch.join("main.o");
        let mut compile_main = CommandSpec::new(PathBuf::from(&zig_path), context.root);
        compile_main.arg("cc");
        compile_main.arg("-target");
        compile_main.arg(context.target.zig_triple);
        add_flint_target_flags(&mut compile_main, context.target);
        compile_main.arg("-O2");
        compile_main.arg("-c");
        compile_main.arg(ir.display().to_string());
        compile_main.arg("-o");
        compile_main.arg(object.display().to_string());
        compile_main.timeout(context.timeout);
        isolate_flint_tool(&mut compile_main, &scratch, context.cache_root);
        let log_path = context.work_dir.join("compile-main.log");
        let output = exec::run(&compile_main, &log_path)?;
        if !output.success {
            bail!(
                "zig cc failed compiling Flint IR; see {}",
                log_path.display()
            );
        }
        commands.push(output);
        main_objects.push(object);

        let entry_source = scratch.join("flint_entry.c");
        fs::write(&entry_source, FLINT_CROSS_ENTRY_C)?;
        let entry_object = scratch.join("flint_entry.o");
        let mut compile_entry = CommandSpec::new(PathBuf::from(&zig_path), context.root);
        compile_entry.arg("cc");
        compile_entry.arg("-target");
        compile_entry.arg(context.target.zig_triple);
        add_flint_target_flags(&mut compile_entry, context.target);
        compile_entry.arg("-O2");
        compile_entry.arg("-c");
        compile_entry.arg(entry_source.display().to_string());
        compile_entry.arg("-o");
        compile_entry.arg(entry_object.display().to_string());
        compile_entry.timeout(context.timeout);
        isolate_flint_tool(&mut compile_entry, &scratch, context.cache_root);
        let log_path = context.work_dir.join("compile-entry.log");
        let output = exec::run(&compile_entry, &log_path)?;
        if !output.success {
            bail!(
                "zig cc failed compiling the Flint entry wrapper; see {}",
                log_path.display()
            );
        }
        commands.push(output);
        main_objects.push(entry_object);
    }

    let runtime_objects = compile_flint_runtime(
        context,
        Path::new(&zig_path),
        Path::new(&flintc_path),
        &runtime_dir,
        &scratch,
        &mut commands,
    )?;

    let mut link = CommandSpec::new(PathBuf::from(&zig_path), context.root);
    link.arg("cc");
    link.arg("-target");
    link.arg(context.target.zig_triple);
    add_flint_target_flags(&mut link, context.target);
    if context.target.abi == "musl" {
        link.arg("-static");
    }
    link.arg("-no-pie");
    for object in &main_objects {
        link.arg(object.display().to_string());
    }
    for runtime_object in &runtime_objects {
        link.arg(runtime_object.display().to_string());
    }
    link.arg("-o");
    link.arg(artifact.display().to_string());
    link.arg("-lm");
    link.arg("-lpthread");
    link.timeout(context.timeout);
    isolate_flint_tool(&mut link, &scratch, context.cache_root);

    let link_log = context.work_dir.join("link.log");
    let link_output = exec::run(&link, &link_log)?;
    if !link_output.success {
        bail!(
            "zig cc failed linking the Flint artifact{}; see {}",
            if link_output.timed_out {
                " (timed out)"
            } else {
                ""
            },
            link_log.display()
        );
    }
    commands.push(link_output);
    if !artifact.is_file() {
        bail!(
            "zig cc reported success but no artifact exists at {}",
            artifact.display()
        );
    }

    let mut versions = BTreeMap::new();
    if let Some(version) = toolchain::version_of(&flintc_path, &["--version"]) {
        versions.insert("flintc".to_string(), version);
    }
    if let Some(version) = toolchain::version_of(&zig_path, &["version"]) {
        versions.insert("zig".to_string(), version);
    }
    if context.target.os == "macos" {
        commands.push(sign_macos_artifact(context, &artifact)?);
        for signer in ["rcodesign", "codesign"] {
            if let Some(version) = toolchain::version_of(signer, &["--version"]) {
                versions.insert(signer.to_string(), version);
                break;
            }
        }
    }

    Ok(BuildResult {
        artifact,
        commands,
        toolchain: versions,
    })
}

fn sanitize_flint_cross_ir(ir: &str, target: &TargetSpec) -> String {
    let ir = rename_ir_symbol(ir, "main", "flint_entry");
    let ir = if target.arch == "riscv64" {
        retarget_flint_ir(&ir, target.zig_triple)
    } else {
        ir
    };
    if target.os == "macos" {
        ir.replace("section \".rodata\"", "section \"__TEXT,__const\"")
    } else {
        ir
    }
}

fn rename_ir_symbol(ir: &str, from: &str, to: &str) -> String {
    let needle = format!("@{from}");
    let mut output = String::with_capacity(ir.len());
    let mut rest = ir;
    while let Some(position) = rest.find(&needle) {
        output.push_str(&rest[..position]);
        let after = rest[position + needle.len()..].chars().next();
        if after.is_none_or(|ch| !(ch.is_ascii_alphanumeric() || "._-$".contains(ch))) {
            output.push('@');
            output.push_str(to);
        } else {
            output.push_str(&needle);
        }
        rest = &rest[position + needle.len()..];
    }
    output.push_str(rest);
    output
}

fn retarget_flint_ir(ir: &str, triple: &str) -> String {
    let mut output = String::with_capacity(ir.len());
    for line in ir.lines() {
        if line.starts_with("target triple = \"") {
            output.push_str("target triple = \"");
            output.push_str(triple);
            output.push('"');
        } else {
            output.push_str(line);
        }
        output.push('\n');
    }
    output
}

fn isolate_flint_tool(spec: &mut CommandSpec, scratch: &Path, cache_root: Option<&Path>) {
    let temp = scratch.join("tmp");
    let _ = fs::create_dir_all(&temp);
    for key in ["TMPDIR", "TMP", "TEMP"] {
        spec.env(key, temp.display().to_string());
    }
    let zig_cache = cache_root
        .map(|root| root.join("zig"))
        .unwrap_or_else(|| scratch.join("zig-cache"));
    spec.env(
        "ZIG_LOCAL_CACHE_DIR",
        zig_cache.join("local").display().to_string(),
    );
    spec.env(
        "ZIG_GLOBAL_CACHE_DIR",
        zig_cache.join("global").display().to_string(),
    );
}

fn add_flint_target_flags(spec: &mut CommandSpec, target: &TargetSpec) {
    if target.arch == "riscv64" {
        spec.arg("-mabi=lp64d");
    }
}

fn compile_flint_runtime(
    context: &BuildContext<'_>,
    zig_path: &Path,
    flintc_path: &Path,
    runtime_dir: &Path,
    scratch: &Path,
    commands: &mut Vec<CommandOutput>,
) -> Result<Vec<PathBuf>> {
    let objects = ["runtime.o", "flint_aegis.o"];
    let key = flint_runtime_key(context, zig_path, flintc_path, runtime_dir)?;
    let cache_dir = context
        .cache_root
        .map(|root| root.join("flint-runtime").join(&key));
    if let Some(cache_dir) = &cache_dir
        && objects.iter().all(|name| cache_dir.join(name).is_file())
    {
        let mut restored = Vec::new();
        for name in objects {
            let destination = scratch.join(name);
            fs::copy(cache_dir.join(name), &destination).with_context(|| {
                format!(
                    "cannot restore cached Flint runtime object {}",
                    destination.display()
                )
            })?;
            restored.push(destination);
        }
        return Ok(restored);
    }

    let mut compiled = Vec::new();
    for (source, object_name) in [
        ("runtime.c", "runtime.o"),
        ("flint_aegis.c", "flint_aegis.o"),
    ] {
        let source_path = runtime_dir.join(source);
        let object_path = scratch.join(object_name);

        let mut compile = CommandSpec::new(zig_path, context.root);
        compile.arg("cc");
        compile.arg("-target");
        compile.arg(context.target.zig_triple);
        add_flint_target_flags(&mut compile, context.target);
        compile.arg("-O2");
        compile.arg("-fno-pie");
        compile.arg("-include");
        compile.arg("stddef.h");
        compile.arg("-include");
        compile.arg("flint_aegis.h");
        compile.arg("-c");
        compile.arg("-I");
        compile.arg(runtime_dir.display().to_string());
        compile.arg(source_path.display().to_string());
        compile.arg("-o");
        compile.arg(object_path.display().to_string());
        compile.timeout(context.timeout);
        isolate_flint_tool(&mut compile, scratch, context.cache_root);

        let log_path = context.work_dir.join(format!("compile-{object_name}.log"));
        let output = exec::run(&compile, &log_path)?;
        if !output.success {
            bail!(
                "zig cc failed compiling Flint runtime `{source}`; see {}",
                log_path.display()
            );
        }
        commands.push(output);
        compiled.push(object_path);
    }

    if let Some(cache_dir) = &cache_dir {
        store_flint_runtime(cache_dir, &compiled)?;
    }
    Ok(compiled)
}

fn flint_runtime_key(
    context: &BuildContext<'_>,
    zig_path: &Path,
    flintc_path: &Path,
    runtime_dir: &Path,
) -> Result<String> {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, "flint-runtime-v1");
    hash_field(&mut hasher, context.target.zig_triple);
    hash_field(&mut hasher, context.target.arch);
    hash_field(&mut hasher, context.target.abi);
    hash_field(
        &mut hasher,
        &toolchain::version_of(&zig_path.display().to_string(), &["version"])
            .unwrap_or_else(|| "unknown".to_string()),
    );
    hash_field(
        &mut hasher,
        &toolchain::version_of(&flintc_path.display().to_string(), &["--version"])
            .unwrap_or_else(|| "unknown".to_string()),
    );
    for name in ["runtime.c", "flint_aegis.c", "flint_aegis.h"] {
        hash_field(&mut hasher, name);
        hash_field(
            &mut hasher,
            &crate::verify::sha256_file(&runtime_dir.join(name))?,
        );
    }
    let digest = hasher.finalize();
    let mut output = String::new();
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut output, "{byte:02x}");
    }
    Ok(output)
}

fn hash_field(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
}

fn store_flint_runtime(cache_dir: &Path, objects: &[PathBuf]) -> Result<()> {
    if objects.iter().all(|object| {
        object
            .file_name()
            .map(|name| cache_dir.join(name).is_file())
            .unwrap_or(false)
    }) {
        return Ok(());
    }
    let parent = cache_dir
        .parent()
        .ok_or_else(|| anyhow!("invalid Flint runtime cache path {}", cache_dir.display()))?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    let temp = parent.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(&temp).with_context(|| format!("cannot create {}", temp.display()))?;
    for object in objects {
        let name = object
            .file_name()
            .ok_or_else(|| anyhow!("Flint runtime object has no file name"))?;
        fs::copy(object, temp.join(name))
            .with_context(|| format!("cannot cache Flint runtime object {}", object.display()))?;
    }
    match fs::rename(&temp, cache_dir) {
        Ok(()) => Ok(()),
        Err(_) if cache_dir.is_dir() => {
            let _ = fs::remove_dir_all(&temp);
            Ok(())
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&temp);
            Err(error).with_context(|| {
                format!("cannot install Flint runtime cache {}", cache_dir.display())
            })
        }
    }
}

fn reset_dir(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_dir_all(path).with_context(|| format!("cannot reset {}", path.display()))?;
    }
    fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))
}

const FLINT_CROSS_ENTRY_C: &str = r#"#include <stdint.h>
extern int32_t flint_entry(int64_t argc, const void *argv);
int main(int argc, char **argv) {
    return flint_entry((int64_t)argc, (const void *)argv);
}
"#;

fn build_flint_wasi(context: &BuildContext<'_>) -> Result<BuildResult> {
    let flintc = toolchain::check_tool(
        "flintc",
        Some("FLINTC"),
        Some("set FLINTC or add flintc to PATH"),
    );
    let Some(flintc_path) = flintc.path else {
        bail!("flintc not found; set FLINTC or add flintc to PATH");
    };
    let zig = toolchain::check_tool("zig", None, Some(&toolchain::install_hint("zig")));
    let Some(zig_path) = zig.path else {
        bail!("zig not found; Flint WASI needs zig");
    };

    let flint_root = Path::new(&flintc_path)
        .parent()
        .ok_or_else(|| anyhow!("cannot locate the Flint source tree from {flintc_path}"))?;
    let runtime_dir = flint_root.join("runtime");
    for source in ["runtime.c", "flint_aegis.c"] {
        let path = runtime_dir.join(source);
        if !path.is_file() {
            bail!("Flint runtime source missing: {}", path.display());
        }
    }

    fs::create_dir_all(context.work_dir)
        .with_context(|| format!("cannot create {}", context.work_dir.display()))?;

    let main = flint_main(context)?;
    let ir = context.work_dir.join("main.wasi.ll");
    let mut emit = CommandSpec::new(PathBuf::from(&flintc_path), context.root);
    emit.arg(main.display().to_string());
    emit.arg("--target");
    emit.arg(context.target.flint_triple);
    emit.arg("--emit-llvm");
    emit.arg("-o");
    emit.arg(ir.display().to_string());
    emit.arg("--no-run");
    emit.timeout(context.timeout);
    let emit_log = context.work_dir.join("emit.log");
    let emit_output = exec::run(&emit, &emit_log)?;
    if !emit_output.success {
        bail!(
            "flintc WASI IR emission failed{}; see {}",
            if emit_output.timed_out {
                " (timed out)"
            } else {
                ""
            },
            emit_log.display()
        );
    }

    let ir_text = fs::read_to_string(&ir)
        .with_context(|| format!("cannot read emitted IR {}", ir.display()))?;
    let ir_text = sanitize_flint_wasi_ir(&ir_text);
    fs::write(&ir, ir_text).with_context(|| format!("cannot rewrite {}", ir.display()))?;

    let shim_header = context.work_dir.join("flint_wasi_shim.h");
    let shim_source = context.work_dir.join("flint_wasi_shim.c");
    let entry_source = context.work_dir.join("flint_wasi_entry.c");
    fs::write(&shim_header, FLINT_WASI_SHIM_H)?;
    fs::write(&shim_source, FLINT_WASI_SHIM_C)?;
    fs::write(&entry_source, FLINT_WASI_ENTRY_C)?;

    let mut commands = vec![emit_output];
    let main_object = context.work_dir.join("main.wasi.o");
    let entry_object = context.work_dir.join("flint_wasi_entry.o");
    let mut runtime_objects = Vec::new();

    let mut emit_object = CommandSpec::new(PathBuf::from(&zig_path), context.root);
    emit_object.arg("cc");
    emit_object.arg("-target");
    emit_object.arg(context.target.zig_triple);
    emit_object.arg("-O2");
    emit_object.arg("-c");
    emit_object.arg(ir.display().to_string());
    emit_object.arg("-o");
    emit_object.arg(main_object.display().to_string());
    emit_object.timeout(context.timeout);
    let log = context.work_dir.join("compile-main.log");
    let output = exec::run(&emit_object, &log)?;
    if !output.success {
        bail!("zig cc failed compiling Flint IR; see {}", log.display());
    }
    commands.push(output);

    let mut compile_entry = CommandSpec::new(PathBuf::from(&zig_path), context.root);
    compile_entry.arg("cc");
    compile_entry.arg("-target");
    compile_entry.arg(context.target.zig_triple);
    compile_entry.arg("-O2");
    compile_entry.arg("-c");
    compile_entry.arg(entry_source.display().to_string());
    compile_entry.arg("-o");
    compile_entry.arg(entry_object.display().to_string());
    compile_entry.timeout(context.timeout);
    let log = context.work_dir.join("compile-entry.log");
    let output = exec::run(&compile_entry, &log)?;
    if !output.success {
        bail!(
            "zig cc failed compiling Flint WASI entry; see {}",
            log.display()
        );
    }
    commands.push(output);

    for (source, name) in [
        (runtime_dir.join("runtime.c"), "runtime.wasi.o"),
        (runtime_dir.join("flint_aegis.c"), "flint_aegis.wasi.o"),
        (shim_source.clone(), "flint_wasi_shim.o"),
    ] {
        let object = context.work_dir.join(name);
        let mut compile = CommandSpec::new(PathBuf::from(&zig_path), context.root);
        compile.arg("cc");
        compile.arg("-target");
        compile.arg(context.target.zig_triple);
        compile.arg("-O2");
        compile.arg("-fno-pie");
        compile.arg("-D_WASI_EMULATED_SIGNAL");
        compile.arg("-D_WASI_EMULATED_PROCESS_CLOCKS");
        if name != "flint_wasi_shim.o" {
            compile.arg("-include");
            compile.arg(shim_header.display().to_string());
            compile.arg("-include");
            compile.arg("stddef.h");
            compile.arg("-I");
            compile.arg(runtime_dir.display().to_string());
        }
        compile.arg("-c");
        compile.arg(source.display().to_string());
        compile.arg("-o");
        compile.arg(object.display().to_string());
        compile.timeout(context.timeout);
        let log = context.work_dir.join(format!("compile-{name}.log"));
        let output = exec::run(&compile, &log)?;
        if !output.success {
            bail!(
                "zig cc failed compiling `{}` for WASI; see {}",
                source.display(),
                log.display()
            );
        }
        commands.push(output);
        runtime_objects.push(object);
    }

    let artifact = context
        .work_dir
        .join(format!("{}.wasm", context.project.name));
    let mut link = CommandSpec::new(PathBuf::from(&zig_path), context.root);
    link.arg("cc");
    link.arg("-target");
    link.arg(context.target.zig_triple);
    link.arg("-O2");
    link.arg(entry_object.display().to_string());
    link.arg(main_object.display().to_string());
    for object in &runtime_objects {
        link.arg(object.display().to_string());
    }
    link.arg("-o");
    link.arg(artifact.display().to_string());
    link.arg("-lm");
    link.arg("-lwasi-emulated-signal");
    link.arg("-lwasi-emulated-process-clocks");
    link.timeout(context.timeout);
    let log = context.work_dir.join("link.log");
    let output = exec::run(&link, &log)?;
    if !output.success {
        bail!(
            "zig cc failed linking Flint WASI{}; see {}",
            if output.timed_out { " (timed out)" } else { "" },
            log.display()
        );
    }
    commands.push(output);
    if !artifact.is_file() {
        bail!(
            "zig cc reported success but no artifact exists at {}",
            artifact.display()
        );
    }

    let mut versions = BTreeMap::new();
    if let Some(version) = toolchain::version_of(&flintc_path, &["--version"]) {
        versions.insert("flintc".to_string(), version);
    }
    if let Some(version) = toolchain::version_of(&zig_path, &["version"]) {
        versions.insert("zig".to_string(), version);
    }

    Ok(BuildResult {
        artifact,
        commands,
        toolchain: versions,
    })
}

fn sanitize_flint_wasi_ir(ir: &str) -> String {
    ir.replace("@main", "@flint_entry")
        .replace(",-wide-arithmetic,\" }", "-wide-arithmetic\" }")
}

const FLINT_WASI_SHIM_H: &str = r#"#ifndef FLINT_WASI_SHIM_H
#define FLINT_WASI_SHIM_H
#include <stddef.h>
#include <stdio.h>
typedef struct { int __flint_wasi_dummy; } siginfo_t;
FILE *flint_wasi_popen(const char *cmd, const char *mode);
int flint_wasi_pclose(FILE *pipe);
int flint_wasi_system(const char *cmd);
#define popen flint_wasi_popen
#define pclose flint_wasi_pclose
#define system flint_wasi_system
#endif
"#;

const FLINT_WASI_SHIM_C: &str = r#"#include <errno.h>
#include <stdio.h>
FILE *flint_wasi_popen(const char *cmd, const char *mode) {
    (void)cmd; (void)mode; errno = ENOSYS; return NULL;
}
int flint_wasi_pclose(FILE *pipe) {
    (void)pipe; errno = ENOSYS; return -1;
}
int flint_wasi_system(const char *cmd) {
    (void)cmd; errno = ENOSYS; return -1;
}
"#;

const FLINT_WASI_ENTRY_C: &str = r#"#include <stdint.h>
extern int32_t flint_entry(int64_t argc, const void *argv) __asm__("flint_entry");
int main(void) { return flint_entry(0, (const void *)0); }
"#;

fn flint_main(context: &BuildContext<'_>) -> Result<PathBuf> {
    if let Some(manifest) = &context.project.manifest {
        let candidate = context.source.join(manifest);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    let main = context.root.join("main.fl");
    if main.is_file() {
        return Ok(main);
    }

    for entry in fs::read_dir(context.root)
        .with_context(|| format!("cannot read {}", context.root.display()))?
    {
        let path = entry?.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("fl") {
            return Ok(path);
        }
    }

    Err(anyhow!(
        "no Flint source file found under {}",
        context.root.display()
    ))
}

fn cargo_linker_env(triple: &str) -> String {
    format!(
        "CARGO_TARGET_{}_LINKER",
        triple.replace(['-', '.'], "_").to_uppercase()
    )
}

fn zig_program_for_cross() -> Result<String> {
    let zig = toolchain::check_tool("zig", None, Some(&toolchain::install_hint("zig")));
    zig.path
        .ok_or_else(|| anyhow!("zig not found; install zig for Rust cross-linking"))
}

fn windows_lib_prefix(arch: &str) -> &'static str {
    match arch {
        "aarch64" => "aarch64-w64-mingw32",
        _ => "x86_64-w64-mingw32",
    }
}

const SYNCHRONIZATION_DEF: &str = "LIBRARY Synchronization.dll\nEXPORTS\nSignalObjectAndWait\nWaitOnAddress\nWakeAllConditionVariable\nWakeByAddressAll\nWakeByAddressSingle\nWakeConditionVariable\n";

/// Extra directories searched when resolving `-l<name>` for Windows (in
/// addition to the `-L` dirs rustc passes): host MinGW sysroot lib dirs,
/// the rustc sysroot lib dirs, and our synthesized import-libs dir.
fn windows_extra_lib_dirs(context: &BuildContext<'_>) -> Vec<PathBuf> {
    if context.target.os != "windows" {
        return Vec::new();
    }
    fn push_dir(dirs: &mut Vec<PathBuf>, path: PathBuf) {
        if path.is_dir() && !dirs.contains(&path) {
            dirs.push(path);
        }
    }
    let prefix = windows_lib_prefix(context.target.arch);
    let mut dirs = Vec::new();
    for base in ["/opt/homebrew", "/usr/local", "/usr"] {
        push_dir(&mut dirs, Path::new(base).join(prefix).join("lib"));
    }
    // Homebrew mingw-w64 layout: <cellar>/mingw-w64/<ver>/bin/<prefix>-gcc
    // with libs under <ver>/toolchain-<arch>/<prefix>/lib.
    if let Some(gcc) = toolchain::check_tool(&format!("{prefix}-gcc"), None, None).path
        && let Ok(canon) = fs::canonicalize(&gcc)
    {
        let mut current = canon.parent().map(Path::to_path_buf);
        for _ in 0..5 {
            let Some(dir) = current else { break };
            push_dir(
                &mut dirs,
                dir.join(format!("toolchain-{}/{prefix}/lib", context.target.arch)),
            );
            push_dir(&mut dirs, dir.join(prefix).join("lib"));
            current = dir.parent().map(Path::to_path_buf);
        }
    }
    if let Some(sysroot) = toolchain::rust_sysroot() {
        let base = Path::new(&sysroot)
            .join("lib/rustlib")
            .join(context.target.rust_triple)
            .join("lib");
        push_dir(&mut dirs, base.join("self-contained"));
        push_dir(&mut dirs, base);
    }
    dirs
}

/// rustc links `-lsynchronization` (std's WaitOnAddress/WakeByAddress*),
/// but zig ships no synchronization import library, so the link fails
/// even though the symbols are few and stable. Synthesize the import
/// library with dlltool (zig's own dlltool works, so this needs no
/// MinGW installation) and return its directory for `-l` resolution.
fn ensure_synchronization_import_lib(
    context: &BuildContext<'_>,
    zig_program: &str,
) -> Option<PathBuf> {
    if context.target.os != "windows" {
        return None;
    }
    let machine = match context.target.arch {
        "x86_64" => "i386:x86-64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let dir = context.work_dir.join("windows-import-libs");
    let out = dir.join("libsynchronization.a");
    if out.is_file() {
        return Some(dir);
    }
    fs::create_dir_all(&dir).ok()?;
    let def = dir.join("synchronization.def");
    fs::write(&def, SYNCHRONIZATION_DEF).ok()?;
    let prefix = windows_lib_prefix(context.target.arch);
    let mut candidates: Vec<(String, Vec<String>)> =
        vec![(zig_program.to_string(), vec!["dlltool".to_string()])];
    for tool in ["llvm-dlltool", &format!("{prefix}-dlltool"), "dlltool"] {
        if let Some(path) = toolchain::check_tool(tool, None, None).path {
            candidates.push((path, Vec::new()));
        }
    }
    for (program, lead) in candidates {
        let mut spec = CommandSpec::new(PathBuf::from(&program), context.work_dir);
        for arg in &lead {
            spec.arg(arg.clone());
        }
        spec.arg("-d");
        spec.arg(def.display().to_string());
        spec.arg("-l");
        spec.arg(out.display().to_string());
        spec.arg("-m");
        spec.arg(machine);
        spec.timeout(context.timeout);
        let log = dir.join("synchronization-dlltool.log");
        if let Ok(output) = exec::run(&spec, &log)
            && output.success
            && out.is_file()
        {
            return Some(dir);
        }
    }
    None
}

const WINDOWS_LIB_SEARCH_FN: &str = r#"search_lib_dirs() {
  _sl_name=$1
  _sl_dirs=$2
  _sl_oldifs=$IFS
  IFS=:
  for _sl_dir in $_sl_dirs; do
    [ -n "$_sl_dir" ] || continue
    for _sl_cand in "${_sl_name}" "lib${_sl_name}.a" "lib${_sl_name}.dll.a" "${_sl_name}.a" "${_sl_name}.lib" "lib${_sl_name}.lib" "lib${_sl_name}.so" "${_sl_name}.so"; do
      if [ -f "$_sl_dir/$_sl_cand" ]; then IFS=$_sl_oldifs; printf '%s' "$_sl_dir/$_sl_cand"; return 0; fi
    done
    case "$_sl_name" in
      *.dll)
        _sl_base=${_sl_name%.dll}
        for _sl_cand in "lib${_sl_base}.a" "lib${_sl_base}.dll.a" "${_sl_base}.dll.lib" "lib${_sl_base}.lib"; do
          if [ -f "$_sl_dir/$_sl_cand" ]; then IFS=$_sl_oldifs; printf '%s' "$_sl_dir/$_sl_cand"; return 0; fi
        done ;;
    esac
  done
  IFS=$_sl_oldifs
  return 1
}
find_windows_lib() {
  if search_lib_dirs "$1" "$ldirs"; then return 0; fi
  case "$1" in
    synchronization|*.dll|*.*.*) search_lib_dirs "$1" "$extra_lib_dirs" ;;
    *) return 1 ;;
  esac
}
find_android_lib() {
  if search_lib_dirs "$1" "$ldirs"; then return 0; fi
  search_lib_dirs "$1" "$extra_lib_dirs"
}
"#;

const WINDOWS_LDIR_COLLECT_PASS: &str = r#"ldirs=
n=$#
i=0
while [ "$i" -lt "$n" ]; do
  arg=$1
  shift
  case "$arg" in
    -L)
      if [ "$#" -gt 0 ]; then
        _ld=$1; shift; i=$((i+1))
        _ld=${_ld#native=}
        ldirs="${ldirs:+$ldirs:}$_ld"
        set -- "$@" "-L" "$_ld"
      fi ;;
    -L*)
      _ld=${arg#-L}
      _ld=${_ld#native=}
      ldirs="${ldirs:+$ldirs:}$_ld"
      set -- "$@" "$arg" ;;
    --library-path=*)
      _ld=${arg#--library-path=}
      _ld=${_ld#native=}
      ldirs="${ldirs:+$ldirs:}$_ld"
      set -- "$@" "$arg" ;;
    --library-path)
      if [ "$#" -gt 0 ]; then
        _ld=$1; shift; i=$((i+1))
        _ld=${_ld#native=}
        ldirs="${ldirs:+$ldirs:}$_ld"
        set -- "$@" "--library-path" "$_ld"
      fi ;;
    *) set -- "$@" "$arg" ;;
  esac
  i=$((i+1))
done
"#;

const WINDOWS_LINKER_TRANSFORMS: &str = r#"    -Wl,*.def) set -- "$@" "${arg#-Wl,}" ;;
    -l)
      if [ "$#" -gt 0 ]; then
        _lname=$1; shift; i=$((i+1))
        _resolved=$(find_lib_for_target "$_lname")
        if [ -n "$_resolved" ]; then set -- "$@" "$_resolved"; else set -- "$@" "-l" "$_lname"; fi
      else
        set -- "$@" "-l"
      fi ;;
    -l?*)
      _lname=${arg#-l}
      case "$_lname" in
        :*) set -- "$@" "$arg" ;;
        *)
          _resolved=$(find_lib_for_target "$_lname")
          if [ -n "$_resolved" ]; then set -- "$@" "$_resolved"; else set -- "$@" "$arg"; fi ;;
      esac ;;
"#;

/// Generated `zig cc` linker wrapper body.
///
/// Windows (issue #2): a first pass collects every `-L`/`--library-path`
/// directory, then the filtering pass additionally
/// - rewrites `-Wl,<path>.def` to the bare `.def` path (zig rejects it
///   as a `-Wl` linker arg but accepts `.def` files positionally), and
/// - rewrites `-l<name>` to the explicit import-library path when
///   `lib<name>.a`/`lib<name>.dll.a`/`<name>.a`/`<name>.lib` (or the
///   `.dll` itself) exists in a `-L` dir — this is how GNU ld resolves
///   versioned names like `windows.0.53.0` from windows-targets, which
///   zig only searches for as `.dll` filenames. Names with dots (and
///   `synchronization`, which zig lacks entirely) also search the
///   host MinGW dirs in `extra_lib_dirs`.
fn cross_linker_wrapper_script(
    program: &str,
    zig_triple: &str,
    os: &str,
    extra_lib_dirs: &[PathBuf],
) -> String {
    // An empty zig_triple means `program` is a direct driver (the NDK
    // clang wrapper) that already encodes its target; invoke it bare.
    let direct_driver = zig_triple.is_empty();
    // Direct drivers (NDK clang, LLVM-MinGW clang) handle rustc's GNU
    // arguments natively; the zig-oriented drops/translations would
    // break their links, so they get a pure passthrough (minus the
    // cortex-a53 fixup flag lld rejects).
    let two_pass = !direct_driver && (os == "windows" || os == "android");
    let filters = if direct_driver {
        "    -Wl,--fix-cortex-a53-843419) ;;\n"
    } else {
        match os {
            "windows" => {
                "    -Wl,--fix-cortex-a53-843419|-nodefaultlibs|-Wl,-Bdynamic|-Wl,-Bstatic|-l:libpthread.a|-lmsvcrt|-lmingwex|-lmingw32|-lgcc) ;;\n    -lgcc_eh) set -- \"$@\" \"-lunwind\" ;;\n"
            }
            "android" => "    -Wl,--fix-cortex-a53-843419|-Wl,-Bdynamic|-Wl,-Bstatic) ;;\n",
            "macos" => "    -Wl,--fix-cortex-a53-843419|-liconv) ;;\n",
            _ => "    -Wl,--fix-cortex-a53-843419) ;;\n",
        }
    };
    let mut body = String::from("#!/bin/sh\n");
    if two_pass {
        let joined = extra_lib_dirs
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(":");
        body.push_str("set -f\n");
        body.push_str(&format!("extra_lib_dirs={}\n", shell_quote(&joined)));
        body.push_str(WINDOWS_LIB_SEARCH_FN);
        body.push_str(WINDOWS_LDIR_COLLECT_PASS);
    }
    body.push_str(&format!(
        "n=$#\ni=0\nwhile [ \"$i\" -lt \"$n\" ]; do\n  arg=$1\n  shift\n  case \"$arg\" in\n{filters}"
    ));
    if two_pass {
        let find_fn = if os == "android" {
            "find_android_lib"
        } else {
            "find_windows_lib"
        };
        body.push_str(&WINDOWS_LINKER_TRANSFORMS.replace("find_lib_for_target", find_fn));
    }
    body.push_str("    *) set -- \"$@\" \"$arg\" ;;\n  esac\n  i=$((i+1))\ndone\nexec ");
    body.push_str(&shell_quote(program));
    if !direct_driver {
        for arg in ["cc", "-target", zig_triple] {
            body.push(' ');
            body.push_str(&shell_quote(arg));
        }
    }
    body.push_str(" \"$@\"\n");
    body
}

fn write_linker_script(context: &BuildContext<'_>, script: &str) -> Result<String> {
    write_linker_script_as(context, script, "cargo-linker.sh")
}

fn write_linker_script_as(
    context: &BuildContext<'_>,
    script: &str,
    file_name: &str,
) -> Result<String> {
    let link = context.work_dir.join(file_name);
    fs::write(&link, script)
        .with_context(|| format!("cannot write linker wrapper {}", link.display()))?;
    make_executable(&link)?;
    let link = fs::canonicalize(&link)
        .with_context(|| format!("cannot resolve linker wrapper {}", link.display()))?;
    Ok(link.display().to_string())
}

fn write_cross_linker(context: &BuildContext<'_>) -> Result<String> {
    if context.target.os == "android" {
        // Prefer the NDK clang driver (it knows its sysroot); fall back
        // to zig cc with the NDK stub dir as the -l search directory.
        if let Some(clang) = toolchain::android_ndk_clang(context.target, false) {
            if cfg!(windows) {
                // rustc cannot spawn .sh wrappers on Windows hosts (os
                // error 193); the NDK clang driver accepts rustc's
                // GNU-style linker args directly.
                return Ok(clang.display().to_string());
            }
            let script =
                cross_linker_wrapper_script(&clang.display().to_string(), "", "android", &[]);
            return write_linker_script(context, &script);
        }
        let Some(ndk_lib) = toolchain::android_ndk_lib_dir(context.target) else {
            bail!(
                "cross-building for Android needs an Android NDK sysroot (libdl/liblog/libm stubs): set ANDROID_NDK_HOME or install the NDK under $ANDROID_SDK_ROOT/ndk, or run OmniBuild on Android (Termux) instead"
            );
        };
        let program = zig_program_for_cross()?;
        let script =
            cross_linker_wrapper_script(&program, context.target.zig_triple, "android", &[ndk_lib]);
        return write_linker_script(context, &script);
    }
    if context.target.os == "windows" && context.target.arch == "aarch64" {
        // gnullvm: link through LLVM-MinGW's prefixed clang. The wrapper
        // file is named `<prefix>-clang` so rustc detects the GNU CC
        // linker flavor and passes GNU-style args (not lld-link flavor).
        let Some(mingw) = toolchain::find_llvm_mingw(context.target.arch) else {
            bail!(
                "Rust aarch64-pc-windows-gnullvm expects an LLVM-MinGW (lld-link/ucrt) linker; install LLVM-MinGW or set LLVM_MINGW_DIR"
            );
        };
        if cfg!(windows) {
            return Ok(mingw.clang.display().to_string());
        }
        let prefix =
            toolchain::windows_triple_prefix(context.target.arch).unwrap_or("aarch64-w64-mingw32");
        let script =
            cross_linker_wrapper_script(&mingw.clang.display().to_string(), "", "windows", &[]);
        return write_linker_script_as(context, &script, &format!("{prefix}-clang"));
    }
    let program = zig_program_for_cross()?;
    let mut extra_dirs = windows_extra_lib_dirs(context);
    if let Some(dir) = ensure_synchronization_import_lib(context, &program)
        && !extra_dirs.contains(&dir)
    {
        extra_dirs.insert(0, dir);
    }
    let script = cross_linker_wrapper_script(
        &program,
        context.target.zig_triple,
        context.target.os,
        &extra_dirs,
    );
    write_linker_script(context, &script)
}
struct CrossTools {
    cc: String,
    cxx: String,
    ar: String,
}

fn target_env_suffix(triple: &str) -> String {
    triple.replace(['-', '.'], "_")
}

/// Env vars cc-rs checks for a tool for `triple`: the canonical
/// `<TOOL>_<triple with underscores>` (lowercase, as cc-rs builds it),
/// an uppercase variant, and the `TARGET_<TOOL>` fallback.
fn cc_env_names(triple: &str, tool: &str) -> Vec<String> {
    let suffix = target_env_suffix(triple);
    vec![
        format!("{tool}_{suffix}"),
        format!("{tool}_{}", suffix.to_uppercase()),
        format!("TARGET_{tool}"),
    ]
}

/// zig cc/c++ wrapper body. cc-rs passes the *rustc* triple back as
/// `--target=<rust_triple>` / `-target <rust_triple>` (and `-arch <arch>`
/// on macOS), which zig rejects or which conflicts with the wrapper's
/// own `-target <zig_triple>`; drop those arguments (and their values).
fn cross_cc_wrapper_script(zig: &str, lang: &str, zig_triple: &str) -> String {
    let mut body = String::from(
        "#!/bin/sh\nn=$#\ni=0\nwhile [ \"$i\" -lt \"$n\" ]; do\n  arg=$1\n  shift\n  case \"$arg\" in\n    -target|--target|-arch) if [ \"$#\" -gt 0 ]; then shift; i=$((i+1)); fi ;;\n    -target=*|--target=*|-arch=*) ;;\n    *) set -- \"$@\" \"$arg\" ;;\n  esac\n  i=$((i+1))\ndone\nexec ",
    );
    // Empty lang = direct-driver mode (NDK clang): the binary name
    // already encodes the target, so emit no subcommand or -target.
    body.push_str(&shell_quote(zig));
    body.push(' ');
    if !lang.is_empty() {
        for token in [lang, "-target", zig_triple] {
            body.push_str(&shell_quote(token));
            body.push(' ');
        }
    }
    body.push_str("\"$@\"\n");
    body
}

fn write_cargo_cross_tools(
    context: &BuildContext<'_>,
    require_zig: bool,
) -> Result<Option<CrossTools>> {
    // windows-aarch64 (gnullvm) with LLVM-MinGW: compile C with its
    // prefixed clang (ucrt), not zig cc (msvcrt flavor mismatch).
    if context.target.os == "windows"
        && context.target.arch == "aarch64"
        && let Some(mingw) = toolchain::find_llvm_mingw(context.target.arch)
    {
        if cfg!(windows) {
            let llvm_ar = ["llvm-ar", "llvm-ar.exe"]
                .into_iter()
                .map(|name| mingw.root.join("bin").join(name))
                .find(|p| p.is_file());
            let ar = match llvm_ar {
                Some(path) => path.display().to_string(),
                None => match toolchain::check_tool("zig", None, None).path {
                    Some(zig_path) => zig_path,
                    None if require_zig => {
                        return Err(anyhow!("zig not found; install zig for Rust cross-linking"));
                    }
                    None => return Ok(None),
                },
            };
            return Ok(Some(CrossTools {
                cc: mingw.clang.display().to_string(),
                cxx: mingw.clang_cxx.display().to_string(),
                ar,
            }));
        }
        let mut wrappers = Vec::new();
        for (file, compiler) in [
            ("cargo-cc.sh", &mingw.clang),
            ("cargo-c++.sh", &mingw.clang_cxx),
        ] {
            let path = context.work_dir.join(file);
            let script = cross_cc_wrapper_script(&compiler.display().to_string(), "", "");
            fs::write(&path, script)
                .with_context(|| format!("cannot write C cross wrapper {}", path.display()))?;
            make_executable(&path)?;
            wrappers.push(path);
        }
        let ar_path = context.work_dir.join("cargo-ar.sh");
        let llvm_ar = mingw.root.join("bin/llvm-ar");
        if llvm_ar.is_file() {
            write_wrapper(&ar_path, &llvm_ar.display().to_string(), &[])?;
        } else if let Some(zig_path) = toolchain::check_tool("zig", None, None).path {
            write_wrapper(&ar_path, &zig_path, &["ar"])?;
        } else if require_zig {
            return Err(anyhow!("zig not found; install zig for Rust cross-linking"));
        } else {
            return Ok(None);
        }
        wrappers.push(ar_path);
        let mut resolved = Vec::new();
        for path in wrappers {
            let canonical = fs::canonicalize(&path)
                .with_context(|| format!("cannot resolve cross wrapper {}", path.display()))?;
            resolved.push(canonical.display().to_string());
        }
        return Ok(Some(CrossTools {
            cc: resolved[0].clone(),
            cxx: resolved[1].clone(),
            ar: resolved[2].clone(),
        }));
    }
    // Android with an NDK: compile C/C++ with the NDK clang drivers
    // (they know the sysroot headers); zig cc has no Android headers.
    if context.target.os == "android"
        && let Some(clang) = toolchain::android_ndk_clang(context.target, false)
    {
        let cxx_clang =
            toolchain::android_ndk_clang(context.target, true).unwrap_or_else(|| clang.clone());
        if cfg!(windows) {
            let llvm_ar = clang.parent().and_then(|dir| {
                ["llvm-ar", "llvm-ar.exe"]
                    .into_iter()
                    .map(|name| dir.join(name))
                    .find(|p| p.is_file())
            });
            let ar = match llvm_ar {
                Some(path) => path.display().to_string(),
                None => match toolchain::check_tool("zig", None, None).path {
                    Some(zig_path) => zig_path,
                    None if require_zig => {
                        return Err(anyhow!("zig not found; install zig for Rust cross-linking"));
                    }
                    None => return Ok(None),
                },
            };
            return Ok(Some(CrossTools {
                cc: clang.display().to_string(),
                cxx: cxx_clang.display().to_string(),
                ar,
            }));
        }
        let mut wrappers = Vec::new();
        for (file, compiler) in [("cargo-cc.sh", &clang), ("cargo-c++.sh", &cxx_clang)] {
            let path = context.work_dir.join(file);
            let script = cross_cc_wrapper_script(&compiler.display().to_string(), "", "");
            fs::write(&path, script)
                .with_context(|| format!("cannot write C cross wrapper {}", path.display()))?;
            make_executable(&path)?;
            wrappers.push(path);
        }
        let ar_path = context.work_dir.join("cargo-ar.sh");
        let llvm_ar = clang.parent().map(|dir| dir.join("llvm-ar"));
        if let Some(llvm_ar) = llvm_ar.filter(|path| path.is_file()) {
            write_wrapper(&ar_path, &llvm_ar.display().to_string(), &[])?;
        } else if let Some(zig_path) = toolchain::check_tool("zig", None, None).path {
            write_wrapper(&ar_path, &zig_path, &["ar"])?;
        } else if require_zig {
            return Err(anyhow!("zig not found; install zig for Rust cross-linking"));
        } else {
            return Ok(None);
        }
        wrappers.push(ar_path);
        let mut resolved = Vec::new();
        for path in wrappers {
            let canonical = fs::canonicalize(&path)
                .with_context(|| format!("cannot resolve cross wrapper {}", path.display()))?;
            resolved.push(canonical.display().to_string());
        }
        return Ok(Some(CrossTools {
            cc: resolved[0].clone(),
            cxx: resolved[1].clone(),
            ar: resolved[2].clone(),
        }));
    }
    let zig = toolchain::check_tool("zig", None, Some(&toolchain::install_hint("zig")));
    let Some(program) = zig.path else {
        return if require_zig {
            Err(anyhow!("zig not found; install zig for Rust cross-linking"))
        } else {
            Ok(None)
        };
    };
    let mut wrappers = Vec::new();
    for (file, lang) in [("cargo-cc.sh", "cc"), ("cargo-c++.sh", "c++")] {
        let path = context.work_dir.join(file);
        let script = cross_cc_wrapper_script(&program, lang, context.target.zig_triple);
        fs::write(&path, script)
            .with_context(|| format!("cannot write C cross wrapper {}", path.display()))?;
        make_executable(&path)?;
        wrappers.push(path);
    }
    let ar_path = context.work_dir.join("cargo-ar.sh");
    write_wrapper(&ar_path, &program, &["ar"])?;
    wrappers.push(ar_path);
    let mut resolved = Vec::new();
    for path in wrappers {
        let canonical = fs::canonicalize(&path)
            .with_context(|| format!("cannot resolve cross wrapper {}", path.display()))?;
        resolved.push(canonical.display().to_string());
    }
    Ok(Some(CrossTools {
        cc: resolved[0].clone(),
        cxx: resolved[1].clone(),
        ar: resolved[2].clone(),
    }))
}

fn sign_macos_artifact(context: &BuildContext<'_>, artifact: &Path) -> Result<CommandOutput> {
    let artifact = artifact.to_string_lossy().to_string();
    let rcodesign = toolchain::check_tool("rcodesign", None, Some("cargo install apple-codesign"));
    let (program, args, log_name) = if let Some(program) = rcodesign.path {
        (program, vec!["sign".to_string(), artifact], "rcodesign.log")
    } else if std::env::consts::OS == "macos" {
        let codesign = toolchain::check_tool("codesign", None, None);
        let Some(program) = codesign.path else {
            bail!("macOS artifact signing needs rcodesign or codesign");
        };
        (
            program,
            vec![
                "--force".to_string(),
                "--sign".to_string(),
                "-".to_string(),
                artifact,
            ],
            "codesign.log",
        )
    } else {
        bail!(
            "macOS artifacts need ad-hoc signing; install rcodesign with `cargo install apple-codesign`"
        );
    };

    let mut spec = CommandSpec::new(program, context.root);
    for arg in args {
        spec.arg(arg);
    }
    spec.timeout(context.timeout);
    let log_path = context.work_dir.join(log_name);
    let command = exec::run(&spec, &log_path)?;
    if !command.success {
        bail!(
            "macOS ad-hoc signing failed{}; see {}",
            if command.timed_out {
                " (timed out)"
            } else {
                ""
            },
            log_path.display()
        );
    }
    Ok(command)
}

fn write_tool_shim(
    context: &BuildContext<'_>,
    file_name: &str,
    program: &str,
    lead_args: &[&str],
) -> Result<()> {
    let path = context.work_dir.join(file_name);
    let mut body = String::from("#!/bin/sh\nexec ");
    body.push_str(&shell_quote(program));
    for arg in lead_args {
        body.push(' ');
        body.push_str(&shell_quote(arg));
    }
    body.push_str(" \"$@\"\n");
    fs::write(&path, body)
        .with_context(|| format!("cannot write Windows cross-tool {}", path.display()))?;
    make_executable(&path)
}

/// GNU-windres → `zig rc` (MS rc.exe-compatible) translation shim.
///
/// tauri-winres/embed-resource drives `<prefix>-windres` with GNU
/// windres arguments and expects a COFF object back. `zig rc` emits a
/// `.res` instead; the zig linker accepts `.res` content even when the
/// file is named `.o` (verified), so naming is not a problem there.
/// Mapping: `-i` input and `-o` output become positionals after `--`,
/// `-I` include dirs stay `-i` for zig rc (its `-i` is include path,
/// not input!), `-D`→`-d`, `-U`→`-u`, `-c`/`-l` pass through, and
/// format/target/preprocessor flags are dropped (zig rc always emits
/// `.res` and runs its own preprocessor).
fn windres_wrapper_script(zig: &str) -> String {
    let mut body = String::from(concat!(
        "#!/bin/sh\nset -f\ninput=\noutput=\nn=$#\ni=0\n",
        "while [ \"$i\" -lt \"$n\" ]; do\n",
        "  arg=$1\n  shift\n",
        "  case \"$arg\" in\n",
        "    -i) if [ \"$#\" -gt 0 ] || [ \"$i\" -lt \"$n\" ]; then input=$1; shift; i=$((i+1)); fi ;;\n",
        "    -i?*) input=${arg#-i} ;;\n",
        "    --input) if [ \"$i\" -lt \"$n\" ]; then input=$1; shift; i=$((i+1)); fi ;;\n",
        "    --input=*) input=${arg#--input=} ;;\n",
        "    -o) if [ \"$i\" -lt \"$n\" ]; then output=$1; shift; i=$((i+1)); fi ;;\n",
        "    -o?*) output=${arg#-o} ;;\n",
        "    --output) if [ \"$i\" -lt \"$n\" ]; then output=$1; shift; i=$((i+1)); fi ;;\n",
        "    --output=*) output=${arg#--output=} ;;\n",
        "    -O) if [ \"$i\" -lt \"$n\" ]; then shift; i=$((i+1)); fi ;;\n",
        "    -O?*) ;;\n",
        "    --output-format) if [ \"$i\" -lt \"$n\" ]; then shift; i=$((i+1)); fi ;;\n",
        "    --output-format=*) ;;\n",
        "    -F) if [ \"$i\" -lt \"$n\" ]; then shift; i=$((i+1)); fi ;;\n",
        "    -F?*) ;;\n",
        "    --target) if [ \"$i\" -lt \"$n\" ]; then shift; i=$((i+1)); fi ;;\n",
        "    --target=*) ;;\n",
        "    -I) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-i\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    -I?*) set -- \"$@\" \"-i\" \"${arg#-I}\" ;;\n",
        "    --include-dir) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-i\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    --include-dir=*) set -- \"$@\" \"-i\" \"${arg#--include-dir=}\" ;;\n",
        "    -D) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-d\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    -D?*) set -- \"$@\" \"-d\" \"${arg#-D}\" ;;\n",
        "    --define) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-d\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    --define=*) set -- \"$@\" \"-d\" \"${arg#--define=}\" ;;\n",
        "    -U) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-u\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    -U?*) set -- \"$@\" \"-u\" \"${arg#-U}\" ;;\n",
        "    --undefine) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-u\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    --undefine=*) set -- \"$@\" \"-u\" \"${arg#--undefine=}\" ;;\n",
        "    -c) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-c\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    -c?*) set -- \"$@\" \"-c\" \"${arg#-c}\" ;;\n",
        "    --codepage) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-c\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    --codepage=*) set -- \"$@\" \"-c\" \"${arg#--codepage=}\" ;;\n",
        "    -l) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-l\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    -l?*) set -- \"$@\" \"-l\" \"${arg#-l}\" ;;\n",
        "    --language) if [ \"$i\" -lt \"$n\" ]; then set -- \"$@\" \"-l\" \"$1\"; shift; i=$((i+1)); fi ;;\n",
        "    --language=*) set -- \"$@\" \"-l\" \"${arg#--language=}\" ;;\n",
        "    --preprocessor) if [ \"$i\" -lt \"$n\" ]; then shift; i=$((i+1)); fi ;;\n",
        "    --preprocessor-arg) if [ \"$i\" -lt \"$n\" ]; then shift; i=$((i+1)); fi ;;\n",
        "    --preprocessor=*|--preprocessor-arg=*|--use-temp-file|--no-use-temp-file) ;;\n",
        "    -v|--verbose) set -- \"$@\" \"-v\" ;;\n",
        "    --*) ;;\n",
        "    -*) ;;\n",
        "    *) if [ -z \"$input\" ]; then input=$arg; elif [ -z \"$output\" ]; then output=$arg; fi ;;\n",
        "  esac\n",
        "  i=$((i+1))\n",
        "done\n",
        "if [ -z \"$input\" ]; then echo \"windres shim: no input file\" >&2; exit 1; fi\n",
        "if [ -z \"$output\" ]; then output=\"${input}.res\"; fi\n",
        "exec ",
    ));
    body.push_str(&shell_quote(zig));
    body.push_str(" 'rc' \"$@\" -- \"$input\" \"$output\"\n");
    body
}

fn first_tool_path(names: &[String]) -> Option<String> {
    names
        .iter()
        .find_map(|name| toolchain::check_tool(name, None, None).path)
}

fn write_windows_binutils(context: &BuildContext<'_>) -> Result<Option<String>> {
    let prefix = windows_lib_prefix(context.target.arch);
    let zig = toolchain::check_tool("zig", None, None).path;
    let mut wrote = false;

    // dlltool: real MinGW/LLVM first, zig dlltool as fallback so
    // zig-only hosts (no MinGW installation) still get working shims.
    let dlltool_name = format!("{prefix}-dlltool");
    if let Some(program) = first_tool_path(&[
        dlltool_name.clone(),
        "llvm-dlltool".to_string(),
        "dlltool".to_string(),
    ]) {
        write_tool_shim(context, &dlltool_name, &program, &[])?;
        wrote = true;
    } else if let Some(zig) = &zig {
        write_tool_shim(context, &dlltool_name, zig, &["dlltool"])?;
        wrote = true;
    }

    // ar: prefixed/LLVM ar, then zig ar, then a generic ar last resort.
    let ar_name = format!("{prefix}-ar");
    if let Some(program) = first_tool_path(&[ar_name.clone(), "llvm-ar".to_string()]) {
        write_tool_shim(context, &ar_name, &program, &[])?;
        wrote = true;
    } else if let Some(zig) = &zig {
        write_tool_shim(context, &ar_name, zig, &["ar"])?;
        wrote = true;
    } else if let Some(program) = first_tool_path(&["ar".to_string()]) {
        write_tool_shim(context, &ar_name, &program, &[])?;
        wrote = true;
    }

    // windres (issue #2): real windres/llvm-windres when installed,
    // otherwise a GNU-windres → zig rc translation shim. embed-resource
    // looks this binary up by its target-prefixed name in PATH.
    let windres_name = format!("{prefix}-windres");
    if let Some(program) = first_tool_path(&[
        windres_name.clone(),
        "windres".to_string(),
        "llvm-windres".to_string(),
    ]) {
        write_tool_shim(context, &windres_name, &program, &[])?;
        wrote = true;
    } else if let Some(zig) = &zig {
        let path = context.work_dir.join(&windres_name);
        fs::write(&path, windres_wrapper_script(zig))
            .with_context(|| format!("cannot write Windows cross-tool {}", path.display()))?;
        make_executable(&path)?;
        wrote = true;
    }

    if !wrote {
        return Ok(None);
    }
    let path = fs::canonicalize(context.work_dir)
        .with_context(|| format!("cannot resolve {}", context.work_dir.display()))?;
    Ok(Some(path.display().to_string()))
}
fn find_wasm_artifact(dir: &Path, preferred: &str) -> Result<PathBuf> {
    let preferred_path = dir.join(format!("{preferred}.wasm"));
    if preferred_path.is_file() {
        return Ok(preferred_path);
    }

    let mut candidates = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) == Some("wasm") {
            candidates.push(path);
        }
    }
    candidates.sort();
    candidates.into_iter().next().ok_or_else(|| {
        anyhow!(
            "no WASM artifact named `{preferred}.wasm` found in {}",
            dir.display()
        )
    })
}

fn find_executable(dir: &Path, preferred: &str) -> Result<PathBuf> {
    let preferred_path = dir.join(preferred);
    if preferred_path.is_file() {
        return Ok(preferred_path);
    }
    let preferred_exe = dir.join(format!("{preferred}.exe"));
    if preferred_exe.is_file() {
        return Ok(preferred_exe);
    }

    let mut candidates = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name.ends_with(".d") || name.ends_with(".rlib") || name.ends_with(".rmeta") {
            continue;
        }
        if name.ends_with(".exe") {
            candidates.push(path);
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if entry.metadata()?.permissions().mode() & 0o111 == 0 {
                continue;
            }
        }
        candidates.push(path);
    }
    candidates.sort();
    candidates
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no executable artifact found in {}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flint_ir_symbol_rename_preserves_longer_names() {
        let ir = "define i32 @main() {\n  call void @main_helper()\n}\n";
        let renamed = rename_ir_symbol(ir, "main", "flint_entry");
        assert!(renamed.contains("@flint_entry()"));
        assert!(renamed.contains("@main_helper()"));
        assert!(!renamed.contains("@flint_entry_helper"));
    }

    #[test]
    fn flint_ir_riscv_retarget_is_hard_float_and_keeps_macos_section_fix() {
        let ir =
            "target triple = \"riscv64-unknown-linux-gnu\"\ndefine i32 @main() {\n  ret i32 0\n}\n";
        let riscv = target::by_id("linux-riscv64").expect("riscv target");
        let rewritten = sanitize_flint_cross_ir(ir, riscv);
        assert!(rewritten.contains("target triple = \"riscv64-linux-gnu\""));
        assert!(rewritten.contains("@flint_entry()"));

        let macos = target::by_id("macos-arm64").expect("macos target");
        let rewritten = sanitize_flint_cross_ir(
            "target triple = \"aarch64-apple-darwin\"\nsection \".rodata\"\n",
            macos,
        );
        assert!(rewritten.contains("section \"__TEXT,__const\""));
    }

    #[test]
    fn cc_env_names_cover_cc_rs_lookup_forms() {
        let names = cc_env_names("x86_64-pc-windows-gnu", "CC");
        assert!(
            names.contains(&"CC_x86_64_pc_windows_gnu".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"CC_X86_64_PC_WINDOWS_GNU".to_string()),
            "{names:?}"
        );
        assert!(names.contains(&"TARGET_CC".to_string()), "{names:?}");
        assert_eq!(
            target_env_suffix("aarch64-apple-darwin"),
            "aarch64_apple_darwin"
        );
    }

    #[test]
    fn cross_cc_wrapper_script_filters_rustc_target_args() {
        let script = cross_cc_wrapper_script("/opt/zig", "cc", "x86_64-windows-gnu");
        assert!(script.contains("-target|--target|-arch"), "{script}");
        assert!(script.contains("-target=*|--target=*"), "{script}");
        assert!(
            script.contains("'/opt/zig' 'cc' '-target' 'x86_64-windows-gnu'"),
            "{script}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn cross_cc_wrapper_drops_target_and_arch_args() {
        // Fake `zig` echoes its argv; the wrapper must drop rustc-triple
        // --target/-target values and -arch, keep everything else.
        let base = std::env::temp_dir().join(format!("omnibuild-cc-wrap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let fake_zig = base.join("zig");
        fs::write(&fake_zig, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        make_executable(&fake_zig).unwrap();
        let wrapper = base.join("cargo-cc.sh");
        fs::write(
            &wrapper,
            cross_cc_wrapper_script(&fake_zig.display().to_string(), "c++", "aarch64-macos"),
        )
        .unwrap();
        make_executable(&wrapper).unwrap();

        let output = std::process::Command::new(&wrapper)
            .args([
                "--target=x86_64-pc-windows-gnu",
                "-target",
                "x86_64-apple-darwin",
                "-arch",
                "arm64",
                "-c",
                "main.c",
                "-o",
                "main.o",
                "arg with space",
            ])
            .output()
            .expect("run wrapper");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let got: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            got,
            vec![
                "c++",
                "-target",
                "aarch64-macos",
                "-c",
                "main.c",
                "-o",
                "main.o",
                "arg with space"
            ]
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    fn fake_zig_echo(dir: &Path) -> PathBuf {
        let fake = dir.join("zig");
        fs::write(&fake, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        make_executable(&fake).unwrap();
        fake
    }

    #[cfg(unix)]
    #[test]
    fn windows_linker_wrapper_translates_def_and_versioned_libs() {
        let base = std::env::temp_dir().join(format!("omnibuild-winlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let libdir = base.join("libs");
        let extradir = base.join("extra");
        fs::create_dir_all(&libdir).unwrap();
        fs::create_dir_all(&extradir).unwrap();
        for name in ["libwindows.0.53.0.a", "WebView2Loader.dll"] {
            fs::write(libdir.join(name), b"dummy").unwrap();
        }
        fs::write(extradir.join("libsynchronization.a"), b"dummy").unwrap();
        let fake = fake_zig_echo(&base);
        let wrapper = base.join("cargo-linker.sh");
        fs::write(
            &wrapper,
            cross_linker_wrapper_script(
                &fake.display().to_string(),
                "x86_64-windows-gnu",
                "windows",
                std::slice::from_ref(&extradir),
            ),
        )
        .unwrap();
        make_executable(&wrapper).unwrap();

        let output = std::process::Command::new(&wrapper)
            .args([
                "-Wl,/tmp/list.def",
                "-lwindows.0.53.0",
                "-lWebView2Loader.dll",
                "-lsynchronization",
                "-lkernel32",
                "-l:libpthread.a",
                "-lmsvcrt",
                "-lgcc_eh",
                "-nodefaultlibs",
                "-Wl,-Bdynamic",
                "-L",
                &libdir.display().to_string(),
                "-shared",
                "-o",
                "out.dll",
            ])
            .output()
            .expect("run wrapper");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let got: Vec<&str> = stdout.lines().collect();
        let expected = vec![
            "cc".to_string(),
            "-target".to_string(),
            "x86_64-windows-gnu".to_string(),
            "/tmp/list.def".to_string(),
            libdir.join("libwindows.0.53.0.a").display().to_string(),
            libdir.join("WebView2Loader.dll").display().to_string(),
            extradir.join("libsynchronization.a").display().to_string(),
            "-lkernel32".to_string(),
            "-lunwind".to_string(),
            "-L".to_string(),
            libdir.display().to_string(),
            "-shared".to_string(),
            "-o".to_string(),
            "out.dll".to_string(),
        ];
        assert_eq!(got, expected.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn windres_wrapper_translates_gnu_args_to_zig_rc() {
        let base = std::env::temp_dir().join(format!("omnibuild-windres-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let fake = fake_zig_echo(&base);
        let wrapper = base.join("x86_64-w64-mingw32-windres");
        fs::write(
            &wrapper,
            windres_wrapper_script(&fake.display().to_string()),
        )
        .unwrap();
        make_executable(&wrapper).unwrap();

        let output = std::process::Command::new(&wrapper)
            .args([
                "-Ocoff",
                "-i",
                "app.rc",
                "-o",
                "app.o",
                "-I",
                "include dir",
                "-DFOO=1",
                "--include-dir=other",
                "--target=x86_64-w64-mingw32",
            ])
            .output()
            .expect("run windres shim");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let got: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            got,
            vec![
                "rc",
                "-i",
                "include dir",
                "-d",
                "FOO=1",
                "-i",
                "other",
                "--",
                "app.rc",
                "app.o"
            ]
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn android_zig_linker_wrapper_resolves_ndk_stubs() {
        let base =
            std::env::temp_dir().join(format!("omnibuild-androidlink-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let ndk_lib = base.join("ndk-lib");
        fs::create_dir_all(&ndk_lib).unwrap();
        for name in [
            "libdl.so",
            "liblog.so",
            "libm.so",
            "libc.so",
            "libunwind.so",
        ] {
            fs::write(ndk_lib.join(name), b"dummy").unwrap();
        }
        let fake = fake_zig_echo(&base);
        let wrapper = base.join("cargo-linker.sh");
        fs::write(
            &wrapper,
            cross_linker_wrapper_script(
                &fake.display().to_string(),
                "aarch64-linux-android",
                "android",
                std::slice::from_ref(&ndk_lib),
            ),
        )
        .unwrap();
        make_executable(&wrapper).unwrap();

        // A just-written script can briefly reject exec with ETXTBSY
        // (errno 26) on busy runners; retry the spawn a few times.
        let mut spawned = None;
        for _ in 0..25 {
            match std::process::Command::new(&wrapper)
                .args([
                    "-Wl,-Bdynamic",
                    "-ldl",
                    "-llog",
                    "-lm",
                    "-lc",
                    "-lunwind",
                    "-nodefaultlibs",
                    "-pie",
                ])
                .output()
            {
                Ok(out) => {
                    spawned = Some(out);
                    break;
                }
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(e) => panic!("run wrapper: {e}"),
            }
        }
        let output = spawned.expect("run wrapper after ETXTBSY retries");
        assert!(
            output.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let got: Vec<&str> = stdout.lines().collect();
        let expected: Vec<String> = vec![
            "cc".into(),
            "-target".into(),
            "aarch64-linux-android".into(),
            ndk_lib.join("libdl.so").display().to_string(),
            ndk_lib.join("liblog.so").display().to_string(),
            ndk_lib.join("libm.so").display().to_string(),
            ndk_lib.join("libc.so").display().to_string(),
            ndk_lib.join("libunwind.so").display().to_string(),
            "-nodefaultlibs".into(),
            "-pie".into(),
        ];
        assert_eq!(got, expected.iter().map(|s| s.as_str()).collect::<Vec<_>>());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn go_os_arch_mapping_covers_registry_targets() {
        for (id, goos, goarch) in [
            ("linux-x86_64", "linux", "amd64"),
            ("windows-x86_64", "windows", "amd64"),
            ("windows-arm64", "windows", "arm64"),
            ("macos-arm64", "darwin", "arm64"),
            ("android-arm64", "android", "arm64"),
            ("wasm32-wasi", "wasip1", "wasm"),
            ("linux-riscv64", "linux", "riscv64"),
        ] {
            let spec = target::by_id(id).unwrap();
            assert_eq!(go_os_arch(spec).unwrap(), (goos, goarch), "{id}");
        }
    }

    #[test]
    fn android_ndk_clang_linker_wrapper_is_direct_driver() {
        let script = cross_linker_wrapper_script(
            "/ndk/bin/aarch64-linux-android24-clang",
            "",
            "android",
            &[],
        );
        assert!(
            script.contains("exec '/ndk/bin/aarch64-linux-android24-clang' \"$@\""),
            "{script}"
        );
        assert!(!script.contains("'cc' '-target'"), "{script}");
    }
}
