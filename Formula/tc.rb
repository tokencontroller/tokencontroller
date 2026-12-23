# Written by .github/workflows/release.yml from apps/cli/packaging/release.py.
# brew tap tokencontroller/tap https://github.com/tokencontroller/tokencontroller
# brew install tc
class Tc < Formula
  desc "Cost accounting for AI agents: reads session files, tags and submits sessions"
  homepage "https://docs.tokencontroller.com/collect/cli"
  version "1.0.0"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-aarch64-apple-darwin.tar.gz"
      sha256 "6010f2a9ba2c9c7995155dd04d77674244d067894e92541501f73be34805bba9"
    end
    on_intel do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-x86_64-apple-darwin.tar.gz"
      sha256 "37d958bd9a2ad1f01614c4d7a0a2e3d22c1e8a21efc66e7d238d880d2a9a3c4d"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "8416141c6461368762b666de08b9b66f350669f4df26cfa42d45a800dd67f709"
    end
    on_intel do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "be3c10f6027e770ad4ee3859d3c179f389606d60544c917f97a56eae8d420ae7"
    end
  end

  head do
    url "https://github.com/tokencontroller/tokencontroller.git", branch: "main"
    depends_on "rust" => :build
  end

  def install
    if build.head?
      system "cargo", "install", *std_cargo_args(path: "apps/cli")
    else
      bin.install "tc"
    end
  end

  test do
    assert_match "tc ", shell_output("#{bin}/tc --version")
  end
end
