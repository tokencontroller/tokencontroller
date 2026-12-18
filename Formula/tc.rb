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
      sha256 "04df9f3fde74a814178b750f05497bd04be5ece5c80a498e9af348008b5b5299"
    end
    on_intel do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-x86_64-apple-darwin.tar.gz"
      sha256 "6f2961676ed62c022b01e3b4f38412ad21440e881e85fca8e2164321b171abaf"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "4ab3b98275b435cf690582daa5a1e1bc475330504a5e4cf71dc2fb272ebf5434"
    end
    on_intel do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "2c3da5198c00d2a53cc17d7bfc8a3dcba16b5ed834c9240eb6c2c3f663bb3a5b"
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
