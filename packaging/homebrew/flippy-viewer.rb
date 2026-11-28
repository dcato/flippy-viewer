# Homebrew Cask。scripts/release.sh が version と sha256 を書き換えて tap（dcato/homebrew-tap）に置く。
# ここを直接編集した場合も、次のリリースで tap に反映される。
cask "flippy-viewer" do
  version "0.1.0"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"

  url "https://github.com/dcato/flippy-viewer/releases/download/v#{version}/flippy-viewer-#{version}-arm64.zip"
  name "Flippy Viewer"
  desc "Minimal comic and image viewer with instant page turns"
  homepage "https://github.com/dcato/flippy-viewer"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64

  app "Flippy Viewer.app"

  # Developer ID の署名と公証をしていない（ad-hoc 署名のみ）ので、ダウンロード時に付く quarantine 属性を外す。
  # これが無いと Gatekeeper に「開けません」と止められる。
  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Flippy Viewer.app"]
  end

  zap trash: [
    "~/Library/Saved Application State/com.cato.flippy-viewer.savedState",
  ]
end
