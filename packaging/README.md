# Package-manager packaging

This directory contains package-manager recipes and manifests for OmniBuild
`v0.1.2`. They are checked in and validated, but none of the external registries
have been updated by this repository yet. Do not describe a package as available
until its install-and-run check passes on the target platform.

## Status

| Target | Recipe | `v0.1.2` coverage | External publication |
|---|---|---|---|
| Termux `pkg` | `termux/omnibuild/build.sh` | Android ARM64 | Pull request to `termux/termux-packages`, or a self-hosted Termux repo |
| Debian/Ubuntu `apt` | `debian/`, `apt/` | `amd64` and `arm64` from the linux-x86_64/linux-aarch64 archives | Host and sign the generated apt repository |
| macOS Homebrew | `homebrew/omnibuild.rb` | macOS ARM64 and Intel | Publish a `homebrew-omnibuild` tap |
| Windows `winget` | `winget/manifests/` | Windows x64 and ARM64 | Pull request to `microsoft/winget-pkgs` |
| Windows `scoop` | `scoop/omnibuild.json` | Windows x64 and ARM64 | Publish a Scoop bucket |
| Windows Chocolatey | `chocolatey/` | Windows x64 and ARM64 | `choco push` with a Chocolatey API key |

Remaining gaps:

- no static musl `linux-x86_64` archive (the `.deb` uses the glibc `linux-x86_64` archive);
- no `aarch64-linux-android` binary archive (the Termux recipe builds from the source archive).

## Input hashes

These are the `v0.1.2` archive hashes used by the checked-in metadata:

| Asset | SHA-256 |
|---|---|
| `omnibuild-0.1.2-windows-x86_64.zip` | `8ff482cd9fef5d4b4216b6bb601dc7bdb6a0b0244efbe413594dbeb13884d0a1` |
| `omnibuild-0.1.2-aarch64-apple-darwin.tar.gz` | `db51f29a5031ec984e878e6e4eee0d1857e072699f48fe0f0e9e298b4214480f` |
| `omnibuild-0.1.2-x86_64-apple-darwin.tar.gz` | `8dcdde192b05b7c3f1a4c59a3a276dc59b722dcb0e5e4d896afdb987dea7e16a` |
| `omnibuild-0.1.2-windows-arm64.zip` | `24ec5b8889d2fb24f84d00d62021fe9e57e760ed90a109066803af0509c1d265` |
| `omnibuild-0.1.2-linux-aarch64.tar.gz` | `c8e5cd84f9ce177cec03ecd8a9a68b6e49d3e9dab6ea91c26c9f9ffee2a17cb8` |
| `omnibuild-0.1.2-linux-x86_64.tar.gz` | `a3fc59e2b2be738ffaeb2670921496d25bd23bdee7e52cf39bba65b09c878825` |
| source archive for the Termux recipe | `91be97db876c0c82b9745d75ae3e69a5f929563b6cee7448a95499158bfc9e7f` |

## Expected release layout

These manifests target the published `v0.1.2` assets:

- names are `omnibuild-<version>-<target>.tar.gz` or `.zip`;
- the binary is at the archive root (`omnibuild` or `omnibuild.exe`);
- the macOS and Linux archives include `README.md`, `LICENSE` and `COPYING`.

The generic `omnibuild package` command produces flat version-target archives (`omnibuild-<version>-<target>.tar.gz`/`.zip`
with the binary at the archive root). Before using its output as a package-manager
release, update the manifests,
verifier and workflow together. The verifier inspects the downloaded archives when
`--assets` is supplied.

## Validation

Run the metadata consistency check and shell syntax checks:

```bash
python3 scripts/verify-packaging.py
bash -n packaging/termux/omnibuild/build.sh
bash -n packaging/debian/build-deb.sh
bash -n packaging/apt/build-apt-repo.sh
```

Validate the Ruby formula on a host with Ruby:

```bash
ruby -c packaging/homebrew/omnibuild.rb
```

Validate the Chocolatey XML and Winget YAML on a host with the relevant tools:

```bash
choco pack packaging/chocolatey/omnibuild.nuspec --output-directory dist/packages
winget validate packaging/winget/manifests/m/mukesh-craft/omnibuild/0.1.2
```

`winget validate` is not available on Linux. Use `wingetcreate validate` on Windows
or rely on the submission PR's validation if the local tool is unavailable.

## Debian package and apt repository

Build the `amd64` `.deb` from the linux-x86_64 release archive:

```bash
packaging/debian/build-deb.sh \
  dist/release/omnibuild-0.1.2-linux-x86_64.tar.gz \
  0.1.2 \
  amd64 \
  dist/packages
```

Inspect it:

```bash
dpkg-deb --info dist/packages/omnibuild_0.1.2_amd64.deb
dpkg-deb --contents dist/packages/omnibuild_0.1.2_amd64.deb
```

Install a local file without a repository:

```bash
sudo apt install ./omnibuild_0.1.2_amd64.deb
```

Build an apt repository layout:

```bash
APT_GPG_KEY_ID='<key-id>' \
  packaging/apt/build-apt-repo.sh dist/packages dist/packages/apt-repo stable OmniBuild
```

The output contains `pool/`, `dists/stable/main/binary-amd64/Packages`,
`Packages.gz`, `Release`, `InRelease`, and `Release.gpg` when a key is supplied.
Publish the contents of `apt-repo/` over HTTPS. A client source line would be:

```text
deb [signed-by=/etc/apt/keyrings/omnibuild.gpg] https://example.invalid/omnibuild/ stable main
```

Replace the URL and keyring with the real publication host. Unsigned repositories
must not be documented as normal `apt` sources; if testing one, use
`[trusted=yes]` and label it insecure.

## Termux

`termux/omnibuild/build.sh` is intended to be copied to
`termux-packages/packages/omnibuild/build.sh` in a pull request. It builds from
the `v0.1.2` source tarball with `termux_setup_rust` and installs the binary into
`$TERMUX_PREFIX/bin`.

A self-hosted Termux repository is an alternative, but it must be signed and
documented like any other package source. `pkg install omnibuild` should not be
advertised until either the official recipe or a self-hosted repository is live.

## Homebrew

The formula covers ARM64 and Intel macOS:

```bash
brew install --formula ./packaging/homebrew/omnibuild.rb
```

For a tap, create `mukesh-craft/homebrew-omnibuild`, put the formula at
`Formula/omnibuild.rb`, then users can run:

```bash
brew install mukesh-craft/omnibuild/omnibuild
```

The binary is ad-hoc signed, not Developer ID signed or notarized. Do not claim
notarized macOS distribution.

## Winget

Submit the three files under
`winget/manifests/m/mukesh-craft/omnibuild/0.1.2/` to
`microsoft/winget-pkgs`. The package identifier is `mukesh-craft.omnibuild`.
`wingetcreate` can submit or update the manifests, but the three-file layout here
is the canonical reviewed copy.

After acceptance:

```powershell
winget install --id mukesh-craft.omnibuild --exact
```

## Scoop

Commit `scoop/omnibuild.json` to a bucket repository. For a bucket named
`omnibuild`:

```powershell
scoop bucket add omnibuild https://github.com/mukesh-craft/scoop-bucket
scoop install omnibuild
```

The manifest uses `checkver.github` and `autoupdate`, so future release URLs and
hashes can be updated by Scoop tooling from the release `SHA256SUMS`. Do not
claim `scoop install omnibuild` works until the bucket is published.

## Chocolatey

Build the package on Windows:

```powershell
choco pack packaging/chocolatey/omnibuild.nuspec --output-directory dist/packages
```

The nuspec and install script use the Windows ZIP and its SHA-256. The install
script downloads the archive, verifies the checksum, extracts it, and creates an
`omnibuild` shim.

Publish only after local installation testing:

```powershell
choco push dist/packages/omnibuild.0.1.2.nupkg `
  --source https://push.chocolatey.org/ `
  --api-key $env:CHOCO_API_KEY
```

Chocolatey moderation is external. Do not claim `choco install omnibuild` works
until the package is approved.

## Release workflow

`.github/workflows/packages.yml` is a manual workflow. It downloads a published
release, verifies `SHA256SUMS`, the archive layouts and the Termux source tarball,
builds the `.deb`, apt repository and Chocolatey package, and uploads the generated
files as workflow artifacts. It installs the generated `.deb` and local Homebrew
formula, then runs `omnibuild --version` and `omnibuild doctor`; the Chocolatey job
runs the same smoke checks. The `upload_to_release` input is disabled by default;
when enabled it attaches only the `.deb` and `.nupkg` files to the release. The apt
repository remains a workflow artifact and must be hosted separately.

The workflow does not submit to Termux, Chocolatey, winget, Scoop or Homebrew.
Those actions require external repositories, accounts, API keys or GPG keys and
must be reviewed explicitly.

## External publication checklist

The repository cannot complete these steps without external credentials and review:

1. **Termux `pkg`**: open `termux/termux-packages` PR from `packaging/termux/omnibuild/build.sh`, or publish a signed self-hosted repo and verify `pkg install`.
2. **APT**: run `publish-apt-pages.yml` with `APT_GPG_PRIVATE_KEY`/`APT_GPG_KEY_ID` secrets, enable GitHub Pages, then verify `apt install omnibuild` with the published `signed-by` key.
3. **Homebrew**: publish `mukesh-craft/homebrew-omnibuild` containing `Formula/omnibuild.rb`; replace Intel SHA placeholder after `x86_64-apple-darwin` is released; verify `brew audit`/install on ARM and Intel Macs.
4. **Winget**: replace the ARM64 hash placeholder after a Windows ARM64 asset exists, then submit `packaging/winget/manifests/...` to `microsoft/winget-pkgs`.
5. **Scoop**: publish a bucket with `packaging/scoop/omnibuild.json`; replace ARM64 hash placeholder after release.
6. **Chocolatey**: run `choco push` with an API key; ARM64 is handled by script once a real ARM64 checksum is present.
7. **crates.io**: publish only after the package/license and release process are approved.

For future releases, run `release-assets.yml` to build native Linux glibc x86_64/aarch64, macOS Intel/ARM, and Windows x64/ARM64 assets in the flat `omnibuild-<version>-<target>` layout, then update placeholders and manifests before claiming coverage.
