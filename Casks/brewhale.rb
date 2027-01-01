cask "brewhale" do
  version "0.10.1"
  sha256 "39a3bc4afb9d54f29e0cd1b4ce7eaca461eb89cc800780ea9d8fdb656b757959"

  url "https://github.com/nagraver/brewhale/releases/download/v#{version}/brewhale-#{version}-macos-arm64.tar.gz"
  name "Brewhale"
  desc "VPN client with routing rules and subscription management"
  homepage "https://github.com/nagraver/brewhale"

  depends_on arch: :arm64
  depends_on macos: ">= :ventura"

  app "brewhale-#{version}-macos-arm64/Brewhale.app"
  binary "#{appdir}/Brewhale.app/Contents/Helpers/brewhale"

  uninstall quit: "io.github.nagraver.brewhale"

  caveats <<~EOS
    Before removing Brewhale, choose Settings > Uninstall service.
    Updates preserve the running VPN and your profile.
    This build is ad-hoc signed and has not been notarized by Apple.
  EOS
end
