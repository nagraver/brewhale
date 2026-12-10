class Brewhale < Formula
  desc "Rust macOS VPN client with GPUI, routing rules, and Xray TUN"
  homepage "https://github.com/nagraver/brewhale"
  url "https://github.com/nagraver/brewhale/releases/download/v0.7.9/brewhale-0.7.9-macos-arm64.tar.gz"
  version "0.7.9"
  sha256 "f340be125170a7c58fca29b50ac022ea94e72c8161afa5ddd2d0cddb7f90d9b4"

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
