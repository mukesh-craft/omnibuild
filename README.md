# OmniBuild

**A local-first build orchestrator that refuses to confuse “compiled” with “works”.**

OmniBuild detects a project, plans a build for a target, invokes the right toolchain,
inspects the result, executes it when a trustworthy runtime exists, runs the project's
own test suite on request, and writes manifests, hashes, cache entries and release
archives. It is built for the awkward space between Cargo, CMake, Zig, qemu and a machine
that cannot natively run every target it builds for.

[![Release](https://img.shields.io/github/v/release/mukesh-craft/omnibuild?label=release)](https://github.com/mukesh-craft/omnibuild/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/mukesh-craft/omnibuild/total)](https://github.com/mukesh-craft/omnibuild/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/mukesh-craft/omnibuild/ci.yml?label=CI)](https://github.com/mukesh-craft/omnibuild/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-OmniBuild%201.0%20%7C%20GPL--2.0--only-blue)](LICENSE)
[![Landing page](https://img.shields.io/badge/landing%20page-mukesh--craft.github.io-ff4d24)](https://mukesh-craft.github.io/omnibuild/)

> **Status: experimental 0.1.2.** OmniBuild is a working proof of concept, not
> production build infrastructure. The verified target matrix is deliberately small,
> the CLI may change, and every claim below is scoped to what has actually been run.
> Prebuilt Linux, Windows, Android and macOS archives are attached to the
> [v0.1.2 release](https://github.com/mukesh-craft/omnibuild/releases/tag/v0.1.2)
> with `SHA256SUMS`. The Windows and macOS archives have been executed on native CI
> runners. An unsigned APT repository for Debian/Ubuntu is live at
> [mukesh-craft.github.io/omnibuild](https://mukesh-craft.github.io/omnibuild/);
> Termux, Homebrew, winget, Scoop and Chocolatey recipes are in the tree and
> install-tested in CI, but their public registries are not published yet.

## See it in 30 seconds

An illustrative session (this is the same flow the [landing page](https://mukesh-craft.github.io/omnibuild/)
demonstrates interactively, including a live WebAssembly module running in your browser):

```bash
$ omnibuild doctor                  # what tools does this host have?
$ omnibuild detect --path .         # what projects live here?
$ omnibuild plan --path . --target windows-x86_64
windows-x86_64  READY               # honest readiness, with remedies if not
$ omnibuild release --path . --target windows-x86_64
windows-x86_64  SUCCESS  inspected  # built + inspected here; executed on Windows CI
$ omnibuild package --path . --project-tests
macos-arm64     SUCCESS  tested     # built + inspected + executed + its own tests passed
```

Every one of those runs leaves auditable evidence on disk — JSON manifests with the exact
commands, toolchain versions, logs, SHA-256 hashes and the verification level each target
actually earned. That evidence, not the compiler's exit code, is the product.

## The evidence ladder

A compiler exiting `0` proves exactly one thing: a compiler exited `0`. OmniBuild records
where each target got on a four-rung ladder, and never promotes a rung it didn't earn:

| Level | Meaning | What it proves | What it does **not** prove |
|---|---|---|---|
| `built` | A build command produced a file, but inspection did not pass. | Something was emitted. | That it is the right format, the right architecture, or runnable. |
| `inspected` | Format, architecture and executable kind match the target; SHA-256 recorded. | The artifact is structurally what it claims to be. | That it runs anywhere. |
| `executed` | The artifact was actually run successfully (native, qemu for musl, wasmtime for WASI). | It works on a real runtime. | That the project's own tests pass. |
| `tested` | The project's own test suite ran and passed after the build (`--project-tests`). | Build + inspect + run + tests, all green. | Anything about targets or platforms not in the run. |

Three consequences follow from taking the ladder seriously:

- **A failed smoke-run still keeps the verified artifact.** Inspection results, hashes and
  the failed run record all land in the manifest at level `inspected` — evidence is never
  thrown away to make a summary look cleaner.
- **`plan` says BLOCKED when a target would fail.** Missing sysroot, NDK, Rust std or
  linker? You get the remedy up front instead of a false `READY` and a dead build
  twenty minutes later.
- **Headless GUI apps stay honest.** `--no-run` inspects without executing, and the level
  stays `inspected` — never dressed up as `executed`.

## Contents

- [At a glance](#at-a-glance)
- [Highlights](#highlights)
- [Why this project exists](#why-this-project-exists)
- [Where OmniBuild is used](#where-omnibuild-is-used)
- [What it can really do](#what-it-can-really-do)
- [What OmniBuild is not](#what-omnibuild-is-not)
- [Quick start](#quick-start)
- [Commands](#commands)
- [How a run works](#how-a-run-works)
- [Architecture and internals](#architecture-and-internals)
- [A manifest, explained](#a-manifest-explained)
- [Output layout](#output-layout)
- [Configuration](#configuration)
- [Installation requirements](#installation-requirements)
- [CI and verification](#ci-and-verification)
- [Repository layout](#repository-layout)
- [Development](#development)
- [FAQ](#faq)
- [Known limitations](#known-limitations)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

## At a glance

| Question | Answer |
|---|---|
| What is it? | A local-first command-line build orchestrator and artifact verifier: one static binary, no daemon, no account, no hosted service. |
| What problem does it solve? | It records whether a target was built, inspected, executed or tested — instead of treating “the compiler exited 0” as proof anything works. |
| Who is it for? | Developers working on Android/Termux, maintainers shipping native artifacts, release engineers, CI authors, and people learning how cross-compilation fits together. |
| What does it build today? | Cargo, CMake and Flint projects (binaries, including cross-compilation), plus Go, SwiftPM, .NET, Maven, Gradle, npm and Python projects whose artifacts and test suites it builds, inspects and records. |
| Where does it run? | Linux x86-64/aarch64, Android aarch64 (native or NDK cross), macOS ARM64/x86-64, Windows x86-64 and ARM64 (LLVM-MinGW). The primary development host is Termux on Android aarch64. |
| What does it produce? | Verified artifacts, per-target logs and JSON manifests, release manifests, content-addressed cache entries, `.tar.gz`/`.zip` release archives with checksums, `.deb` packages and a live APT repository. |
| How does it verify? | Binary format, architecture and executable kind; optional smoke execution; optional project test suites; SHA-256 hashes; exact command records and toolchain versions. |
| What is the status? | Experimental 0.1.2 proof of concept. The verified matrix is intentionally narrow and the CLI may change. |
| How is it licensed? | Source-available under the OmniBuild License 1.0, with a separate GPLv2 alternative. See [License](#license). |

## Highlights

- **Evidence, not exit codes.** Every target ends as `built`, `inspected`, `executed` or
  `tested` — with JSON manifests recording the exact commands, toolchain versions, logs
  and SHA-256 hashes. A failed smoke-run still keeps the verified artifact in the manifest.
- **Cross-compilation that handles the messy parts.** cc-rs `CC/CXX/AR` exports, Windows
  `.def` translation + versioned-library resolution + `libsynchronization.a` synthesis +
  windres shim, Android NDK sysroots, LLVM-MinGW for Windows ARM64 — the places
  cross-builds usually die are handled, and `plan` tells you up front when they can't be.
- **Real test-suite execution.** `--project-tests` runs `cargo test`, `ctest`, `go test`,
  `mvn/gradle test`, `npm test`, `swift test`, `dotnet test` or pytest/unittest after the
  build; passing suites upgrade the level to `tested`, failing suites fail the target with
  the artifact kept as evidence.
- **Honest planning.** `plan` reports `BLOCKED`/`EXPERIMENTAL` with the actual remedy
  (missing sysroot, NDK, std, linker) instead of a false `READY`.
- **Local-first, single binary.** No daemon, account or hosted service: detection,
  planning, building, verification, caching and packaging on your machine, with plain JSON
  manifests you can audit later.
- **Release-ready output.** Verified artifacts plus flat `.tar.gz`/`.zip` archives with
  checksums, `.deb` packages, a Chocolatey package and a live APT repository.

## Why this project exists

Cross-building usually starts as a shell script. Then the script grows target branches,
environment overrides, special cases, and a collection of “it built” claims that nobody
can reproduce later. The important question gets lost:

**Did this target build — and did the binary actually run?**

OmniBuild started while building [Flint](https://github.com/mukesh-craft/Flint) on
Termux/Android. The device is aarch64 Android, but the interesting targets are Linux,
Windows, macOS and WASM experiments. Each existing tool answered part of the problem:

- Cargo, CMake and Flint know how to compile their own projects.
- Zig can cross-compile C/C++ and link almost anything.
- qemu can run some x86-64 binaries; wasmtime runs WASI.
- Shell scripts can glue them together, but they rarely record what happened.

OmniBuild is the glue **and** the audit trail. It does not replace the build systems; it
selects them, runs them without a shell, verifies the output, and records the difference
between **built**, **inspected**, **executed** and **tested**.

This project exists because a build result should be evidence, not an assumption.

## Where OmniBuild is used

OmniBuild is most useful where the build host is not the target device, and where a
successful compiler exit code is not enough evidence. Its current concrete uses are:

- **Flint development and release work.** Flint is the first real project OmniBuild was
  built around. OmniBuild cross-builds Flint projects for Linux, Windows, macOS and WASI,
  links the Flint C runtime with Zig, and records which targets actually ran.
- **Termux/Android as a build workstation.** The primary development host is an Android
  aarch64 phone or tablet. OmniBuild builds Android artifacts natively, cross-builds
  Linux and desktop artifacts, and uses qemu or wasmtime only where execution is
  trustworthy.
- **Release gates for self-hosted binaries.** The project self-hosts (`omnibuild package`
  on this repo, verified locally), builds release archives from the tag with the
  `release-assets` workflow, and executes the macOS and Windows archives on native CI
  runners before publishing them.
- **CI artifact audits.** On a normal CI runner, OmniBuild produces a machine-readable
  record of the exact commands, toolchain versions, artifact hashes, cache keys and
  verification level for every target.
- **Cross-compilation education and debugging.** `plan` explains why a target is ready,
  blocked or experimental before you spend time on a build. `doctor` and the per-target
  logs make missing tools and linker failures visible.
- **Local-first packaging.** Release archives and checksums without uploading source
  code to a hosted build service.

Typical users are maintainers who need reproducible native release artifacts, developers
who work on Android/Termux, CI engineers who want explicit execution evidence, and people
who want to understand the moving parts behind cross-compilation.

OmniBuild is not a hosted build farm, a sandbox for untrusted code, a general-purpose
package manager, or a replacement for Cargo, CMake, Flint, Zig or a project's own test
framework. Those boundaries are deliberate.

### Design principles

1. **Evidence over claims.** A target is not “working” because a compile command returned
   zero. It has to pass inspection, and it is only “executed” if it actually ran.
2. **Orchestrate, do not replace.** Cargo, CMake, Flint, Zig, qemu and wasmtime remain
   responsible for their own jobs.
3. **Target-first planning.** The target registry is explicit. Readiness, triples, binary
   formats and missing tools are reported before a build starts.
4. **No hidden shell.** Commands are spawned directly with explicit arguments, working
   directories, environment variables, timeouts and log files.
5. **Local-first and inspectable.** The cache is local, manifests are plain JSON, and the
   command history is preserved on disk.
6. **Honest limits.** Unsupported, experimental and inspect-only targets are labelled as
   such rather than silently promoted.

## What it can really do

These are the capabilities implemented and exercised in this repository. Nothing below is
a promise about an untested platform.

| Capability | What actually works |
|---|---|
| Project detection | Cargo, CMake, Flint, Go, SwiftPM, .NET, Maven, Gradle, npm and Python markers, including monorepo scans. Detection skips build/cache directories and respects `.gitignore`, so staged runtimes and build output are not reported as phantom projects. |
| Build planning | Target readiness, native vs cross reporting, host-appropriate missing-tool hints (`brew install …` on macOS, `pkg install …` on Termux), per-target triples, and a `--all` view. For Linux cross targets, projects with pkg-config-driven native deps (glib/GTK/WebKit via `*-sys` crates) are only READY when a cross pkg-config sysroot is configured (`PKG_CONFIG_SYSROOT_DIR` or `PKG_CONFIG_PATH_<target>` containing `glib-2.0.pc`); otherwise plan reports BLOCKED with the missing sysroot. |
| Native builds | Cargo, CMake, Flint, Go, Swift, .NET, Maven, Gradle, npm and Python projects on the host target. Maven/Gradle produce jar archives, npm produces an `npm pack` tarball and Python a `pip wheel` wheel: archives are inspected and checksummed, never smoke-executed. |
| Cargo cross-builds | Linux x86-64 gnu/musl, Linux aarch64, Linux riscv64, Windows x86-64, macOS ARM64 and WASI (`wasm32-wasi`). Uses the installed target std or falls back to `-Z build-std` with `rust-src`; Zig handles linking, and cross builds export per-target `CC_<target>`/`CXX_<target>`/`AR_<target>` (plus `TARGET_CC`/`TARGET_CXX`/`TARGET_AR`) pointing at zig `cc`/`c++`/`ar` wrappers that drop cc-rs's rustc-triple `--target`/`-arch` arguments so C dependencies cross-compile; `rcodesign` ad-hoc signs Mach-O artifacts. Android aarch64 cross-builds work when an NDK sysroot is detected (`ANDROID_NDK_HOME` or `$ANDROID_SDK_ROOT/ndk/<version>`), linking through the NDK clang driver or zig with the NDK stub dir. Windows ARM64 (gnullvm) works when LLVM-MinGW is installed (`$LLVM_MINGW_DIR` or `<prefix>-clang` on PATH), linking through its prefixed clang. |
| CMake cross-builds | Linux x86-64 gnu/musl, Linux aarch64, Windows x86-64, Linux riscv64 and WASI (`wasm32-wasi`) through Zig compiler/archiver wrappers and a generated CMake toolchain file. |
| Flint cross-builds | Linux x86-64/aarch64/riscv64, Windows x86-64 and macOS ARM64 through `flintc` plus Zig-compiled Flint runtime sources. Windows/macOS/RISC-V use emitted LLVM IR with a small entry wrapper; RISC-V IR is retargeted to Zig's hard-float `lp64d` ABI. macOS artifacts are ad-hoc signed. Flint WASI uses LLVM IR plus a small POSIX shim and Zig's WASI libc. |
| Artifact inspection | Verified for ELF, PE/COFF, WebAssembly and Mach-O: format, architecture, executable kind, size and SHA-256. macOS artifacts are ad-hoc signed so they can run on a Mac. |
| Runtime smoke test | Runs native artifacts directly, `linux-x86_64-musl` through `qemu-x86_64`, and WASI artifacts through `wasmtime`. A non-running artifact is never reported as `executed`. |
| Project test suites | `--project-tests` (or `verification.run_project_tests: true`) runs the project's own suite after a successful build+inspect — `cargo test`, `ctest`, `go test`, `mvn test`, `gradle test`, `npm test`, `swift test`, `dotnet test`, pytest/unittest. Passing suites upgrade the level to `tested`; failing suites fail the target with the artifact kept in the manifest. Cross test runs happen only where a runner exists (Cargo musl/qemu and WASI/wasmtime). |
| Local cache | Implemented and tested: content-addressed cache of successful final artifacts. Cache hits restore, re-hash, re-verify and, when execution is enabled, re-run the artifact with zero build commands. |
| Packaging | Implemented and tested: per-target `.tar.gz` and `.zip` archives with the artifact, target manifest, release manifest and `SHA256SUMS`; plus a package manifest and top-level checksums. |
| Machine-readable output | Text, JSON and YAML output for every inspection and build command. |
| Reproducibility records | Source path and Git state, toolchain versions, exact commands, logs, artifact hashes, cache keys and verification levels in manifests. |

### Adapters at a glance

| Adapter | Recognises | Produces | Smoke-executes? |
|---|---|---|---|
| Cargo | `Cargo.toml` | Native binary (ELF/PE/Mach-O/WASM) | When a runtime exists for the target |
| CMake | `CMakeLists.txt` | Native binary via Zig toolchain wrappers | When a runtime exists |
| Flint | Flint project markers | Native binary via `flintc` + Zig runtime | When a runtime exists |
| Go | `go.mod` | Native binary (`GOOS`/`GOARCH` cross) | When a runtime exists |
| SwiftPM | `Package.swift` | Native binary (macOS/Linux) | Natively |
| .NET | `*.csproj` / `*.sln` | Self-contained single-file app | Yes (the copied artifact runs standalone) |
| Maven | `pom.xml` | jar archive | No — inspected + hashed (archives are never executed) |
| Gradle | `build.gradle` | jar archive | No — inspected + hashed |
| npm | `package.json` | `npm pack` tarball | No — inspected + hashed |
| Python | `pyproject.toml` / `setup.py` | `pip wheel` wheel | No — inspected + hashed |

### Verified target matrix

These results were produced on Termux aarch64 with CMake 4.4.5, Zig 0.17.0,
qemu-x86_64 11.1.3, wasmtime 50.0.1, Rust 1.99.1 (including `rust-src` and the
`wasm32-wasip1` std), Flint 0.0.23 and rcodesign 0.29.0. macOS and Windows archive
execution was additionally checked on GitHub Actions. 0.1.2 additions verified on
macOS ARM64 in Dec 2026 (Zig 0.17.1, Android NDK r27c, LLVM-MinGW 20261202):
windows-arm64 and macOS x86_64 Cargo cross-builds, and Android cross-builds with
an NDK — all inspected as PE/ELF with the correct architecture. They are
environment-specific, not universal support claims.

| Target | Tier | Builders verified | Best verified result |
|---|---|---|---|
| `android-arm64` | 1 | Cargo, CMake, Flint | Executed natively |
| `linux-x86_64-musl` | 1 | Cargo, CMake, Flint | Executed through qemu |
| `linux-x86_64` | 1 | Cargo, CMake, Flint | Inspected; glibc binary does not execute under Termux qemu |
| `linux-aarch64` | 1 | Cargo, CMake, Flint | Inspected |
| `windows-x86_64` | 2 | Cargo, CMake, Flint | Cargo/CMake executed on GitHub Actions Windows x64; Flint cross-built, Windows Flint execution pending; inspect-only on Termux |
| `linux-riscv64` | 3 | Cargo, CMake, Flint | Inspected; Flint uses the `lp64d` ABI; experimental target |
| `wasm32-wasi` | 3 | Cargo, CMake, Flint | Executed with wasmtime |
| `macos-arm64` | 2 | Cargo, Flint | Cargo cross-built, ad-hoc signed and executed on GitHub Actions macOS arm64; Flint cross-built and signed, execution pending |
| `macos-x86_64` | 3 | Cargo | Cross-built and inspected (Mach-O x86_64) |
| `windows-arm64` | 3 | Cargo (LLVM-MinGW) | Cross-built and inspected (PE/aarch64); Experimental without LLVM-MinGW |
| `android-arm64` (cross) | 1 | Cargo (NDK) | Cross-built with an NDK sysroot and inspected (ELF/aarch64) |

How the cross-builds in this table actually happen:

- **Cargo** uses the installed target `std` when present; otherwise OmniBuild builds
  `std` from `rust-src` (`RUSTC_BOOTSTRAP=1`, `-Z build-std=std,panic_abort`), and links
  through Zig. Windows build-std additionally needs `llvm-dlltool` and `llvm-ar`.
- **CMake** goes through Zig compiler/archiver wrappers and a generated toolchain file.
- **Flint** uses `flintc` for the target object/IR and Zig for the C runtime and link.
  Windows emits LLVM IR and links a MinGW PE; macOS emits LLVM IR, links a Mach-O and
  ad-hoc signs it. RISC-V Flint re-emits LLVM IR, retargets the module to Zig's
  `riscv64-linux-gnu` triple and compiles it as hard-float `lp64d`, avoiding the
  soft-float objects that `flintc` emits directly. Android Flint builds run natively on
  the Android host.
- **macOS** builds use Zig for linking and `rcodesign`
  (`cargo install apple-codesign --locked`) for ad-hoc signing.
- `--all` means every supported registry entry, including experimental ones; it does not
  mean every entry can execute. Flint WASI works for the verified fixture and runtime,
  with the limitations listed under [Known limitations](#known-limitations).
## What OmniBuild is not

Being explicit here is more useful than a longer feature list.

- **Not a replacement build system.** It does not replace Cargo, CMake, Flint, Zig or
  Cross; it selects, invokes and records them. Your build files stay yours.
- **Not a compiler.** Ten adapters exist (Cargo, CMake, Flint, Go, SwiftPM, .NET, Maven,
  Gradle, npm, Python), but the compiling is always done by the project's own toolchain.
- **Not a test framework.** With `--project-tests` it runs your existing suite (cargo
  test, ctest, go test, …) and records the result; it does not write or replace tests.
  Without that flag, `verification.run_tests` is only an artifact smoke test.
- **Not a sandbox.** Build scripts run with your permissions. See
  [Security and trust model](#security-and-trust-model) — do not point it at untrusted
  repositories without an external sandbox.
- **Not a remote build service.** No hosted workers, remote scheduling, accounts, billing
  or dashboard. Some configuration fields for those ideas exist as placeholders.
- **Not production-ready.** 0.1.2 is an experimental proof of concept with a deliberately
  narrow verified matrix; the CLI may change. Use it to make build evidence explicit, not
  as the only gate for a production release.
- **Not every target.** Cargo cross-builds cover the registry entries in the matrix above,
  not the whole Rust target universe. Standard-library builds can take several minutes the
  first time.
- **Not a complete Flint WASI runtime.** Flint WASI compiles and runs the verified
  fixture. `flint_command`/`flint_command_output` return `ENOSYS`; signal, process-clock
  and pthread behavior is emulated or limited.
- **Not a source of platform overclaims.** Windows is inspect-only on Termux and executed
  on a Windows runner; macOS artifacts are ad-hoc signed (not notarized) and executed on a
  macOS runner; WASI is executed with wasmtime and reported as such.

## Quick start

### Install OmniBuild

From source (Rust 1.85 or newer — the crate uses edition 2024; tested with 1.99.1):

```bash
git clone https://github.com/mukesh-craft/omnibuild.git
cd omnibuild
cargo build --release
./target/release/omnibuild --help
# or: cargo install --path .
```

Debian/Ubuntu via the live (unsigned) APT repository:

```bash
echo "deb [trusted=yes] https://mukesh-craft.github.io/omnibuild/ stable main" \
  | sudo tee /etc/apt/sources.list.d/omnibuild.list
sudo apt update && sudo apt install omnibuild
```

Or download a prebuilt **v0.1.2** archive from the
[v0.1.2 release](https://github.com/mukesh-craft/omnibuild/releases/tag/v0.1.2) and check
`SHA256SUMS`:

- `omnibuild-0.1.2-linux-x86_64.tar.gz` · `omnibuild-0.1.2-linux-aarch64.tar.gz`
- `omnibuild-0.1.2-windows-x86_64.zip` · `omnibuild-0.1.2-windows-arm64.zip`
- `omnibuild-0.1.2-aarch64-apple-darwin.tar.gz` · `omnibuild-0.1.2-x86_64-apple-darwin.tar.gz`

The Windows archive was executed on GitHub Actions `windows-latest`; the macOS archive on
`macos-26-arm64`, and the `aarch64-apple-darwin` archive was also run on a native Apple
Silicon Mac (`--version`, `doctor` and `targets` all completed). The release binary is
ad-hoc signed (`codesign --verify ./omnibuild` if you want to check). On first launch
macOS may apply quarantine: after verifying `SHA256SUMS`, extract it and, if macOS blocks
it, remove the quarantine attribute:

```bash
xattr -d com.apple.quarantine ./omnibuild
./omnibuild --version && ./omnibuild doctor
```

There is no crates.io release yet. Termux verification remains inspect-only for Windows
and macOS targets.

### Your first build

```bash
cd /path/to/your/project

omnibuild init                                  # optional: write omnibuild.yaml defaults
omnibuild doctor                                # what tools does this host have?
omnibuild detect --path .                       # what projects live here?
omnibuild plan --path . --target android-arm64  # honest readiness, no building yet
omnibuild release --path . --target android-arm64
omnibuild release --path . --target wasm32-wasi # when WASI tools are installed
omnibuild package --path . --target android-arm64
```

Recipes for the situations that usually break naive scripts:

```bash
# Cross-build a Rust crate with C dependencies (cc-rs) for Windows:
omnibuild release --path . --target windows-x86_64

# GUI app in headless CI: inspect without smoke-running (level stays "inspected"):
omnibuild release --path . --no-run

# Android with an NDK installed (plan verifies the sysroot first):
export ANDROID_NDK_HOME=/path/to/android-ndk
omnibuild release --path . --target android-arm64

# Windows ARM64 with LLVM-MinGW installed:
export LLVM_MINGW_DIR=/path/to/llvm-mingw
omnibuild release --path . --target windows-arm64

# Run the project's own test suite after building (level becomes "tested"):
omnibuild package --path . --project-tests
```

Use a target that `plan` reports as `READY`. If no target is passed, OmniBuild uses the
host target. On Termux aarch64 that is `android-arm64`; on Linux x86-64 it is
`linux-x86_64`.

### Package-manager packaging

The APT repository is published (unsigned) on GitHub Pages — see above. The other
recipes are validated and install-tested in CI on native runners, but their public
registries are not published yet, so do not describe those channels as installable until
they are.

| Channel | In-tree package source | `v0.1.2` coverage | External step |
|---|---|---|---|
| Termux `pkg` | `packaging/termux/omnibuild/build.sh` | Android ARM64 | `termux-packages` PR or self-hosted repo |
| Debian/Ubuntu `apt` | `packaging/debian/`, `packaging/apt/` | `amd64` + `arm64`, live on GitHub Pages (unsigned) | Sign the repository (GPG secrets) |
| macOS Homebrew | `packaging/homebrew/omnibuild.rb` | macOS ARM64 and Intel | Publish a tap |
| Windows `winget` | `packaging/winget/manifests/` | Windows x64 and ARM64 | Submit to `microsoft/winget-pkgs` |
| Windows `scoop` | `packaging/scoop/omnibuild.json` | Windows x64 and ARM64 | Publish a bucket |
| Windows Chocolatey | `packaging/chocolatey/` | Windows x64 and ARM64 | `choco push` with an API key |

The in-tree files can be tested locally:

```bash
# Build and install a Debian package from the Linux archive.
packaging/debian/build-deb.sh dist/release/omnibuild-0.1.2-linux-x86_64.tar.gz \
  0.1.2 amd64 dist/packages
sudo apt install ./dist/packages/omnibuild_0.1.2_amd64.deb

# Install the Homebrew formula via a temporary local tap
# (current Homebrew no longer installs formulae by file path).
mkdir -p /tmp/homebrew-omnibuild/Formula
cp packaging/homebrew/omnibuild.rb /tmp/homebrew-omnibuild/Formula/
mkdir -p "$(brew --repository)/Library/Taps/mukesh-craft"
ln -sfn /tmp/homebrew-omnibuild "$(brew --repository)/Library/Taps/mukesh-craft/homebrew-omnibuild"
brew install mukesh-craft/omnibuild/omnibuild
```

The packaging CI job installs the synthetic `.deb` from a trusted local apt repository
and runs `omnibuild --version` plus `omnibuild doctor`. The manual packaging workflow
performs the same install-and-run check for the generated `.deb`, the local Homebrew
formula and the Chocolatey package on native runners.

See [`packaging/README.md`](packaging/README.md) for the exact `.deb`, apt repository,
Termux, winget, Scoop and Chocolatey publication steps. Current gaps: there is no
static-musl Linux archive (the `.deb` uses the glibc archive, matching Debian/Ubuntu)
and no prebuilt Android binary archive (the Termux recipe builds from the source
tarball). The APT repository is unsigned until GPG signing secrets are configured.

### Self-hosting and reproducible releases

OmniBuild builds itself. The v0.1.2 release archives were produced from the release tag
by `.github/workflows/release-assets.yml` running `omnibuild package` on this repository,
then executed on native CI runners where the platform allows it:

- `android-arm64` — native build on Termux;
- `linux-x86_64-musl` — Cargo cross-build with `-Z build-std` and Zig linking; executed
  under `qemu-x86_64`;
- `windows-x86_64` — Cargo cross-build with the Windows binutils wrappers; executed on
  GitHub Actions `windows-latest`;
- `macos-arm64` — Cargo cross-build through Zig, ad-hoc signed with `rcodesign`, and
  executed on GitHub Actions `macos-26-arm64`.

Two reproducibility details worth knowing:

- The Cargo adapter sets `SOURCE_DATE_EPOCH=0` for Windows targets (unless the caller
  already set it), so PE headers no longer embed a wall-clock timestamp; consecutive
  verification builds produce identical PE hashes.
- Hash differences across manual builds are usually explained by LTO settings and that
  timestamp — both are recorded in the manifest (`commands`, `toolchain`), which is the
  point: hashes are only meaningful alongside the exact invocation that produced them.

### Build for macOS from Termux

macOS builds use Zig for linking and `rcodesign` for ad-hoc signing:

```bash
cargo install apple-codesign --locked --no-default-features
omnibuild release --path . --target macos-arm64
./scripts/run-macos.sh ./dist/<project>/macos-arm64/<artifact> --version
```

Run `scripts/run-macos.sh` on the Mac. It removes the quarantine attribute, applies an
ad-hoc signature if needed, and executes the artifact. The macOS CI job runs the same
script against a native build, and the cross-built macOS archive was verified and
executed on GitHub Actions `macos-26-arm64` with `codesign --verify` passing.

## Commands

| Command | What it does today |
|---|---|
| `omnibuild init` | Writes an `omnibuild.yaml` with defaults. `--force` overwrites it. |
| `omnibuild detect` | Scans a directory and reports detected projects and marker evidence. |
| `omnibuild inspect` | Currently an alias of `detect`. Readiness and target details live in `plan`. |
| `omnibuild targets` | Lists the target registry, triples, tiers and formats. |
| `omnibuild plan` | Shows the primary project, selected targets, readiness and missing-tool hints without building. |
| `omnibuild doctor` | Reports host, Rust sysroot, installed tools and platform-specific notes. |
| `omnibuild build` | Runs the build pipeline and writes artifacts and manifests. |
| `omnibuild release` | The release-facing name for the same pipeline. It currently shares the exact implementation with `build`. |
| `omnibuild package` | Runs the pipeline, then writes `.tar.gz`/`.zip` archives, package manifests and checksums. |

Useful flags on `build`/`release`/`package`: `--target <id>` (or `--all`), `--no-run`
(inspect without smoke-executing), and `--project-tests` (also run the project's own test
suite). `plan` accepts `--project-tests` too, to preview readiness as if it were passed.

Monorepos are detected, but a build currently targets the **primary detected project**
(the shallowest supported project, with Cargo preferred over CMake, then Flint).

## How a run works

```text
detect → plan readiness → select adapter → build
      → inspect binary → optionally execute → optionally run project tests → cache
      → write target/release manifests → package
```

Stage by stage:

1. **Detect** — scan for project markers, skipping build/cache directories and anything
   `.gitignore`d, so staged runtimes are never mistaken for projects.
2. **Plan** — pick the primary project and targets, then check readiness *before*
   building: toolchain present? sysroot/NDK/std available? pkg-config sysroot configured
   for native deps? Missing pieces are reported as `BLOCKED` with the remedy, or
   `EXPERIMENTAL` when a target is known-fragile.
3. **Build** — dispatch to the adapter (Cargo/CMake/Flint/Go/Swift/.NET/Maven/Gradle/npm/
   Python). Commands are spawned directly, never through a shell: explicit args, working
   directory, environment, timeout and log file for every invocation.
4. **Inspect** — open the artifact with the `object` crate and check format, architecture,
   kind, size and SHA-256. The file extension and the adapter's claim are never trusted.
5. **Execute** — only when a trustworthy runtime exists here: native host, `qemu-x86_64`
   for musl, `wasmtime` for WASI. Otherwise the level stops at `inspected`.
6. **Test** — only with `--project-tests`: run the project's own suite via the adapter's
   `test_command`; passing upgrades the level to `tested`.
7. **Cache + record** — store the verified artifact in the content-addressed cache, then
   write per-target and release JSON manifests (commands, logs, hashes, levels).
8. **Package** — optionally stage artifact + manifests into flat `.tar.gz`/`.zip`
   archives with `SHA256SUMS`.

Failures are evidence too: a failed command fails the target and is preserved in its
manifest (including which stage failed) instead of being hidden or aborting the whole
run's record-keeping.

## Architecture and internals

OmniBuild is a single Rust binary with no runtime service, database or background daemon.
The code is split into small modules around one evidence pipeline:

```text
CLI
 └─ detect projects
     └─ select the primary project and target set
         └─ plan target readiness and tool requirements
             └─ dispatch to the ecosystem adapter
                 └─ inspect the produced artifact
                     └─ optionally execute / run the project test suite
                         └─ write cache entry and target/release manifests
                             └─ optionally package archives and checksums
```

### Module responsibilities

| Module | Responsibility |
|---|---|
| `src/cli.rs` | Parses commands, output formats and target selections; prints text, JSON or YAML. |
| `src/config.rs` | Loads and validates `omnibuild.yaml`, including defaults and forward-compatible fields. |
| `src/detect.rs` | Finds project markers, scans monorepos, records evidence and ranks detected projects. |
| `src/plan.rs` | Selects the primary project, checks target readiness, reports missing tools and explains cross vs native builds. |
| `src/target.rs` | Defines the target registry: OS, architecture, ABI, tier, LLVM/Rust/Flint/Zig triples and expected binary format. |
| `src/adapter.rs` | Implements the ten build adapters (Cargo, CMake, Flint, Go, SwiftPM, .NET, Maven, Gradle, npm, Python), including cross-link wrappers, Zig invocation and macOS signing. |
| `src/build.rs` | Orchestrates the pipeline, handles cache hits, runs the smoke test and project tests, assigns verification levels and writes manifests. |
| `src/exec.rs` | Spawns commands directly, captures stdout/stderr, enforces timeouts and records exit status and duration. |
| `src/verify.rs` | Parses ELF, PE/COFF, Mach-O and WebAssembly; checks format, architecture, executable kind and SHA-256. |
| `src/cache.rs` | Computes content-addressed cache keys, restores artifacts and stores cache entries. |
| `src/package.rs` | Stages artifacts and manifests, writes `.tar.gz`/`.zip` archives and produces `SHA256SUMS`. |
| `src/manifest.rs` | Defines source, target, release and command records written as JSON. |
| `src/toolchain.rs` | Detects tools (including NDK sysroots and LLVM-MinGW), resolves `FLINTC`-style overrides and records versions. |
| `src/doctor.rs` | Reports host, sysroot, installed tools and platform notes. |

### Adapter and target selection

Detection recognises ten ecosystems; each has a build adapter and, where the ecosystem
has one, a test command: Cargo (`cargo build`/`cargo test`), CMake (Zig wrappers
(`ctest`)), Flint (`flintc` + Zig runtime), Go (`go build`/`go test`), SwiftPM
(`swift build`/`swift test`), .NET (self-contained single-file publish/`dotnet test`),
Maven (`mvn package`/`mvn test` → jar), Gradle (`gradle build`/`gradle test` → jar), npm
(`npm pack`/`npm test` → tarball) and Python (`pip wheel`/pytest-or-unittest → wheel).
Archive artifacts (jar/tarball/wheel) are inspected and checksummed and are never
smoke-executed — the manifest records them as archives, honestly.

For a monorepo, the primary project is the shallowest supported project, with Cargo
preferred over CMake, then Flint. A build targets that primary project; it does not yet
build every project in the tree as a graph.

Native targets use the host toolchain directly. Cross targets use the registry's recorded
triples. Cargo and CMake use Zig as the cross-linker; Windows build-std also needs
`llvm-dlltool` and `llvm-ar` (or the zig `dlltool`/`ar` shims OmniBuild generates). The
generated Windows linker wrapper rewrites `-Wl,<path>.def` to a bare `.def`, resolves
`-l<name>` to explicit import-library paths found via the `-L` dirs (for versioned names
like `windows.0.53.0` and verbatim `.dll` names), synthesizes the `libsynchronization.a`
zig lacks via `zig dlltool`, and provides a target-prefixed `windres` shim (real
windres/llvm-windres when present, otherwise a GNU-windres → `zig rc` translation) for
crates like tauri-winres. Android cross-builds resolve the NDK sysroot stubs and link
through the NDK clang driver (or zig with the NDK stub dir). Windows ARM64 links through
LLVM-MinGW's prefixed clang. Flint uses `flintc` for target objects or LLVM IR, Zig for
the C runtime and link, and `rcodesign`/`codesign` for macOS signing.

### Verification model

Inspection opens the artifact with the Rust `object` crate. It does not trust the file
extension or the adapter's claim. It checks:

- the file exists and is not empty;
- the binary format matches the target (`ELF`, `PE/COFF`, `Mach-O` or `WebAssembly`);
- the architecture matches (`x86_64`, `aarch64`, `riscv64` or `wasm32`);
- the object kind is executable or dynamic (or a WASM module);
- the artifact SHA-256 is recorded.

Execution is a separate step. It is never inferred from inspection. Native targets run
directly; `linux-x86_64-musl` can run through `qemu-x86_64`; WASI runs through
`wasmtime`. On a host that cannot run the target, OmniBuild stops at `inspected`.

The smoke-run can be opted out of for GUI apps or headless CI, where there may be no
display to run against: set `verification.run_artifact: false` in `omnibuild.yaml` (or
pass `--no-run` to `build`/`release`/`package`). Inspection still runs and the level
stays `inspected`. `verification.require_target_execution: true` enforces execution:
building without an available runtime, a failed run, or combining it with
`run_artifact: false`/`--no-run` fails the target. When a run does fail, the verified
artifact (path, SHA-256, inspection checks) is still recorded in the manifest at level
`inspected`, together with a failed `artifact execution` check and the run record.

With `--project-tests`, the adapter's test command runs after a successful build and
inspection (and after the smoke-run, when enabled). The outcome is recorded as a separate
`test_run` command record; passing upgrades `verification.level` to `tested`, failing
fails the target while keeping the artifact, its hash and all inspection checks in the
manifest. Cross-target test runs happen only where a runner exists — Cargo musl through
qemu and WASI through wasmtime; elsewhere the suite is not run and the level is not
promoted.

### Cache and reproducibility

The cache key is derived from the source tree (excluding build outputs and the cache
itself), selected target fields, build mode, relevant configuration, lockfiles, selected
environment variables and detected toolchain versions. A cache hit restores the artifact,
re-hashes and re-inspects it, and re-runs it when execution is enabled. The cache stores a
single final artifact plus its metadata. Flint cross-builds additionally reuse
Zig-compiled runtime objects keyed by runtime sources, compiler versions and target, so a
changed Flint program does not recompile the unchanged runtime. Shared/remote caches are
not implemented.

Release manifests record the source path and Git state, toolchain versions, exact
commands with arguments and working directory, logs, artifact hashes, cache key and
verification level. That is what makes a result auditable later.

### Security and trust model

Commands are spawned directly rather than through a shell, which avoids shell quoting and
injection bugs in OmniBuild's own invocation path. It does **not** sandbox the build.
Cargo `build.rs`, CMake scripts, Flint build steps and compilers execute arbitrary project
code with the permissions of the user running OmniBuild. Flint cross-builds use a fresh
per-target scratch directory, point `TMPDIR`/`TMP`/`TEMP` at it, and keep Zig caches under
the project cache; this prevents stale intermediates and host-temp leakage, but it is not a
security boundary. Environment variables are passed through, and there is no network or
filesystem isolation. Do not run OmniBuild on untrusted repositories without an external
sandbox or container.

### Extending OmniBuild

Adding a target starts in `src/target.rs` with the OS, architecture, ABI, tier, triples and
expected binary format. Adding an adapter starts with the `Adapter` trait in
`src/adapter.rs` and the readiness logic in `src/plan.rs`. Any new claim needs tests plus
evidence from a real run: the target, exact command, whether it was inspected or executed,
and skipped targets with reasons.

## A manifest, explained

Every target build writes `dist/<project>/<target>/manifest.json`. Here is a condensed
sample (the same shape the landing page's `manifest.json` toggle shows):

```json
{
  "schema_version": 1,
  "project": "demo",
  "adapter": "cargo",
  "target": { "id": "windows-x86_64", "os": "windows", "arch": "x86_64",
              "abi": "gnu", "llvm_triple": "x86_64-windows-gnu", "binary_format": "PE" },
  "build_mode": "release",
  "source": { "path": ".", "git_commit": "0f919b8", "git_dirty": false },
  "status": "success",
  "verification": {
    "level": "executed",
    "checks": [
      { "name": "file exists", "passed": true, "detail": "dist/demo/windows-x86_64/demo.exe" },
      { "name": "binary format", "passed": true, "detail": "expected PE, got PE" },
      { "name": "architecture", "passed": true, "detail": "expected x86_64, got x86_64" },
      { "name": "executable kind", "passed": true, "detail": "executable" }
    ]
  },
  "toolchain": { "cargo": "1.99.1", "zig": "0.15.1" },
  "artifact": { "path": "dist/demo/windows-x86_64/demo.exe", "file_name": "demo.exe",
                "size": 812345, "sha256": "b69f5175c8d24e71a3f05c92d8174e6b53fa09c21d784e5f6a93b82c47d1e650",
                "format": "PE", "architecture": "x86_64", "kind": "executable" },
  "commands": [ { "program": "cargo", "args": ["build", "--release"], "cwd": ".",
                  "exit_code": 0, "success": true, "timed_out": false,
                  "duration_ms": 42110, "log": "dist/demo/windows-x86_64/build.log" } ],
  "run": { "program": "dist/demo/windows-x86_64/demo.exe", "args": [], "cwd": ".",
           "exit_code": 0, "success": true, "timed_out": false,
           "duration_ms": 12, "log": "dist/demo/windows-x86_64/run.log" },
  "test_run": null,
  "cache": null,
  "error": null,
  "generated_at_unix": 1796819791
}
```

How to read it:

- **`verification.level` + `checks`** — the evidence ladder in data form. `level` is the
  highest rung *earned*; `checks` are the individual inspection results with human-readable
  details (`expected PE, got PE`). If a run failed, the artifact is still recorded here at
  level `inspected` with a failed execution check.
- **`artifact.sha256`** — computed from the bytes on disk, never copied from a build log.
  Verify any download against it (release archives ship `SHA256SUMS` for the same reason).
- **`commands` / `run` / `test_run`** — every spawned command with program, args, cwd,
  exit code, success, timeout flag, duration and log path. Spawning is direct (no shell),
  so this list is the exact invocation history. `run` is the smoke execution; `test_run`
  is the project suite when `--project-tests` is on (otherwise `null`).
- **`toolchain`** — versions detected on the host at build time, so a hash mismatch months
  later can be explained instead of agonised over.
- **`source`** — path plus Git commit/dirty state the build came from.
- **`cache`** — cache record on a hit (restored, re-hashed, re-inspected, re-run); `null`
  on a cold build.
- **`generated_at_unix` / `schema_version`** — when it was written, and which manifest
  schema wrote it.

The release-level `manifest.json` in `dist/<project>/` rolls the per-target records up
into one summary (`targets[]` with level, artifact path, sha256 and manifest pointer).

## Output layout

With the default configuration:

```text
dist/<project>/
├── manifest.json                 # release manifest
├── <target>/
│   ├── manifest.json             # target manifest
│   ├── build.log                 # adapter/toolchain logs
│   ├── run.log                   # present when the artifact was run
│   └── <artifact>
└── packages/
    ├── manifest.json             # package manifest
    ├── SHA256SUMS
    ├── <project>-<target>-0.1.2.tar.gz
    └── <project>-<target>-0.1.2.zip
```

The local cache lives in `.omnibuild-cache/` by default. Both `dist/` and
`.omnibuild-cache/` are ignored by Git.
## Configuration

`omnibuild init` writes a configuration with forward-compatible placeholders. The
minimal configuration that currently affects behavior is:

```yaml
version: 1

project:
  name: auto          # auto uses the detected project name
  source: .

build:
  mode: release       # release | debug
  timeout_secs: 1800

targets: []           # empty means host target

verification:
  run_tests: true     # runs the artifact as a smoke test, not the test suite
  run_artifact: true  # false (or --no-run) inspects without smoke-running, e.g. GUI apps in headless CI
  run_project_tests: false  # true (or --project-tests) runs the project's own test suite; level becomes `tested`
  require_target_execution: false  # true fails when no runtime can execute the artifact

cache:
  enabled: true
  directory: .omnibuild-cache

artifacts:
  directory: dist/
```

Some generated fields are parsed but not enforced yet: `build.system`,
`toolchains`, `workers`, `verification.inspect_binary`,
`verification.check_dependencies` and `artifacts.generate_manifest`. They are kept in
the file so the schema can grow without breaking existing configurations.
`verification.run_tests`, `verification.run_artifact` (and `--no-run`),
`verification.run_project_tests` (and `--project-tests`) and
`verification.require_target_execution` are enforced.

## Installation requirements

OmniBuild itself only needs Rust and Cargo. The tools below are needed only for the
projects and targets you want to build — and `omnibuild doctor` / `omnibuild plan` tell
you exactly which of them are present or missing (with a host-appropriate install hint).

| Tool | Used for | Termux example |
|---|---|---|
| Rust/Cargo | Building OmniBuild and Cargo projects | `pkg install rust` |
| Rust WASI std | Cargo `wasm32-wasip1` cross-builds | `pkg install rust-std-wasm32-wasip1` |
| Rust source | Building missing target `std` from source | `pkg install rust-src` |
| LLVM binutils | Windows build-std (`llvm-dlltool`, `llvm-ar`) | `pkg install llvm` |
| CMake + Ninja | CMake projects | `pkg install cmake ninja` |
| Zig | C/C++ cross-compilation and all cross-linking | `pkg install zig` |
| Go | Go projects | `pkg install golang` |
| Node.js + npm | npm projects | `pkg install nodejs` |
| Swift | SwiftPM projects (native only) | `pkg install swift` |
| .NET SDK | dotnet projects | `pkg install dotnet` |
| JDK + Maven/Gradle | Maven/Gradle projects | `pkg install openjdk maven gradle` |
| Python 3 + pip | Python projects (wheel builds) | `pkg install python` |
| Android NDK | Android cross-builds (sysroot stubs + clang drivers) | `pkg install android-ndk` (or SDK `ndk/<version>`) |
| LLVM-MinGW | Windows ARM64 (gnullvm) linking | `LLVM_MINGW_DIR` pointing at an llvm-mingw install |
| rcodesign | Ad-hoc signing macOS artifacts off-Mac | `cargo install apple-codesign --locked` |
| qemu-x86_64 | Executing `linux-x86_64-musl` artifacts | `pkg install qemu-user-x86-64` |
| wasmtime | Executing WASI artifacts | `pkg install wasmtime` |
| Flint | Flint projects | Build Flint and set `FLINTC=/path/to/flintc` |
| tar + zip | Release archives | `pkg install tar zip` |

Check what is available at any time:

```bash
omnibuild doctor
omnibuild plan --target <target>
```

## CI and verification

GitHub Actions runs `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D
warnings` and the full `cargo test` suite natively on Ubuntu, macOS and Windows. It
provisions Rust `rust-src` and the `wasm32-wasip1` std, Zig, wasmtime, CMake, Ninja and
`qemu-user`, so Cargo WASI, CMake WASI, CMake cross, Rust cross-build-std and musl
execution tests run in CI. Flint is provisioned at a pinned upstream revision
(`fe9169357f7ff83357f43d8531653e2373e41fb4`) on Linux and macOS, and the cross-built
Flint Windows hello-world is executed on the Windows runner. A separate packaging job
runs `scripts/verify-packaging.py`, shell syntax checks, `ruby -c` for the Homebrew
formula and a YAML parse for the Winget manifests. `.github/workflows/packages.yml` is
the manual release packaging workflow; it builds the `.deb`, apt repository and
Chocolatey package from a published release, installs the generated `.deb` and local
Homebrew formula, and runs `--version`/`doctor` smoke checks. It attaches only the
`.deb` and `.nupkg` to that release when `upload_to_release` is enabled; the generated
apt repository remains a workflow artifact for hosting.

### Evidence map

| Claim | Where it lives | What proves it |
|---|---|---|
| Artifact SHA-256 and inspection | `src/verify.rs` | Release tests assert the artifact hash; CI runs them. |
| Local cache entries | `src/cache.rs` | `release_reuses_a_cached_artifact_on_the_second_run`. |
| `.tar.gz`/`.zip` release archives | `src/package.rs` | `package_writes_verified_tar_and_zip_archives`; archive hashes and `SHA256SUMS` are checked. |
| Package-manager metadata | `packaging/` | `scripts/verify-packaging.py` plus package-manager syntax/format checks in CI. |
| Cargo WASI | `src/adapter.rs`, `src/build.rs` | `release_builds_and_executes_wasm_cargo_target_when_tools_are_available`. |
| CMake WASI | `src/adapter.rs` | `release_builds_and_executes_wasm_cmake_target_when_tools_are_available`. |
| Flint cross-builds | `src/adapter.rs`, `src/plan.rs` | `release_builds_and_executes_flint_cross_target_when_tools_are_available`, `release_builds_flint_riscv_target_when_tools_are_available`, `release_builds_flint_windows_target_when_tools_are_available` and `release_builds_flint_macos_target_when_tools_are_available`; Flint is provisioned in CI at the pinned revision above. |
| Flint WASI | `src/adapter.rs` | `release_builds_and_executes_flint_wasi_target_when_tools_are_available`; also verified manually on Termux. |
| Rust cross-builds | `src/adapter.rs`, `src/plan.rs` | `release_builds_and_executes_rust_cross_target_when_tools_are_available`; manual Termux runs for gnu/aarch64/riscv64 (inspected) and Windows (PE inspected). |
| WASI execution | `src/build.rs` (`wasmtime`) | Wasm tests assert level `executed`. |
| Project test suites | `src/build.rs`, per-adapter `test_command` | `project_tests_mark_cargo_project_tested_when_passing`, `project_tests_fail_build_when_test_fails`; Go/Swift/npm/Python/Maven/Gradle/dotnet tests assert `tested` when their toolchains are present. |
| Go/Swift/npm/Python/Maven/Gradle/dotnet adapters | `src/adapter.rs` | Gated integration tests per ecosystem (skip when the toolchain is absent): `go_builds_executes_and_tests_when_go_available`, `swift_builds_executes_and_tests_when_swift_available`, `npm_packs_and_tests_when_node_available`, `python_builds_wheel_and_tests_when_python_available`, `maven_builds_jar_and_tests_when_maven_available`, `gradle_builds_jar_and_tests_when_gradle_available`, `dotnet_builds_and_tests_when_dotnet_available`. |
| Windows linker wrapper (.def, versioned `-l`, windres) | `src/adapter.rs` | `windows_linker_wrapper_translates_def_and_versioned_libs`, `windres_wrapper_translates_gnu_args_to_zig_rc`, Windows hello/cdylib/verbatim-lib integration tests. |
| Android NDK cross | `src/toolchain.rs`, `src/adapter.rs`, `src/plan.rs` | `android_ndk_lib_dir` unit tests, `android_zig_linker_wrapper_resolves_ndk_stubs`, `release_inspects_android_with_ndk_when_available` (gated on a real NDK). |
| Windows ARM64 (gnullvm) | `src/toolchain.rs`, `src/adapter.rs` | `finds_llvm_mingw_from_env_dir`, `release_inspects_windows_arm64_with_llvm_mingw_when_available` (gated on LLVM-MinGW). |

## Repository layout

| Path | Contents |
|---|---|
| `src/` | The Rust implementation (about 8,900 lines): CLI, detection, planning, adapters, execution, verification, cache, manifests, packaging and toolchain checks. |
| `tests/cli.rs` | End-to-end CLI tests, including native builds, cross-builds, WASI, caching, packaging and Flint adapters. |
| `tests/fixtures/` | Minimal Cargo, CMake and Flint projects used by the test suite. |
| `scripts/run-macos.sh` | Removes quarantine, applies an ad-hoc signature if needed, and executes a macOS artifact. |
| `scripts/verify-packaging.py` | Checks version and hash consistency across the Termux, Debian, Homebrew, winget, Scoop and Chocolatey metadata. |
| `packaging/` | In-tree package recipes, manifests and publication notes for Termux, Debian/apt, Homebrew, winget, Scoop and Chocolatey, plus the GitHub Pages landing page (`packaging/pages/`). |
| `.github/workflows/ci.yml` | Format, Clippy, tests, packaging metadata checks, macOS build/run and Windows build/run. |
| `.github/workflows/verify-artifacts.yml` | Downloads published archives, verifies hashes and executes the macOS/Windows binaries on native runners. |
| `.github/workflows/packages.yml` | Manually builds and install-tests `.deb`, apt repository, Homebrew and Chocolatey assets from a published release. |
| `plan.md` | The longer product and engineering plan behind the implementation. |
| `Cargo.toml`, `Cargo.lock` | Rust package metadata and locked dependency graph. |
| `README.md`, `LICENSE`, `COPYING` | User documentation, the OmniBuild License 1.0 and the GPLv2 alternative text. |

Generated `dist/`, `.omnibuild-cache/` and a project-local `omnibuild.yaml` are not
committed.

## Development

Build and test locally:

```bash
cargo build
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

To exercise the Flint adapter, point `FLINTC` at a built Flint compiler:

```bash
FLINTC=/path/to/flintc cargo test --all-targets
```

Tests that need an external tool skip when that tool is absent. The important ones are
Zig for cross-linking, qemu for musl execution, wasmtime for WASI, CMake/Ninja for CMake
projects and `rcodesign` or `codesign` for macOS signing. A skipped test is not evidence
that the target works; it means the environment could not test it.

The project is self-hosting: `omnibuild release` builds OmniBuild itself, and the v0.1.2
release archives were built from the tag by `.github/workflows/release-assets.yml`
(self-host `omnibuild package` verified locally). A release should include a clean source
checkout, the target matrix used, archive and artifact hashes, and native execution
evidence for the platforms that can run outside the build host.

## FAQ

### Is this a replacement for Cargo/CMake/Zig/Cross?

No. It coordinates them. Those tools still do the compilation; OmniBuild handles target
selection, invocation, verification, manifests, caching and packaging.

### Does it run my test suite?

Yes — optionally. `run_tests` is the artifact smoke test; `--project-tests` (or
`verification.run_project_tests: true`) additionally runs the project's own suite
(`cargo test`, `ctest`, `go test`, `mvn/gradle test`, `npm test`, `swift test`,
`dotnet test`, pytest/unittest) and upgrades the level to `tested` when it passes.
Cross-target test runs happen only where a runner exists (musl via qemu, WASI via
wasmtime).

### Can it cross-compile Rust?

Yes, for the registry targets. OmniBuild uses an installed target `std` or builds one
from `rust-src`, links with Zig, and inspects the result. WASI runs through `wasmtime`;
musl x86-64 runs through `qemu-x86_64`; Windows and glibc/other Linux targets are
inspected only on the Termux host (and executed on native CI runners where available).

### Does it support WASM?

Yes. Cargo, CMake and Flint can produce `wasm32-wasi` artifacts, and OmniBuild executes
them with wasmtime when it is installed. Flint WASI uses emitted LLVM IR plus a small
POSIX shim over Zig's WASI libc, so command execution (`flint_command`) and full
signal/thread semantics are limited there — see [Known limitations](#known-limitations).

### Why is a Windows build only “inspected” on Termux?

The host has no Windows runtime. OmniBuild can verify the PE/COFF format and
architecture, but it will not claim the binary executed. The same artifact executed on
GitHub Actions `windows-latest` is reported as `executed` there.

### Why is `linux-x86_64-musl` used for runtime checks?

Zig's glibc dynamic binaries segfault under Termux qemu, while static musl binaries run
reliably. `linux-x86_64` gnu builds are therefore inspected, not executed, in this
environment.

### Can it really build from a phone?

That is where it was developed: Termux on Android aarch64 builds natively and
cross-builds Linux, Windows, macOS and WASM artifacts (inspected on-device, executed on
CI runners). `omnibuild plan` tells you which targets are ready before you start.

### Is it production-ready?

No. It is an experimental 0.1.2 proof of concept with a deliberately narrow verified
matrix. Use it to make build evidence explicit, not as the only gate for a production
release.

## Known limitations

These are current, intentional limits, not a wish list:

| Area | Limitation |
|---|---|
| Build systems | Adapters exist for Cargo, CMake, Flint, Go, SwiftPM, dotnet, Maven, Gradle, npm and Python. Swift is native-only; dotnet supports linux/windows/macos x64/arm64 RIDs; Python wheels are built with the host Python. |
| Monorepos | One primary project per run; the whole repository is not built as a graph. |
| Flint RISC-V | `flintc` emits soft-float objects directly, so OmniBuild re-emits and retargets LLVM IR to Zig's hard-float `lp64d` ABI. The fixture is built and inspected, but not executed because no RISC-V runner is provisioned. |
| Flint Android cross-builds | Need a native Android toolchain/NDK; Android Flint builds currently run on the Android host. |
| Flint WASI | Verified for the fixture, but command execution returns `ENOSYS` and signal, process-clock and pthread behavior is limited. |
| Flint CI provision | Flint is provisioned in CI at the pinned revision `fe9169357f7ff83357f43d8531653e2373e41fb4`; other revisions may behave differently. |
| macOS distribution | Artifacts are ad-hoc signed, not Developer ID signed or notarized. |
| Windows toolchain | MinGW/GNU only; MSVC-native builds are not implemented. |
| Runtime evidence | OmniBuild Windows/macOS artifacts are executed on native CI runners, not on Termux. Flint Windows/macOS artifacts are cross-built but await a working Flint compiler on those hosts. glibc `linux-x86_64` is inspect-only under Termux qemu. |
| Testing | `verification.run_tests` is an artifact smoke test; the project test suite runs only with `--project-tests`, and cross-target only where a runner exists. |
| Cache | Local final-artifact cache plus reusable Flint runtime objects; no shared or remote cache. |
| Isolation | No sandbox. Flint cross-builds use per-target scratch dirs and isolated temp/Zig cache paths; build scripts still run with the invoking user's permissions and network access. |
| Distribution | The APT repository is live on GitHub Pages but unsigned; Termux/Homebrew/winget/Scoop/Chocolatey recipes are in-tree and CI-tested but not yet published to their registries. No crates.io release. |
| Stability | 0.1.2 is experimental; the CLI and manifest schema may change. |

## Roadmap

Deferred, not implemented:

- Shared/remote caches and compiler intermediate caching beyond Flint runtime objects.
- Remote workers, scheduling, accounts, billing and a dashboard.
- Broader cross-target test-suite coverage (native Windows/macOS runners; currently
  native hosts plus musl/qemu and WASI/wasmtime).
- A native Android Flint cross-build path with an NDK and a RISC-V execution runner.
- Broader Flint WASI runtime coverage (commands, signals, threads).
- Signing the live APT repository (GPG) and publishing the remaining Termux,
  Homebrew, winget, Scoop and Chocolatey packages to their registries.

## Contributing

Issues and pull requests are welcome. Before changing behavior:

```bash
cargo fmt --all
cargo clippy --all-targets -- -D warnings
FLINTC=/path/to/flintc cargo test
```

For cross-target changes, include evidence from a real run: the target, the exact command,
whether the artifact was inspected or executed, and any skipped targets with reasons. Do
not advertise a target as working if it was only compiled.

## License

OmniBuild is licensed under the **OmniBuild License 1.0**
(`SPDX-License-Identifier: LicenseRef-OmniBuild-1.0`). The full text is in
[`LICENSE`](LICENSE). The GNU General Public License version 2 text is in
[`COPYING`](COPYING).

This section explains what the license does and why it is written this way. It is a
project explanation, not legal advice. The license text controls if this summary and the
license ever differ.

### What the default license allows

The default path is the **OmniBuild License 1.0**, not GPLv2. It grants a broad,
non-exclusive, royalty-free copyright license to reproduce, modify, and redistribute the
Work and Derivative Works in source or object form. It also grants a patent license for
patent claims that a Contributor controls and that the Contribution necessarily infringes.

You may use OmniBuild commercially in products, internal systems, client work, and build
pipelines. You may distribute it, including for a fee, if you follow the redistribution
conditions. The main restriction is Commercial Hosting under Section 5: offering a
substantial set of OmniBuild's features to third parties as a hosted or managed service
requires a separate written commercial hosting license from the Licensor.

The license removes two Apache-2.0-style documentation requirements:

- no separate `NOTICE` file must be reproduced; and
- no per-file "modified" markers or change descriptions are required.

It does not remove copyright, attribution, or license-notice obligations. If you distribute
the Work, you must include the license text and retain the applicable copyright, patent,
trademark, and attribution notices in source distributions.

### The four deliberate changes from Apache-2.0-style terms

1. **GPLv2 alternative.** Section 7 grants a separate alternative license under GPLv2. It
   is not an "additional permission" bolted onto GPLv2; GPLv2 has no general
   additional-permissions mechanism. If you choose the alternative, GPLv2 governs your
   copy and any Derivative Work you distribute under it.

2. **Lower documentation burden.** Section 4 removes the separate `NOTICE` file and
   per-file modification-notice requirements, while keeping the ordinary copyright,
   attribution, and license-text requirements.

3. **Commercial hosting.** Section 5 requires a separate written license for Commercial
   Hosting. Section 5.3 keeps internal use, personal and non-commercial use, ordinary
   distribution (including paid distribution), client professional services where the
   client receives a copy, build-tool use, and source forks available without that
   separate license.

4. **Narrower patent termination.** Section 3.2 terminates only the patent license, and
   only for a direct patent action about the Work or a Contribution. Unrelated patents,
   unrelated products, indirect or contributory claims, and defensive counterclaims do not
   trigger it. The copyright license does not terminate under Section 3.2.

### GPLv2 compatibility and the unavoidable trade-off

Apache 2.0 is compatible with GPLv3 but not with GPLv2 under the ASF's and FSF's published
compatibility guidance. OmniBuild uses a **separate GPLv2 alternative** in Section 7, with
the complete GPLv2 text in [`COPYING`](COPYING). A recipient who takes that route gets a
GPLv2 copy; Sections 3.2, 4, and 5 do not apply to that copy, and GPLv2 controls.

This has a direct consequence: **a GPLv2 copy can be used for Commercial Hosting without a
separate commercial hosting license**, because GPLv2 does not permit that extra
restriction. That is not an accident or a drafting gap; it is the price of GPLv2
compatibility. If preventing that outcome matters more than GPLv2 compatibility, the GPLv2
alternative must be removed. The default OmniBuild License path keeps the hosting
condition.

The alternative also does not relicense third-party dependencies. Some dependencies may be
Apache-2.0-only or otherwise GPLv2-incompatible, in which case the GPLv2 route may not be
available for a particular build. Check the dependency licenses before relying on it.

### Commercial Hosting in practice

Section 5.2 defines Commercial Hosting as making the Work or a Derivative Work available to
third parties as a Hosted or Managed Service where the service exposes a substantial set of
the Work's features and the operator receives a Commercial Advantage. Advertising,
subscriptions, data monetization, and similar indirect benefits count as Commercial
Advantage.

Section 5.3 is intentionally narrow. It does not restrict:

- internal use by you and your affiliates;
- personal, educational, research, or other non-commercial use without third-party
  Commercial Advantage;
- distributing the software, including selling copies, if it is not primarily a hosted or
  managed service;
- professional services for a specific client where the client receives a copy and the
  license;
- using OmniBuild as a build, test, packaging, or automation tool where the primary value
  is the software or artifacts produced, not access to OmniBuild itself; or
- publishing the source, including a fork, if recipients comply with the license.

Section 5.4 provides a 30-day cure after written notice and reinstates the licenses as of
the cure date. It does not excuse the period of violation, and a repeat violation after
reinstatement terminates the licenses permanently.

### Patent termination in practice

Section 3.2 is narrower than Apache 2.0's patent-termination clause. It applies only when
you bring a direct patent action alleging that the Work, or a Contribution as incorporated
in the Work, infringes a patent, and the accused instrumentality is the Work or
Contribution rather than a separate product or service. It excludes indirect, contributory,
and induced claims; unrelated products and unrelated patents; and defensive counterclaims.
The remedy is termination of the patent license for the Work, not termination of the
copyright license.

This is a deliberate risk-reduction choice, not a guarantee that the clause will be
enforced exactly as written in every jurisdiction.

### Redistribution, contributions, and third-party material

If you redistribute the Work or a Derivative Work, Section 4 requires you to include this
license, retain applicable notices, avoid misrepresenting authorship, and avoid imposing
extra restrictions on the Work. You may license your own original contributions under
other terms only if those terms do not restrict rights in the Work.

Section 6 says that intentionally submitting a contribution grants the copyright and
patent licenses in Sections 2, 3, and 7 for that contribution. If you cannot grant those
terms, state different terms in writing when you submit the contribution. The license does
not assign your copyright.

Third-Party Materials remain under their own licenses. The OmniBuild License does not
relicense them, and you must comply with their terms.

### Is this open source?

No. The license is **source-available**, not OSI-approved open source. The Open Source
Definition's criterion 6 forbids field-of-use restrictions, and Section 5 restricts a
particular commercial use. The same reason prevents calling it "open source" in a way that
implies OSI approval. It is also not on the SPDX License List, which is why it uses the
custom `LicenseRef-OmniBuild-1.0` identifier.

The license is related in spirit to other source-available licenses, but it is not legally
identical to any of them:

- **Functional Source License 1.1 (FSL-1.1-MIT)** restricts competing use for a period,
  then converts to MIT. OmniBuild does not convert automatically.
- **Elastic License 2.0** restricts managed-service use and has a different structure; it
  does not provide a GPLv2 alternative.
- **Commons Clause** adds a "not sell" restriction to an existing license. The public
  Commons Clause/Neo4j dispute shows the legal and branding risk of mixing a commercial
  restriction with open-source claims.

OmniBuild's license is a custom text. If OSI approval matters, the Section 5 hosting
restriction would have to be removed or narrowed to fit the Open Source Definition.

### References

- Apache License 2.0: <https://www.apache.org/licenses/LICENSE-2.0>
- ASF licensing and GPL compatibility: <https://www.apache.org/legal/resolved.html>
- GNU license-compatibility guidance: <https://www.gnu.org/licenses/license-list.html>
- Open Source Definition, especially criterion 6: <https://opensource.org/osd>
- Functional Source License: <https://fsl.software/>
- Elastic License 2.0: <https://www.elastic.co/licensing/elastic-license>
- Commons Clause: <https://commonsclause.com/>
- SPDX custom license identifiers: <https://spdx.github.io/spdx-spec/v2.3/other-licensing-information-detected/>

These references are background, not legal advice, and do not imply that those projects
endorse this license.

### Legal status and limits

This is a custom license, not legal advice. Its enforceability can vary by jurisdiction,
and commercial-hosting restrictions can interact with competition, consumer, contract, and
copyright law. Patent termination and warranty/liability exclusions can also be limited by
mandatory law. The license includes severability, a 30-day cure, and a narrow patent clause
to reduce risk, but it cannot eliminate uncertainty. Have counsel review it before relying
on it for a commercial hosting business or a high-value distribution.

The license does not grant trademark rights beyond customary origin descriptions. It
disclaims warranties and limits liability to the extent permitted by law. It does not
restrict rights that applicable law makes mandatory.

### Compliance checklist

- Include [`LICENSE`](LICENSE) with every distribution of the Work.
- Keep applicable copyright, patent, trademark, and attribution notices in source
  distributions.
- Do not impose extra restrictions on the Work beyond the license.
- Get a separate written commercial hosting license before offering a covered hosted or
  managed service.
- If you use the GPLv2 alternative, follow GPLv2, include [`COPYING`](COPYING), and check
  that your dependencies are GPLv2-compatible.
- For contributions, either accept Section 6 or state different terms in writing.
- Keep third-party notices and comply with third-party licenses.

### Metadata

`Cargo.toml` uses `license-file = "LICENSE"`. SPDX consumers can describe the choice as
`LicenseRef-OmniBuild-1.0 OR GPL-2.0-only`. The repository stores the canonical license
text so recipients can identify the terms without relying on a package registry.
