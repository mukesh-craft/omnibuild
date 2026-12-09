class Omnibuild < Formula
  desc "Local-first build orchestration and artifact verification"
  homepage "https://github.com/mukesh-craft/omnibuild"
  version "0.1.2"
  license :cannot_represent

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-aarch64-apple-darwin.tar.gz"
      sha256 "5333ca597008d8fa9bd349de1a83ee4282b2e2a71cfed9a02397ca1e9ff053c4"
    end
    if Hardware::CPU.intel?
      url "https://github.com/mukesh-craft/omnibuild/releases/download/v0.1.2/omnibuild-0.1.2-x86_64-apple-darwin.tar.gz"
      sha256 "e9170990adc5032e788b4ef6c55254f1024bb87987f9c8e280ccacca06f392ce"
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
