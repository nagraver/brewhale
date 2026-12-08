class Whale < Formula
  desc "Rust macOS VPN client with GPUI, routing rules, and Xray TUN"
  homepage "https://github.com/nagraver/whale"
  url "https://github.com/nagraver/whale/releases/download/v0.7.1/whale-0.7.1-macos-arm64.tar.gz"
  version "0.7.1"
  sha256 "d97047b2945245e158682f3825425c689d9be9f4d249730a0af1dd11cbeac76f"

  depends_on arch: :arm64
  depends_on macos: :ventura

  # Preserve the signed application bundle and its executable signatures intact.
  skip_clean "Whale.app"

  def install
    odie "VERSION does not match the formula" if (buildpath/"VERSION").read.strip != version.to_s
    bin.install "bin/whale"
    libexec.install "libexec/whale-helper", "libexec/xray"
    prefix.install "Whale.app"
    bash_completion.install "completions/whale.bash" => "whale"
    zsh_completion.install "completions/_whale"
    fish_completion.install "completions/whale.fish"
    pkgshare.install "licenses", "THIRD-PARTY-NOTICES.txt", "RELEASE.json", "XRAY_VERSION"
    doc.install "README.md"
  end

  def caveats
    <<~EOS
      Open the native application:
        open "#{opt_prefix}/Whale.app"

      CLI commands: whale up, whale down, whale status.
      Settings remain in ~/.config/vctl, or WHALE_HOME when set.
      First connection requests macOS administrator approval to install the helper.
      If Whale requests a helper upgrade, disconnect and install it in Settings.
      Before uninstalling, disconnect and choose Settings > Uninstall service.

      This Apple Silicon release is ad-hoc signed, not notarized by Apple.
    EOS
  end

end
