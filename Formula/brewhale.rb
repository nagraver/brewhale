class Brewhale < Formula
  desc "Rust macOS VPN client with GPUI, routing rules, and Xray TUN"
  homepage "https://github.com/nagraver/brewhale"
  url "https://github.com/nagraver/brewhale/releases/download/v0.7.6/brewhale-0.7.6-macos-arm64.tar.gz"
  version "0.7.6"
  sha256 "b7858d3e0acdaa2832f1de02d9356c657d0447e2b62517c9e2f7018b263603dd"

  depends_on arch: :arm64
  depends_on macos: :ventura

  # Preserve the signed application bundle and its executable signatures intact.
  skip_clean "Brewhale.app"

  def install
    odie "VERSION does not match the formula" if (buildpath/"VERSION").read.strip != version.to_s
    bin.install "bin/brewhale"
    libexec.install "libexec/brewhale-helper", "libexec/xray"
    prefix.install "Brewhale.app"
    bash_completion.install "completions/brewhale.bash" => "brewhale"
    zsh_completion.install "completions/_brewhale"
    fish_completion.install "completions/brewhale.fish"
    pkgshare.install "licenses", "THIRD-PARTY-NOTICES.txt", "RELEASE.json", "XRAY_VERSION"
    doc.install "README.md"
  end

  def caveats
    <<~EOS
      Open the native application:
        open "#{opt_prefix}/Brewhale.app"

      CLI commands: brewhale up, brewhale down, brewhale status.
      New profiles use ~/.config/brewhale, or BREWHALE_HOME when set.
      Existing profiles are detected automatically in their previous location.
      First connection requests macOS administrator approval to install the helper.
      If Brewhale requests a helper upgrade, disconnect and install it in Settings.
      Before uninstalling, disconnect and choose Settings > Uninstall service.

      This Apple Silicon release is ad-hoc signed, not notarized by Apple.
    EOS
  end

end
