# Manifests and output layout

The JSON manifests OmniBuild writes for every build, and the on-disk layout they live in. For the user-facing summary, see the [README](../README.md).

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
