class Omnibuild < Formula
  desc "Local-first build orchestration and artifact verification"
  homepage "https://github.com/mukesh-craft/omnibuild"
  version "0.1.2"
  license :cannot_represent

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-aarch64-apple-darwin.tar.gz"
      sha256 "db51f29a5031ec984e878e6e4eee0d1857e072699f48fe0f0e9e298b4214480f"
    end
    if Hardware::CPU.intel?
      url "https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-x86_64-apple-darwin.tar.gz"
      sha256 "8dcdde192b05b7c3f1a4c59a3a276dc59b722dcb0e5e4d896afdb987dea7e16a"
    end
  end

  depends_on :macos

  livecheck do
    url :stable
    strategy :github_latest
  end

  def install
    bin.install "omnibuild"
    doc.install "README.md", "LICENSE", "COPYING"
  end

  test do
    assert_match "omnibuild #{version}", shell_output("#{bin}/omnibuild --version")
    system "#{bin}/omnibuild", "targets"
  end
end
