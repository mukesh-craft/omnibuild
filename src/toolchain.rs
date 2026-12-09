use crate::target::TargetSpec;
use serde::Serialize;
use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Serialize)]
pub struct ToolCheck {
    pub tool: String,
    pub available: bool,
    pub path: Option<String>,
    pub hint: Option<String>,
}

pub fn check_tool(tool: &str, env_var: Option<&str>, hint: Option<&str>) -> ToolCheck {
    if let Some(var) = env_var
        && let Some(value) = env::var_os(var)
        && !value.is_empty()
        && Path::new(&value).exists()
    {
        return available(tool, PathBuf::from(&value));
    }

    match which::which(tool) {
        Ok(path) => available(tool, path),
        Err(_) => ToolCheck {
            tool: tool.to_string(),
            available: false,
            path: None,
            hint: hint.map(str::to_string),
        },
    }
}

fn available(tool: &str, path: PathBuf) -> ToolCheck {
    ToolCheck {
        tool: tool.to_string(),
        available: true,
        path: Some(path.display().to_string()),
        hint: None,
    }
}

/// Host-appropriate install hint for a tool, e.g. `brew install zig` on
/// macOS, `pkg install zig` on Termux/Android, and a package-manager
/// suggestion elsewhere. This replaces the old hard-coded Termux wording
/// that leaked into macOS/Linux output (issue #5).
pub fn install_hint(tool: &str) -> String {
    match std::env::consts::OS {
        "macos" => format!("brew install {}", brew_package(tool)),
        "android" => format!("pkg install {}", termux_package(tool)),
        "windows" => format!("install {tool} with winget: winget search {tool}"),
        _ => format!("install {tool} with your distro package manager"),
    }
}

fn brew_package(tool: &str) -> &str {
    match tool {
        "qemu-x86_64" => "qemu",
        other => other,
    }
}

fn termux_package(tool: &str) -> &str {
    match tool {
        "go" => "golang",
        "qemu-x86_64" => "qemu-user-x86-64",
        other => other,
    }
}

pub fn rust_sysroot() -> Option<String> {
    let output = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

pub fn rust_std_installed(triple: &str) -> bool {
    let Some(sysroot) = rust_sysroot() else {
        return false;
    };
    let lib = Path::new(&sysroot)
        .join("lib/rustlib")
        .join(triple)
        .join("lib");
    let Ok(entries) = std::fs::read_dir(lib) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with("libstd-") && name.ends_with(".rlib")
    })
}

pub fn rust_src_installed() -> bool {
    rust_sysroot()
        .map(|sysroot| {
            Path::new(&sysroot)
                .join("lib/rustlib/src/rust/library/std")
                .is_dir()
        })
        .unwrap_or(false)
}

pub fn version_of(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
}

/// Android API level encoded in a target's LLVM triple
/// (`aarch64-unknown-linux-android24` → 24); defaults to 24.
pub fn android_api_level(spec: &TargetSpec) -> u32 {
    let triple = spec.llvm_triple;
    if let Some(pos) = triple.rfind("android") {
        let rest = &triple[pos + "android".len()..];
        let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if let Ok(api) = digits.parse() {
            return api;
        }
    }
    24
}

pub fn android_triple_prefix(arch: &str) -> Option<&'static str> {
    match arch {
        "aarch64" => Some("aarch64-linux-android"),
        "arm" | "armv7" => Some("arm-linux-androideabi"),
        "x86_64" => Some("x86_64-linux-android"),
        "x86" => Some("i686-linux-android"),
        _ => None,
    }
}

/// Sysroot directories under an NDK root: the `prebuilt/<hosttag>`
/// sysroots, `<root>/sysroot`, and the root itself (already a sysroot).
fn android_sysroots(root: &Path) -> Vec<PathBuf> {
    let mut sysroots = Vec::new();
    let prebuilt = root.join("toolchains/llvm/prebuilt");
    if let Ok(entries) = std::fs::read_dir(&prebuilt) {
        for entry in entries.flatten() {
            sysroots.push(entry.path().join("sysroot"));
        }
    }
    sysroots.push(root.join("sysroot"));
    sysroots.push(root.to_path_buf());
    sysroots
}

/// Find the NDK stub-library directory for `prefix`+`api` under any of
/// `roots` (each root is an NDK installation dir, an SDK `ndk/<ver>`
/// dir, or a sysroot). A directory counts when it contains the bionic
/// stub `libc.so` or `libdl.so`.
fn android_ndk_lib_dir_from_roots(roots: &[PathBuf], prefix: &str, api: u32) -> Option<PathBuf> {
    for root in roots {
        for sysroot in android_sysroots(root) {
            let base = sysroot.join("usr/lib").join(prefix);
            for candidate in [base.join(api.to_string()), base] {
                if candidate.join("libc.so").is_file() || candidate.join("libdl.so").is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn expand_version_dirs(base: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = match std::fs::read_dir(base) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect(),
        Err(_) => Vec::new(),
    };
    dirs.sort();
    dirs.reverse(); // newest version first
    dirs
}

/// Candidate NDK roots from the environment (ANDROID_NDK_HOME etc., SDK
/// `ndk/<version>` dirs) and the conventional per-OS SDK locations.
pub fn android_ndk_roots() -> Vec<PathBuf> {
    fn push_env(roots: &mut Vec<PathBuf>, var: &str) {
        if let Some(value) = env::var_os(var).filter(|value| !value.is_empty()) {
            roots.push(PathBuf::from(value));
        }
    }
    let mut roots = Vec::new();
    for var in ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"] {
        push_env(&mut roots, var);
    }
    for var in ["ANDROID_SDK_ROOT", "ANDROID_HOME"] {
        if let Some(value) = env::var_os(var).filter(|value| !value.is_empty()) {
            let sdk = PathBuf::from(value);
            roots.extend(expand_version_dirs(&sdk.join("ndk")));
            roots.push(sdk.join("ndk"));
        }
    }
    if let Some(home) = env::var_os("HOME") {
        let home = PathBuf::from(home);
        for rel in [
            "Library/Android/sdk/ndk",
            "Android/Sdk/ndk",
            "Android/sdk/ndk",
        ] {
            roots.extend(expand_version_dirs(&home.join(rel)));
        }
    }
    roots
}

/// The NDK stub-lib directory for a target, e.g.
/// `<ndk>/toolchains/llvm/prebuilt/darwin-x86_64/sysroot/usr/lib/aarch64-linux-android/24`.
pub fn android_ndk_lib_dir(spec: &TargetSpec) -> Option<PathBuf> {
    let prefix = android_triple_prefix(spec.arch)?;
    android_ndk_lib_dir_from_roots(&android_ndk_roots(), prefix, android_api_level(spec))
}

/// The NDK's per-API clang driver for a target
/// (`aarch64-linux-android24-clang`), when an NDK sysroot is present.
pub fn android_ndk_clang(spec: &TargetSpec, cxx: bool) -> Option<PathBuf> {
    android_ndk_lib_dir(spec)?;
    let prefix = android_triple_prefix(spec.arch)?;
    let api = android_api_level(spec);
    let binary = format!("{prefix}{api}-clang{}", if cxx { "++" } else { "" });
    for root in android_ndk_roots() {
        let prebuilt = root.join("toolchains/llvm/prebuilt");
        let Ok(entries) = std::fs::read_dir(&prebuilt) else {
            continue;
        };
        // On Windows the extensionless per-API clang is a shell script
        // (rustc cannot spawn it: os error 193); the .cmd wrapper is the
        // real entry point there. Prefer it on Windows hosts.
        let suffixes: &[&str] = if cfg!(windows) {
            &[".cmd", ".exe", ""]
        } else {
            &["", ".exe"]
        };
        for entry in entries.flatten() {
            for suffix in suffixes {
                let candidate = entry.path().join("bin").join(format!("{binary}{suffix}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod android_tests {
    use super::*;

    #[test]
    fn finds_ndk_lib_dir_in_prebuilt_sysroot() {
        let base = std::env::temp_dir().join(format!("omnibuild-ndk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join(
            "toolchains/llvm/prebuilt/darwin-x86_64/sysroot/usr/lib/aarch64-linux-android/24",
        );
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("libc.so"), b"stub").unwrap();
        let found = android_ndk_lib_dir_from_roots(
            std::slice::from_ref(&base),
            "aarch64-linux-android",
            24,
        );
        assert_eq!(found, Some(lib));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn finds_ndk_lib_dir_without_api_subdir() {
        let base = std::env::temp_dir().join(format!("omnibuild-ndk2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("sysroot/usr/lib/arm-linux-androideabi");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join("libdl.so"), b"stub").unwrap();
        let found = android_ndk_lib_dir_from_roots(
            std::slice::from_ref(&base),
            "arm-linux-androideabi",
            24,
        );
        assert_eq!(found, Some(lib));
        let _ = std::fs::remove_dir_all(&base);
    }
}
/// An LLVM-MinGW installation (clang/lld targeting Windows with the
/// ucrt runtime), as needed by Rust's `*-pc-windows-gnullvm` targets.
#[derive(Debug, Clone)]
pub struct LlvmMingw {
    pub root: PathBuf,
    pub clang: PathBuf,
    pub clang_cxx: PathBuf,
}

pub fn windows_triple_prefix(arch: &str) -> Option<&'static str> {
    match arch {
        "aarch64" => Some("aarch64-w64-mingw32"),
        "x86_64" => Some("x86_64-w64-mingw32"),
        "i386" | "i686" => Some("i386-w64-mingw32"),
        _ => None,
    }
}

/// Locate LLVM-MinGW for `arch`: `$LLVM_MINGW_DIR/bin/<prefix>-clang`
/// first, then `<prefix>-clang` on PATH.
pub fn find_llvm_mingw(arch: &str) -> Option<LlvmMingw> {
    let prefix = windows_triple_prefix(arch)?;
    let clang_name = format!("{prefix}-clang");
    let mut clang: Option<PathBuf> = None;
    if let Some(dir) = env::var_os("LLVM_MINGW_DIR").filter(|value| !value.is_empty()) {
        let suffixes: &[&str] = if cfg!(windows) {
            &[".exe", "", ".cmd"]
        } else {
            &[""]
        };
        for suffix in suffixes {
            let candidate = Path::new(&dir)
                .join("bin")
                .join(format!("{clang_name}{suffix}"));
            if candidate.is_file() {
                clang = Some(candidate);
                break;
            }
        }
    }
    if clang.is_none() {
        clang = check_tool(&clang_name, None, None).path.map(PathBuf::from);
    }
    let clang = clang?;
    // Do NOT canonicalize: `<prefix>-clang` is a symlink to
    // clang-target-wrapper.sh, which derives its --target from the
    // basename it was invoked as. Resolving the symlink would make it
    // default to x86_64-w64-mingw32.
    let root = clang.parent()?.parent()?.to_path_buf();
    let clang_cxx = clang.with_file_name(format!("{prefix}-clang++"));
    Some(LlvmMingw {
        root,
        clang: clang.clone(),
        clang_cxx: if clang_cxx.is_file() {
            clang_cxx
        } else {
            clang
        },
    })
}

#[cfg(test)]
mod llvm_mingw_tests {
    use super::*;

    #[test]
    fn finds_llvm_mingw_from_env_dir() {
        let base = std::env::temp_dir().join(format!("omnibuild-llvmmingw-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["aarch64-w64-mingw32-clang", "aarch64-w64-mingw32-clang++"] {
            std::fs::write(bin.join(name), b"#!").unwrap();
        }
        // SAFETY: this test binary is otherwise single-threaded about
        // env access; no other test reads LLVM_MINGW_DIR.
        unsafe {
            std::env::set_var("LLVM_MINGW_DIR", &base);
        }
        let found = find_llvm_mingw("aarch64");
        unsafe {
            std::env::remove_var("LLVM_MINGW_DIR");
        }
        let found = found.expect("llvm-mingw found");
        assert!(found.clang.ends_with("aarch64-w64-mingw32-clang"));
        assert!(
            found
                .root
                .ends_with(format!("omnibuild-llvmmingw-{}", std::process::id()))
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_hint_matches_host_os() {
        let hint = install_hint("zig");
        match std::env::consts::OS {
            "macos" => assert_eq!(hint, "brew install zig"),
            "android" => assert_eq!(hint, "pkg install zig"),
            "windows" => assert!(hint.contains("winget"), "{hint}"),
            _ => assert!(hint.contains("package manager"), "{hint}"),
        }
        let qemu = install_hint("qemu-x86_64");
        match std::env::consts::OS {
            "macos" => assert_eq!(qemu, "brew install qemu"),
            "android" => assert_eq!(qemu, "pkg install qemu-user-x86-64"),
            _ => {}
        }
    }
}
