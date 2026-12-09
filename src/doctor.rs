use crate::{target, toolchain};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub host: Option<String>,
    pub host_llvm_triple: Option<String>,
    pub rust_sysroot: Option<String>,
    pub tools: Vec<toolchain::ToolCheck>,
    pub notes: Vec<String>,
}

pub fn run() -> DoctorReport {
    let host = target::host();
    // Hints are host-appropriate: `brew install zig` on macOS, `pkg install
    // zig` on Termux, package-manager wording elsewhere (issue #5).
    let checks: Vec<(&str, Option<&str>, Option<String>)> = vec![
        ("rustc", None, None),
        ("cargo", None, None),
        ("clang", None, None),
        ("clang++", None, None),
        ("cmake", None, Some(toolchain::install_hint("cmake"))),
        ("ninja", None, Some(toolchain::install_hint("ninja"))),
        ("make", None, None),
        ("zig", None, Some(toolchain::install_hint("zig"))),
        (
            "flintc",
            Some("FLINTC"),
            Some("set FLINTC or add flintc to PATH".to_string()),
        ),
        (
            "qemu-x86_64",
            None,
            Some(toolchain::install_hint("qemu-x86_64")),
        ),
        ("wasmtime", None, Some(toolchain::install_hint("wasmtime"))),
        (
            "rcodesign",
            None,
            Some("cargo install apple-codesign --locked".to_string()),
        ),
        ("codesign", None, None),
        ("tar", None, Some(toolchain::install_hint("tar"))),
        ("zip", None, Some(toolchain::install_hint("zip"))),
        ("ld.lld", None, None),
        ("wasm-ld", None, None),
        ("go", None, Some(toolchain::install_hint("go"))),
        ("node", None, None),
        ("git", None, None),
    ];

    let tools: Vec<toolchain::ToolCheck> = checks
        .iter()
        .map(|(tool, env_var, hint)| toolchain::check_tool(tool, *env_var, hint.as_deref()))
        .collect();

    let mut notes = Vec::new();
    if host.is_none() {
        notes.push(
            "host triple is not in the target registry; pass --target explicitly".to_string(),
        );
    }
    if std::env::var_os("TMPDIR").is_none() && !Path::new("/tmp").is_dir() {
        notes.push(
            "TMPDIR is unset and /tmp does not exist; use an explicit writable temp directory"
                .to_string(),
        );
    }
    if toolchain::rust_sysroot().is_none() {
        notes.push("rustc --print sysroot failed; Rust target checks are unavailable".to_string());
    }
    let has_tool = |name: &str| tools.iter().any(|tool| tool.tool == name && tool.available);
    let is_termux = host.map(|host| host.os == "android").unwrap_or(false);
    if is_termux && has_tool("zig") && has_tool("qemu-x86_64") {
        notes.push(
            "Zig glibc dynamic binaries do not run under Termux qemu-x86_64; use \
             `linux-x86_64-musl` for executed cross-target verification"
                .to_string(),
        );
    }

    DoctorReport {
        host: host.map(|target| target.id.to_string()),
        host_llvm_triple: host.map(|target| target.llvm_triple.to_string()),
        rust_sysroot: toolchain::rust_sysroot(),
        tools,
        notes,
    }
}
