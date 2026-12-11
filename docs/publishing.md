# Packaging and publishing

How OmniBuild's release packages are built, tested and published. For installing OmniBuild itself, see [Quick start](../README.md#quick-start); for release provenance and self-hosting, see [architecture.md](architecture.md#releases-and-self-hosting).

## Package-manager packaging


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
