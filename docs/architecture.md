# Architecture and internals

Implementation details behind OmniBuild: module map, adapter/target selection, the verification model, cache and security semantics, CI evidence, repository layout and the development workflow. For the user-facing guide (install, commands, configuration, limitations), see the [README](../README.md); for licensing, see [LICENSING.md](../LICENSING.md).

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

## Why OmniBuild exists (full text)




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

### Where it is used

- **Flint development and releases** — cross-builds Flint for Linux, Windows, macOS and
  WASI, links its runtime with Zig, records which targets actually ran.
- **Termux/Android as a build workstation** — native Android builds plus Linux/desktop
  cross-builds from a phone or tablet; qemu/wasmtime only where execution is trustworthy.
- **Release gates and CI audits** — self-hosted release archives, executed on native CI
  runners, with machine-readable records of commands, hashes and verification levels.
- **Cross-compilation debugging and education** — `plan` explains readiness before you
  build; `doctor` and per-target logs expose missing tools and linker failures.
- **Local-first packaging** — release archives and checksums without a hosted build
  service.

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

## How a run works (full text)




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

## Capability details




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

## Installation requirements (full text)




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

## Releases and self-hosting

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
