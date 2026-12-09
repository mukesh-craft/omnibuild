class Omnibuild < Formula
  desc "Local-first build orchestration and artifact verification"
  homepage "https://github.com/mukesh-craft/omnibuild"
  version "0.1.2"
  license :cannot_represent

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-aarch64-apple-darwin.tar.gz"
      sha256 "3dfa884d8fe685ddf9a9df8ed028488f13613062ebddb8ce6c1ad4c7f2d0449c"
    end
    if Hardware::CPU.intel?
      url "https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-x86_64-apple-darwin.tar.gz"
      sha256 "d6fd7487be6fdf60209ebf06649e135b6257f0149c4fbb62f903b71ac53ad743"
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
