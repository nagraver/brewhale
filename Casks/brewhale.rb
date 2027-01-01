cask "brewhale" do
  version "0.11.0"
  sha256 "37a83d0c027561a74e9615db168717bc374d1890c37eac939a3df843d0f282fa"

  url "https://github.com/nagraver/brewhale/releases/download/v#{version}/Brewhale-#{version}-macos-arm64.zip"
  name "Brewhale"
  desc "VPN client with routing rules and subscription management"
  homepage "https://github.com/nagraver/brewhale"

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Brewhale.app"
  binary "#{appdir}/Brewhale.app/Contents/Helpers/brewhale"
  bash_completion "#{appdir}/Brewhale.app/Contents/Resources/completions/brewhale.bash"
  fish_completion "#{appdir}/Brewhale.app/Contents/Resources/completions/brewhale.fish"
  zsh_completion "#{appdir}/Brewhale.app/Contents/Resources/completions/_brewhale"

  uninstall quit: "io.github.nagraver.brewhale"

  caveats <<~EOS
    Open Brewhale.app and connect to install or update the system service.
    Before removing Brewhale, choose Settings > Uninstall service.
    This build is ad-hoc signed and has not been notarized by Apple.
  EOS
end
