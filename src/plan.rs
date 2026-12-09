use crate::{
    config::{Config, VerificationConfig},
    detect::DetectionReport,
    target::{self, TargetSpec, Tier},
    toolchain::{self, ToolCheck},
};
use anyhow::{Result, anyhow};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct BuildPlan {
    pub schema_version: u32,
    pub project: PlannedProject,
    pub build_mode: String,
    pub verification: VerificationConfig,
    pub targets: Vec<PlannedTarget>,
}

#[derive(Debug, Serialize)]
pub struct PlannedProject {
    pub name: String,
    pub root: String,
    pub language: String,
    pub build_system: String,
}

#[derive(Debug, Serialize)]
pub struct PlannedTarget {
    pub id: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub abi: &'static str,
    pub tier: Tier,
    pub llvm_triple: &'static str,
    pub rust_triple: &'static str,
    pub flint_triple: &'static str,
    pub binary_format: &'static str,
    pub readiness: Readiness,
}

#[derive(Debug, Serialize)]
pub struct Readiness {
    pub status: ReadinessStatus,
    pub build_host: String,
    pub cross: bool,
    pub adapter: String,
    pub reason: Option<String>,
    pub tools: Vec<ToolCheck>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessStatus {
    Ready,
    Blocked,
    Experimental,
    Unsupported,
}

impl ReadinessStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ReadinessStatus::Ready => "ready",
            ReadinessStatus::Blocked => "blocked",
            ReadinessStatus::Experimental => "experimental",
            ReadinessStatus::Unsupported => "unsupported",
        }
    }
}

pub fn build_plan(
    source: &Path,
    config: &Config,
    report: &DetectionReport,
    targets: &[&'static TargetSpec],
) -> Result<BuildPlan> {
    let primary = primary_project(report)
        .ok_or_else(|| anyhow!("no supported project detected in {}", report.source))?;

    let name = if config.project.name.trim().is_empty() || config.project.name == "auto" {
        primary.name.clone()
    } else {
        config.project.name.clone()
    };

    let root = if primary.root == "." {
        report.source.clone()
    } else {
        source.join(&primary.root).display().to_string()
    };
    let needs_pkg_config = project_needs_pkg_config(source, primary);
    let project_root = if primary.root == "." {
        source.to_path_buf()
    } else {
        source.join(&primary.root)
    };

    let planned_targets = targets
        .iter()
        .map(|spec| PlannedTarget {
            id: spec.id,
            os: spec.os,
            arch: spec.arch,
            abi: spec.abi,
            tier: spec.tier,
            llvm_triple: spec.llvm_triple,
            rust_triple: spec.rust_triple,
            flint_triple: spec.flint_triple,
            binary_format: spec.binary_format,
            readiness: target_readiness_for_project(
                spec,
                &primary.build_system,
                needs_pkg_config,
                &project_root,
            ),
        })
        .collect();

    Ok(BuildPlan {
        schema_version: 1,
        project: PlannedProject {
            name,
            root,
            language: primary.language.clone(),
            build_system: primary.build_system.clone(),
        },
        build_mode: config.build.mode.clone(),
        verification: config.verification.clone(),
        targets: planned_targets,
    })
}

pub fn primary_project(report: &DetectionReport) -> Option<&crate::detect::Detection> {
    report.projects.iter().min_by_key(|project| {
        (
            root_depth(&project.root),
            build_system_priority(&project.build_system),
            project.root.clone(),
        )
    })
}

fn root_depth(root: &str) -> usize {
    if root == "." {
        0
    } else {
        root.split('/').count()
    }
}

fn build_system_priority(build_system: &str) -> usize {
    match build_system {
        "Cargo" => 0,
        "CMake" => 1,
        "Flint" => 2,
        "Go" => 3,
        "npm" => 4,
        "Maven" => 5,
        "Gradle" => 6,
        "SwiftPM" => 7,
        "dotnet" => 8,
        _ => 9,
    }
}

fn target_env_suffix(triple: &str) -> String {
    triple.replace(['-', '.'], "_")
}

/// Crates whose (transitive) native build goes through pkg-config and a
/// target sysroot — notably the glib/GTK/WebKit stack behind Tauri apps.
const PKG_CONFIG_CRATES: &[&str] = &[
    "glib-sys",
    "gtk-sys",
    "gtk4-sys",
    "gdk-sys",
    "gdk4-sys",
    "pango-sys",
    "atk-sys",
    "soup3-sys",
    "webkit2gtk-sys",
    "webkit2gtk4-sys",
    "javascriptcore-rs",
    // Safe wrappers re-export the *-sys crates above.
    "glib",
    "gtk",
    "gtk4",
    "webkit2gtk",
    "wry",
    "tauri",
    "tauri-runtime-wry",
];

pub fn cargo_manifest_needs_pkg_config(text: &str) -> bool {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let key = line
            .split(['=', '.'])
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .trim_matches('\'');
        if PKG_CONFIG_CRATES.contains(&key) {
            return true;
        }
    }
    false
}

pub fn project_needs_pkg_config(source: &Path, primary: &crate::detect::Detection) -> bool {
    if primary.build_system != "Cargo" {
        return false;
    }
    let mut candidates = Vec::new();
    if let Some(manifest) = &primary.manifest {
        candidates.push(source.join(manifest));
    }
    if primary.root != "." {
        candidates.push(source.join(&primary.root).join("Cargo.toml"));
    }
    candidates.push(source.join("Cargo.toml"));
    candidates.iter().any(|path| {
        std::fs::read_to_string(path)
            .map(|text| cargo_manifest_needs_pkg_config(&text))
            .unwrap_or(false)
    })
}

/// Probe for a configured cross pkg-config sysroot for `spec`: a
/// `glib-2.0.pc` reachable via `PKG_CONFIG_PATH`/`PKG_CONFIG_LIBDIR`
/// (generic or per-target `_<triple>` variants) or under
/// `PKG_CONFIG_SYSROOT_DIR`. Pure over `env` so tests can drive it.
fn pkg_config_sysroot_ready(
    spec: &'static TargetSpec,
    env: impl Fn(&str) -> Option<String>,
) -> bool {
    let suffix = target_env_suffix(spec.rust_triple);
    let upper = suffix.to_uppercase();
    let path_vars = [
        format!("PKG_CONFIG_PATH_{suffix}"),
        format!("PKG_CONFIG_PATH_{upper}"),
        "PKG_CONFIG_PATH".to_string(),
        format!("PKG_CONFIG_LIBDIR_{suffix}"),
        format!("PKG_CONFIG_LIBDIR_{upper}"),
        "PKG_CONFIG_LIBDIR".to_string(),
    ];
    for var in &path_vars {
        if let Some(value) = env(var).filter(|value| !value.trim().is_empty()) {
            for dir in std::env::split_paths(Path::new(&value)) {
                if dir.join("glib-2.0.pc").is_file() {
                    return true;
                }
            }
        }
    }
    if let Some(sysroot) = env("PKG_CONFIG_SYSROOT_DIR").filter(|value| !value.trim().is_empty()) {
        let root = Path::new(&sysroot);
        for triple in [spec.rust_triple, spec.llvm_triple] {
            for rel in [
                format!("usr/lib/{triple}/pkgconfig/glib-2.0.pc"),
                format!("usr/lib/{triple}/pkg-config/glib-2.0.pc"),
            ] {
                if root.join(rel).is_file() {
                    return true;
                }
            }
        }
        for rel in [
            "usr/lib/pkgconfig/glib-2.0.pc",
            "usr/lib64/pkgconfig/glib-2.0.pc",
            "usr/share/pkgconfig/glib-2.0.pc",
        ] {
            if root.join(rel).is_file() {
                return true;
            }
        }
    }
    false
}

fn check_any_tool(names: &[&str], hint: &str) -> ToolCheck {
    for name in names {
        let tool = toolchain::check_tool(name, None, Some(hint));
        if tool.available {
            return tool;
        }
    }
    toolchain::check_tool(names[0], None, Some(hint))
}

/// Readiness with project knowledge. `needs_pkg_config` should be true
/// when the Cargo manifest depends on pkg-config-driven native libraries
/// (glib/GTK/WebKit via `*-sys` crates); a Linux cross target is then only
/// READY if a cross pkg-config sysroot is actually configured (issue #5).
pub fn target_readiness_for_project(
    spec: &'static TargetSpec,
    adapter: &str,
    needs_pkg_config: bool,
    project_root: &Path,
) -> Readiness {
    let host = target::host();
    let cross = host.map(|host| host.id != spec.id).unwrap_or(true);
    let mut tools = Vec::new();

    let (status, reason) = if spec.tier == Tier::Unsupported {
        (
            ReadinessStatus::Unsupported,
            Some(format!("excluded from 0.1: {}", spec.notes)),
        )
    } else {
        match adapter {
            "Cargo" => {
                let cargo = toolchain::check_tool("cargo", None, None);
                tools.push(cargo.clone());
                if !cargo.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("cargo not found; install a Rust toolchain".to_string()),
                    )
                } else if !cross {
                    (ReadinessStatus::Ready, None)
                } else {
                    let std_installed = toolchain::rust_std_installed(spec.rust_triple);
                    let rust_src = toolchain::rust_src_installed();
                    tools.push(ToolCheck {
                        tool: format!("rust-std:{}", spec.rust_triple),
                        available: std_installed,
                        path: None,
                        hint: Some(if rust_src {
                            "missing target std; will build it from rust-src".to_string()
                        } else {
                            format!("rustup target add {}", spec.rust_triple)
                        }),
                    });
                    if !std_installed {
                        tools.push(ToolCheck {
                            tool: "rust-src".to_string(),
                            available: rust_src,
                            path: None,
                            hint: Some("rustup component add rust-src".to_string()),
                        });
                    }
                    let linker = if spec.os == "wasi" {
                        None
                    } else if spec.os == "android" {
                        // The NDK clang driver can link Android without zig.
                        match toolchain::android_ndk_clang(spec, false) {
                            Some(path) => Some(ToolCheck {
                                tool: "android-ndk-clang".to_string(),
                                available: true,
                                path: Some(path.display().to_string()),
                                hint: None,
                            }),
                            None => Some(toolchain::check_tool(
                                "zig",
                                None,
                                Some(&toolchain::install_hint("zig")),
                            )),
                        }
                    } else if spec.os == "windows" && spec.arch == "aarch64" {
                        // gnullvm needs an LLVM-MinGW clang linker; zig cc
                        // (MinGW-gnu/msvcrt flavor) cannot link it.
                        match toolchain::find_llvm_mingw(spec.arch) {
                            Some(mingw) => Some(ToolCheck {
                                tool: "llvm-mingw-clang".to_string(),
                                available: true,
                                path: Some(mingw.clang.display().to_string()),
                                hint: None,
                            }),
                            None => Some(toolchain::check_tool(
                                "zig",
                                None,
                                Some(&toolchain::install_hint("zig")),
                            )),
                        }
                    } else {
                        Some(toolchain::check_tool(
                            "zig",
                            None,
                            Some(&toolchain::install_hint("zig")),
                        ))
                    };
                    if let Some(linker) = &linker {
                        tools.push(linker.clone());
                    }
                    let windows_binutils_ready = if spec.os == "windows" && !std_installed {
                        let prefix = match spec.arch {
                            "aarch64" => "aarch64-w64-mingw32",
                            _ => "x86_64-w64-mingw32",
                        };
                        let dlltool = check_any_tool(
                            &[&format!("{prefix}-dlltool"), "llvm-dlltool", "dlltool"],
                            "install llvm-dlltool or mingw-w64 dlltool",
                        );
                        let ar = check_any_tool(
                            &[&format!("{prefix}-ar"), "llvm-ar"],
                            "install llvm-ar or a target archiver",
                        );
                        // The adapter also shims dlltool/ar via zig
                        // (`zig dlltool`/`zig ar`), so zig satisfies this
                        // requirement on hosts without MinGW binutils.
                        let zig_available =
                            linker.as_ref().map(|tool| tool.available).unwrap_or(false);
                        let ready = (dlltool.available && ar.available) || zig_available;
                        tools.push(dlltool);
                        tools.push(ar);
                        ready
                    } else {
                        true
                    };
                    let macos_signer_ready = if spec.os == "macos" {
                        let signer = check_any_tool(
                            &["rcodesign", "codesign"],
                            "install rcodesign: cargo install apple-codesign",
                        );
                        let ready = signer.available;
                        tools.push(signer);
                        ready
                    } else {
                        true
                    };
                    // Issue #5: a project with glib/GTK/WebKit-style native
                    // deps cannot cross-build for Linux just because std+zig
                    // exist — pkg-config needs a target sysroot. Pure-Rust
                    // projects (needs_pkg_config == false) are unaffected.
                    let pkg_config_ready = if needs_pkg_config && spec.os == "linux" {
                        let ready = pkg_config_sysroot_ready(spec, |name| std::env::var(name).ok());
                        tools.push(ToolCheck {
                            tool: format!("pkgconfig-sysroot:{}", spec.rust_triple),
                            available: ready,
                            path: None,
                            hint: Some(format!(
                                "install the target sysroot libraries pkg-config needs (glib-2.0/GTK/WebKit .pc files for {}) and set PKG_CONFIG_SYSROOT_DIR or PKG_CONFIG_PATH_{}",
                                spec.rust_triple,
                                target_env_suffix(spec.rust_triple)
                            )),
                        });
                        ready
                    } else {
                        true
                    };
                    if !std_installed && !rust_src {
                        (
                            ReadinessStatus::Blocked,
                            Some(format!(
                                "Rust std for `{}` is missing and rust-src is not installed",
                                spec.rust_triple
                            )),
                        )
                    } else if linker.as_ref().is_some_and(|tool| !tool.available) {
                        (
                            ReadinessStatus::Blocked,
                            Some(format!(
                                "Rust cross-linking `{}` needs {}",
                                spec.rust_triple,
                                linker
                                    .as_ref()
                                    .map(|tool| tool.tool.as_str())
                                    .unwrap_or("a linker")
                            )),
                        )
                    } else if !windows_binutils_ready {
                        (
                            ReadinessStatus::Blocked,
                            Some(
                                "building Rust std for Windows needs llvm-dlltool and llvm-ar"
                                    .to_string(),
                            ),
                        )
                    } else if !macos_signer_ready {
                        (
                            ReadinessStatus::Blocked,
                            Some(
                                "macOS artifacts need ad-hoc signing; install rcodesign with `cargo install apple-codesign`"
                                    .to_string(),
                            ),
                        )
                    } else if !pkg_config_ready {
                        (
                            ReadinessStatus::Blocked,
                            Some(format!(
                                "project has native pkg-config dependencies (e.g. glib/GTK/WebKit via *-sys crates) but no cross pkg-config sysroot for `{}` was found; install the target sysroot packages or set PKG_CONFIG_SYSROOT_DIR / PKG_CONFIG_PATH_{} to a directory containing glib-2.0.pc",
                                spec.rust_triple,
                                target_env_suffix(spec.rust_triple)
                            )),
                        )
                    } else if spec.os == "android" {
                        // Android linking needs the NDK sysroot stubs
                        // (libdl/liblog/libm/libc): zig cannot provide
                        // Android libc and rustc's raw-dylibs are empty
                        // without the NDK. READY only when detected.
                        match toolchain::android_ndk_lib_dir(spec) {
                            Some(dir) => (
                                ReadinessStatus::Ready,
                                Some(format!(
                                    "builds Android with the NDK sysroot at {}",
                                    dir.display()
                                )),
                            ),
                            None => (
                                ReadinessStatus::Blocked,
                                Some(
                                    "cross-building for Android needs an Android NDK sysroot (libdl/liblog/libm stubs): set ANDROID_NDK_HOME or install the NDK under $ANDROID_SDK_ROOT/ndk, or run OmniBuild on Android (Termux) instead"
                                        .to_string(),
                                ),
                            ),
                        }
                    } else if spec.os == "windows" && spec.arch == "aarch64" {
                        // rustc's gnullvm target expects an LLVM-MinGW
                        // (lld-link/ucrt) flavor; zig cc provides a
                        // MinGW-gnu (msvcrt) link and leaves CRT/unwind
                        // symbols undefined. Ready only with LLVM-MinGW.
                        match toolchain::find_llvm_mingw(spec.arch) {
                            Some(mingw) => (
                                ReadinessStatus::Ready,
                                Some(format!(
                                    "builds with LLVM-MinGW clang at {} (gnullvm)",
                                    mingw.clang.display()
                                )),
                            ),
                            None => (
                                ReadinessStatus::Experimental,
                                Some(
                                    "Rust aarch64-pc-windows-gnullvm expects an LLVM-MinGW (lld-link/ucrt) linker; install LLVM-MinGW (or set LLVM_MINGW_DIR) — zig cc provides a MinGW-gnu link, which leaves CRT/unwind symbols undefined"
                                        .to_string(),
                                ),
                            ),
                        }
                    } else if spec.os == "macos" {
                        (
                            ReadinessStatus::Ready,
                            Some("builds and ad-hoc signs a Mach-O artifact for macOS".to_string()),
                        )
                    } else if spec.os == "wasi" {
                        let wasmtime = toolchain::check_tool(
                            "wasmtime",
                            None,
                            Some(&toolchain::install_hint("wasmtime")),
                        );
                        let available = wasmtime.available;
                        tools.push(wasmtime);
                        if !std_installed {
                            // A `-Z build-std` sysroot has no WASI libc
                            // (crt1-command.o/libc.a), so the final link
                            // can never succeed; say so instead of READY.
                            (
                                ReadinessStatus::Blocked,
                                Some(format!(
                                    "Rust std for `{}` is not installed and build-std cannot link WASI binaries (no crt1/libc.a in a build-std sysroot); install it with `rustup target add {}`",
                                    spec.rust_triple, spec.rust_triple
                                )),
                            )
                        } else {
                            (
                                ReadinessStatus::Ready,
                                Some(if available {
                                    "builds WASI; executes with wasmtime".to_string()
                                } else {
                                    "builds WASI; install wasmtime to execute".to_string()
                                }),
                            )
                        }
                    } else if std_installed {
                        (ReadinessStatus::Ready, None)
                    } else {
                        (
                            ReadinessStatus::Ready,
                            Some(format!(
                                "builds Rust std from rust-src with {}",
                                linker
                                    .as_ref()
                                    .map(|tool| tool.tool.as_str())
                                    .unwrap_or("linker")
                            )),
                        )
                    }
                }
            }
            "Flint" => {
                let flintc = toolchain::check_tool(
                    "flintc",
                    Some("FLINTC"),
                    Some("set FLINTC or add flintc to PATH"),
                );
                tools.push(flintc.clone());
                if !flintc.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("flintc not found; set FLINTC or add it to PATH".to_string()),
                    )
                } else if !cross {
                    (ReadinessStatus::Ready, None)
                } else {
                    let zig =
                        toolchain::check_tool("zig", None, Some(&toolchain::install_hint("zig")));
                    tools.push(zig.clone());
                    let runtime_ready = flintc
                        .path
                        .as_deref()
                        .map(Path::new)
                        .and_then(Path::parent)
                        .map(|root| {
                            root.join("runtime/runtime.c").is_file()
                                && root.join("runtime/flint_aegis.c").is_file()
                        })
                        .unwrap_or(false);
                    if spec.os == "wasi" {
                        if !zig.available {
                            (
                                ReadinessStatus::Blocked,
                                Some("Flint WASI needs zig; install zig".to_string()),
                            )
                        } else if !runtime_ready {
                            (
                                ReadinessStatus::Blocked,
                                Some(
                                    "Flint runtime sources were not found next to flintc; cannot build WASI"
                                        .to_string(),
                                ),
                            )
                        } else {
                            let wasmtime = toolchain::check_tool(
                                "wasmtime",
                                None,
                                Some(&toolchain::install_hint("wasmtime")),
                            );
                            let available = wasmtime.available;
                            tools.push(wasmtime);
                            (
                                ReadinessStatus::Ready,
                                Some(if available {
                                    "builds Flint WASI; executes with wasmtime".to_string()
                                } else {
                                    "builds Flint WASI; install wasmtime to execute".to_string()
                                }),
                            )
                        }
                    } else if spec.os == "android" {
                        (
                            ReadinessStatus::Experimental,
                            Some(
                                "Flint Android cross-builds need a native Android toolchain; run OmniBuild on the Android device"
                                    .to_string(),
                            ),
                        )
                    } else if !matches!(spec.os, "linux" | "windows" | "macos") {
                        (
                            ReadinessStatus::Experimental,
                            Some(format!(
                                "Flint cross-link for `{}` is not implemented",
                                spec.os
                            )),
                        )
                    } else if spec.os == "linux"
                        && !matches!(spec.arch, "x86_64" | "aarch64" | "riscv64")
                    {
                        (
                            ReadinessStatus::Experimental,
                            Some(format!(
                                "Flint cross-link is provisioned for x86_64/aarch64/riscv64 Linux; `{}` is not tested",
                                spec.arch
                            )),
                        )
                    } else if !zig.available {
                        (
                            ReadinessStatus::Blocked,
                            Some("Flint cross-link needs zig; install zig".to_string()),
                        )
                    } else if !runtime_ready {
                        (
                            ReadinessStatus::Blocked,
                            Some(
                                "Flint runtime sources were not found next to flintc; cannot cross-link"
                                    .to_string(),
                            ),
                        )
                    } else {
                        let macos_signer_ready = if spec.os == "macos" {
                            let signer = check_any_tool(
                                &["rcodesign", "codesign"],
                                "install rcodesign: cargo install apple-codesign",
                            );
                            let ready = signer.available;
                            tools.push(signer);
                            ready
                        } else {
                            true
                        };
                        if !macos_signer_ready {
                            (
                                ReadinessStatus::Blocked,
                                Some(
                                    "macOS Flint artifacts need ad-hoc signing; install rcodesign with `cargo install apple-codesign`"
                                        .to_string(),
                                ),
                            )
                        } else {
                            let reason = match (spec.os, spec.arch) {
                                ("windows", _) => {
                                    "cross-links the Flint object with Zig's MinGW runtime; execute on Windows"
                                }
                                ("macos", _) => {
                                    "cross-links the Flint object with Zig's macOS runtime and ad-hoc signs it"
                                }
                                ("linux", "riscv64") => {
                                    "re-emits Flint IR for Zig's hard-float RISC-V ABI, then links against the Zig-built C runtime"
                                }
                                _ => "cross-links the Flint object with a Zig-built C runtime",
                            };
                            (ReadinessStatus::Ready, Some(reason.to_string()))
                        }
                    }
                }
            }
            "CMake" => {
                let cmake =
                    toolchain::check_tool("cmake", None, Some(&toolchain::install_hint("cmake")));
                tools.push(cmake.clone());
                if !cmake.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("cmake not found; install it to use the CMake adapter".to_string()),
                    )
                } else if !cross {
                    let clang = toolchain::check_tool("clang", None, None);
                    tools.push(clang.clone());
                    if clang.available {
                        (ReadinessStatus::Ready, None)
                    } else {
                        (
                            ReadinessStatus::Blocked,
                            Some("clang not found; install a C/C++ toolchain".to_string()),
                        )
                    }
                } else {
                    let zig =
                        toolchain::check_tool("zig", None, Some(&toolchain::install_hint("zig")));
                    tools.push(zig.clone());
                    if !zig.available {
                        (
                            ReadinessStatus::Blocked,
                            Some(
                                "cross C/C++ needs zig or a target sysroot; install zig"
                                    .to_string(),
                            ),
                        )
                    } else if matches!(spec.os, "linux" | "windows") {
                        (ReadinessStatus::Ready, None)
                    } else if spec.os == "wasi" {
                        let wasmtime = toolchain::check_tool(
                            "wasmtime",
                            None,
                            Some(&toolchain::install_hint("wasmtime")),
                        );
                        let available = wasmtime.available;
                        tools.push(wasmtime);
                        (
                            ReadinessStatus::Ready,
                            Some(if available {
                                "builds WASI; executes with wasmtime".to_string()
                            } else {
                                "builds WASI; install wasmtime to execute".to_string()
                            }),
                        )
                    } else {
                        (
                            ReadinessStatus::Experimental,
                            Some(format!(
                                "CMake cross-build for `{}` is not implemented yet",
                                spec.os
                            )),
                        )
                    }
                }
            }
            "Go" => {
                let go = toolchain::check_tool("go", None, Some(&toolchain::install_hint("go")));
                tools.push(go.clone());
                if !go.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("go not found; install the Go toolchain".to_string()),
                    )
                } else if crate::adapter::go_os_arch(spec).is_err() {
                    (
                        ReadinessStatus::Experimental,
                        Some(format!(
                            "Go cross-build for `{}` is not supported by the Go adapter",
                            spec.id
                        )),
                    )
                } else {
                    (
                        ReadinessStatus::Ready,
                        Some(
                            "builds with `go build` (CGO_ENABLED=0); cross via GOOS/GOARCH"
                                .to_string(),
                        ),
                    )
                }
            }
            "npm" => {
                let node = toolchain::check_tool("node", None, None);
                tools.push(node.clone());
                let npm = toolchain::check_tool("npm", None, Some(&toolchain::install_hint("npm")));
                tools.push(npm.clone());
                if !node.available || !npm.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("npm builds need Node.js and npm".to_string()),
                    )
                } else {
                    (
                        ReadinessStatus::Ready,
                        Some(
                            "installs, optionally builds, and packs with npm; platform-independent"
                                .to_string(),
                        ),
                    )
                }
            }
            "Maven" => {
                let java = toolchain::check_tool("java", None, None);
                tools.push(java.clone());
                let mvnw = project_root.join("mvnw").is_file();
                let mvn = if mvnw {
                    ToolCheck {
                        tool: "mvnw".to_string(),
                        available: true,
                        path: None,
                        hint: None,
                    }
                } else {
                    toolchain::check_tool("mvn", None, Some(&toolchain::install_hint("maven")))
                };
                tools.push(mvn.clone());
                if !java.available || !mvn.available {
                    (
                        ReadinessStatus::Blocked,
                        Some(
                            "Maven builds need a JDK and Maven (or ./mvnw in the project root)"
                                .to_string(),
                        ),
                    )
                } else {
                    (
                        ReadinessStatus::Ready,
                        Some(
                            "builds a jar with Maven; platform-independent for every target"
                                .to_string(),
                        ),
                    )
                }
            }
            "Gradle" => {
                let java = toolchain::check_tool("java", None, None);
                tools.push(java.clone());
                let gradlew = project_root.join("gradlew").is_file();
                let gradle = if gradlew {
                    ToolCheck {
                        tool: "gradlew".to_string(),
                        available: true,
                        path: None,
                        hint: None,
                    }
                } else {
                    toolchain::check_tool("gradle", None, Some(&toolchain::install_hint("gradle")))
                };
                tools.push(gradle.clone());
                if !java.available || !gradle.available {
                    (
                        ReadinessStatus::Blocked,
                        Some(
                            "Gradle builds need a JDK and Gradle (or ./gradlew in the project root)"
                                .to_string(),
                        ),
                    )
                } else {
                    (
                        ReadinessStatus::Ready,
                        Some(
                            "builds a jar with Gradle; platform-independent for every target"
                                .to_string(),
                        ),
                    )
                }
            }
            "SwiftPM" => {
                let swift =
                    toolchain::check_tool("swift", None, Some(&toolchain::install_hint("swift")));
                tools.push(swift.clone());
                if !swift.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("swift not found; install a Swift toolchain".to_string()),
                    )
                } else if cross {
                    (
                        ReadinessStatus::Blocked,
                        Some(
                            "Swift cross-builds need an explicit SDK (--swift-sdk); only native builds are supported"
                                .to_string(),
                        ),
                    )
                } else {
                    (ReadinessStatus::Ready, None)
                }
            }
            "dotnet" => {
                let dotnet =
                    toolchain::check_tool("dotnet", None, Some(&toolchain::install_hint("dotnet")));
                tools.push(dotnet.clone());
                if !dotnet.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("dotnet not found; install the .NET SDK".to_string()),
                    )
                } else if crate::adapter::dotnet_rid(spec).is_err() {
                    (
                        ReadinessStatus::Experimental,
                        Some(format!(
                            "dotnet publish for `{}` needs a supported runtime identifier (linux/windows/macos x64/arm64)",
                            spec.id
                        )),
                    )
                } else {
                    (
                        ReadinessStatus::Ready,
                        Some(
                            "publishes a self-contained single-file app with dotnet publish"
                                .to_string(),
                        ),
                    )
                }
            }
            "Python" => {
                let python = toolchain::check_tool(
                    "python3",
                    None,
                    Some(&toolchain::install_hint("python3")),
                );
                tools.push(python.clone());
                if !python.available {
                    (
                        ReadinessStatus::Blocked,
                        Some("python3 not found; install Python 3".to_string()),
                    )
                } else if cross {
                    (
                        ReadinessStatus::Experimental,
                        Some(
                            "wheels are built with the host Python; cross-platform wheel tags are not guaranteed"
                                .to_string(),
                        ),
                    )
                } else {
                    (
                        ReadinessStatus::Ready,
                        Some("builds a wheel with pip wheel".to_string()),
                    )
                }
            }
            other => (
                ReadinessStatus::Blocked,
                Some(format!("no adapter for build system `{other}`")),
            ),
        }
    };

    if spec.id == "linux-x86_64-musl" {
        tools.push(toolchain::check_tool(
            "qemu-x86_64",
            None,
            Some(&toolchain::install_hint("qemu-x86_64")),
        ));
    }

    Readiness {
        status,
        build_host: target::host_id().to_string(),
        cross,
        adapter: adapter.to_string(),
        reason,
        tools,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, detect};
    use std::fs;
    use std::path::PathBuf;

    fn tempdir(tag: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp"));
        fs::create_dir_all(&base).expect("create test temp base");
        let dir = base.join(format!("{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create test temp dir");
        dir
    }

    fn rust_project(tag: &str) -> PathBuf {
        let root = tempdir(tag);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        root
    }

    #[test]
    fn host_target_is_ready_for_native_cargo() {
        let Some(host) = target::host() else {
            return;
        };
        let root = rust_project("plan-host");
        let report = detect::detect(&root, 4).unwrap();
        let config = Config::default();
        let plan = build_plan(&root, &config, &report, &[host]).unwrap();
        assert_eq!(plan.project.name, "demo");
        assert_eq!(plan.targets[0].readiness.status, ReadinessStatus::Ready);
    }

    #[test]
    fn cross_cargo_target_reports_actionable_readiness() {
        let Some(host) = target::host() else {
            return;
        };
        if host.id == "windows-x86_64" {
            return;
        }
        let root = rust_project("plan-cross");
        let report = detect::detect(&root, 4).unwrap();
        let config = Config::default();
        let windows = target::by_id("windows-x86_64").unwrap();
        let plan = build_plan(&root, &config, &report, &[windows]).unwrap();
        let readiness = &plan.targets[0].readiness;
        assert!(readiness.cross);
        match readiness.status {
            ReadinessStatus::Ready => {}
            ReadinessStatus::Blocked => {
                let reason = readiness.reason.as_deref().unwrap_or_default();
                assert!(
                    ["rust-src", "Zig", "llvm-dlltool", "cargo"]
                        .iter()
                        .any(|needle| reason.contains(needle)),
                    "blocked without an actionable reason: {reason}"
                );
            }
            ref other => panic!("unexpected cross readiness: {other:?}"),
        }
    }

    #[test]
    fn macos_target_reports_actionable_readiness() {
        let Some(host) = target::host() else {
            return;
        };
        if host.id == "macos-arm64" {
            return;
        }
        let root = rust_project("plan-macos");
        let report = detect::detect(&root, 4).unwrap();
        let config = Config::default();
        let macos = target::by_id("macos-arm64").unwrap();
        let plan = build_plan(&root, &config, &report, &[macos]).unwrap();
        let readiness = &plan.targets[0].readiness;
        assert!(readiness.cross);
        match readiness.status {
            ReadinessStatus::Ready => {}
            ReadinessStatus::Blocked => {
                let reason = readiness.reason.as_deref().unwrap_or_default();
                assert!(
                    ["rust-src", "Zig", "rcodesign", "cargo"]
                        .iter()
                        .any(|needle| reason.contains(needle)),
                    "blocked without an actionable reason: {reason}"
                );
            }
            ref other => panic!("unexpected macOS readiness: {other:?}"),
        }
    }

    #[test]
    fn cargo_manifest_scan_detects_pkg_config_deps() {
        assert!(cargo_manifest_needs_pkg_config(
            "[dependencies]\nglib-sys = \"0.18\"\n"
        ));
        assert!(cargo_manifest_needs_pkg_config(
            "[dependencies]\ntauri = { version = \"2\", features = [\"wry\"] }\n"
        ));
        assert!(!cargo_manifest_needs_pkg_config(
            "[package]\nname = \"demo\"\n[dependencies]\nserde = \"1\"\n"
        ));
    }

    #[test]
    fn pkg_config_probe_uses_sysroot_and_per_target_path() {
        let linux = target::by_id("linux-x86_64").unwrap();
        let none = |_: &str| None;
        assert!(!pkg_config_sysroot_ready(linux, none));

        let root = tempdir("pkgconfig-probe");
        let pc_dir = root.join("usr/lib/x86_64-unknown-linux-gnu/pkgconfig");
        fs::create_dir_all(&pc_dir).unwrap();
        fs::write(pc_dir.join("glib-2.0.pc"), "Name: glib-2.0\n").unwrap();
        let sysroot = root.to_string_lossy().to_string();
        let via_sysroot = |name: &str| match name {
            "PKG_CONFIG_SYSROOT_DIR" => Some(sysroot.clone()),
            _ => None,
        };
        assert!(pkg_config_sysroot_ready(linux, via_sysroot));

        let pc_path = pc_dir.to_string_lossy().to_string();
        let via_env = |name: &str| match name {
            "PKG_CONFIG_PATH_x86_64_unknown_linux_gnu" => Some(pc_path.clone()),
            _ => None,
        };
        assert!(pkg_config_sysroot_ready(linux, via_env));
    }

    #[test]
    fn linux_cross_with_pkg_config_deps_is_not_falsely_ready() {
        let Some(host) = target::host() else { return };
        if host.id == "linux-x86_64" {
            return;
        }
        let root = tempdir("plan-pkgconfig");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\nglib-sys = \"0.18\"\n",
        )
        .unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        let report = detect::detect(&root, 4).unwrap();
        let config = Config::default();
        let linux = target::by_id("linux-x86_64").unwrap();
        let plan = build_plan(&root, &config, &report, &[linux]).unwrap();
        let readiness = &plan.targets[0].readiness;
        match readiness.status {
            ReadinessStatus::Blocked => {
                let reason = readiness.reason.as_deref().unwrap_or_default();
                assert!(reason.contains("pkg-config"), "reason: {reason}");
            }
            ReadinessStatus::Ready => {
                // Only acceptable when a sysroot really is configured.
                assert!(pkg_config_sysroot_ready(linux, |name| std::env::var(name).ok()));
            }
            ref other => panic!("unexpected linux readiness: {other:?}"),
        }
    }

    #[test]
    fn wasi_without_installed_std_is_blocked_not_ready() {
        // Battle-test finding: plan said READY via build-std, but a
        // build-std sysroot has no crt1-command.o/libc.a so the link
        // always failed in rust-lld.
        if crate::toolchain::rust_std_installed("wasm32-wasip1") {
            return;
        }
        if !crate::toolchain::check_tool("cargo", None, None).available {
            return;
        }
        let wasi = target::by_id("wasm32-wasi").unwrap();
        if target::host().map(|host| host.id) == Some("wasm32-wasi") {
            return;
        }
        let readiness = target_readiness_for_project(wasi, "Cargo", false, Path::new("."));
        assert_eq!(readiness.status, ReadinessStatus::Blocked);
        let reason = readiness.reason.as_deref().unwrap_or_default();
        assert!(reason.contains("rustup target add"), "reason: {reason}");
    }

    #[test]
    fn android_cross_is_blocked_without_ndk() {
        let Some(host) = target::host() else { return };
        if host.os == "android" {
            return;
        }
        let android = target::by_id("android-arm64").unwrap();
        if crate::toolchain::android_ndk_lib_dir(android).is_some() {
            // An NDK is installed (e.g. GitHub macOS images ship one);
            // BLOCKED is only the no-NDK expectation.
            return;
        }
        let readiness = target_readiness_for_project(android, "Cargo", false, Path::new("."));
        if !crate::toolchain::check_tool("cargo", None, None).available
            || !crate::toolchain::check_tool("zig", None, None).available
        {
            return;
        }
        assert_eq!(readiness.status, ReadinessStatus::Blocked);
        let reason = readiness.reason.as_deref().unwrap_or_default();
        assert!(reason.contains("NDK"), "reason: {reason}");
    }

    #[test]
    fn windows_binutils_requirement_accepts_zig_dlltool() {
        if crate::toolchain::rust_std_installed("aarch64-pc-windows-gnullvm") {
            return;
        }
        if !crate::toolchain::check_tool("zig", None, None).available
            || !crate::toolchain::check_tool("cargo", None, None).available
        {
            return;
        }
        let windows = target::by_id("windows-arm64").unwrap();
        let readiness = target_readiness_for_project(windows, "Cargo", false, Path::new("."));
        let reason = readiness.reason.as_deref().unwrap_or_default();
        assert!(!reason.contains("llvm-dlltool"), "reason: {reason}");
        assert_eq!(readiness.status, ReadinessStatus::Experimental);
    }
}
