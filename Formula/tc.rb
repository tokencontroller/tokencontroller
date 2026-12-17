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
      sha256 "c168f9c1bd0b18221a069d25780a8cc8ef07107aa1417080e6e2be77ffbf71ff"
    end
    on_intel do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-x86_64-apple-darwin.tar.gz"
      sha256 "cd03f8b0ad2e5aae891887512de430e0e0dbfe35773d2888846b9835696828e5"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "df08f20560e785dad0ff04c47a4719a3b6514baa182ed00117e96f02dc890922"
    end
    on_intel do
      url "https://github.com/tokencontroller/tokencontroller/releases/download/v1.0.0/tc-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "7aeb5ede9e1964499b51c03c7f401f5de076d754418b6220d24f419519af692c"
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
