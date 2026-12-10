class Brewhale < Formula
  desc "Rust macOS VPN client with GPUI, routing rules, and Xray TUN"
  homepage "https://github.com/nagraver/brewhale"
  url "https://github.com/nagraver/brewhale/releases/download/v0.7.11/brewhale-0.7.11-macos-arm64.tar.gz"
  version "0.7.11"
  sha256 "6e4ecbe5cd31743b4f873bf0d99026792549748edc1ee5ad9debf1e011e1afad"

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
      Profiles use ~/.config/brewhale, or BREWHALE_HOME when set.
      Profiles in ~/.config/vctl require a one-time migration; see README.
      First connection requests macOS administrator approval to install the helper.
      If Brewhale requests a helper upgrade, disconnect and install it in Settings.
      Before uninstalling, disconnect and choose Settings > Uninstall service.

      This Apple Silicon release is ad-hoc signed, not notarized by Apple.
    EOS
  end

end
