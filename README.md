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
omnibuild doctor                  # what tools does this host have?
omnibuild detect --path .         # what projects live here?
omnibuild plan --path . --target windows-x86_64
omnibuild release --path . --target windows-x86_64
omnibuild package --path . --project-tests
```

```text
windows-x86_64  READY                    # honest readiness, with remedies if not
windows-x86_64  SUCCESS  inspected       # built + inspected here; executed on Windows CI
macos-arm64     SUCCESS  tested          # built + inspected + executed + its own tests passed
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

Publishing details — package-manager recipes and local install tests
([docs/publishing.md](docs/publishing.md)), self-hosted release provenance and building
for macOS from Termux ([docs/architecture.md](docs/architecture.md#releases-and-self-hosting))
— are kept with the maintainer docs.

## Highlights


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

Cross-building usually starts as a shell script that grows target branches and “it built”
claims nobody can reproduce. The question gets lost: **did this target build — and did the
binary actually run?**

OmniBuild started while building [Flint](https://github.com/mukesh-craft/Flint) on
Termux/Android (aarch64), where the interesting targets are Linux, Windows, macOS and
WASM. Cargo/CMake/Flint compile, Zig cross-links, qemu/wasmtime run what they can — but
shell glue rarely records what happened. OmniBuild is the glue **and** the audit trail.

Where it is used: Flint releases · Termux as a build workstation · self-hosted release
gates · CI artifact audits · cross-compilation debugging and education.

Design principles: evidence over claims · orchestrate, do not replace · target-first
honest planning · no hidden shell · local-first and inspectable · honest limits. The full
rationale is in [docs/architecture.md](docs/architecture.md#why-omnibuild-exists-full-text)

## What it can really do

Ten adapters, one evidence pipeline. The full capability table (detection, planning
semantics, cross-build mechanics) is in [docs/architecture.md](docs/architecture.md#capability-details).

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
macOS ARM64 during the 0.1.2 cycle (Zig 0.17.1, Android NDK r27c, LLVM-MinGW 20261202):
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

How the cross-builds happen:

- **Cargo** — installed target `std`, else `-Z build-std` from `rust-src`; Zig links;
  `rcodesign` ad-hoc signs Mach-O.
- **CMake** — Zig compiler/archiver wrappers + generated toolchain file.
- **Flint** — `flintc` objects/IR + Zig runtime/link; RISC-V retargeted to hard-float `lp64d`.
- `--all` selects every registry entry including experimental ones — not a promise that
  every entry can execute on this host.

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
detect → plan → build → inspect → execute/test → cache/record → package
```

Commands are spawned directly with explicit args, cwd, environment, timeout and log file —
never through a shell. Failures fail the target and stay in its manifest as evidence. The
stage-by-stage breakdown is in [docs/architecture.md](docs/architecture.md#how-a-run-works-full-text).

## Under the hood


OmniBuild is a single Rust binary (about 8,900 lines) built around one evidence pipeline —
detect → plan → build → inspect → verify → record → package. Commands are spawned
directly with explicit args, working directory, environment, timeouts and log files —
never through a shell — and nothing runs as a daemon.

Implementation details — the module map, adapter/target selection internals, the full
verification model, cache keys, the security model, the CI evidence map, repository
layout and the development workflow — live in [docs/architecture.md](docs/architecture.md).

## Manifests

Every build writes per-target and release JSON manifests: verification level and checks,
artifact SHA-256, exact command records (build, smoke-run, test suite), toolchain
versions, source Git state and cache records. The annotated schema and the on-disk output
layout are in [docs/manifest.md](docs/manifest.md).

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

OmniBuild itself needs only Rust/Cargo. Per-target tools (Zig, CMake/Ninja, NDK,
LLVM-MinGW, qemu, wasmtime, Go, Swift, .NET, JDK+Maven/Gradle, Node, Python, Flint,
`rcodesign`) are needed only for the projects and targets you build — `omnibuild doctor`
and `omnibuild plan` report what is present, what is missing, and the install hint for
your host. The full tool table is in
[docs/architecture.md](docs/architecture.md#installation-requirements-full-text).

## Known limitations

OmniBuild coordinates other toolchains rather than replacing them, is not a sandbox, and
makes no platform claims beyond the verified matrix. Current limits:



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

For local build/test details, the CI evidence map and the repository layout, see
[docs/architecture.md](docs/architecture.md).

## License


OmniBuild is source-available under the **OmniBuild License 1.0** ([LICENSE](LICENSE))
with a separate **GPLv2-only** alternative ([COPYING](COPYING)) — the same code, your
choice of license. The full rationale, the four deliberate differences from
Apache-2.0-style terms, the GPL compatibility analysis and a compliance checklist are in
[LICENSING.md](LICENSING.md).
