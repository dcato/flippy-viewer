# Homebrew Cask の雛形。自分の tap（GitHub の <user>/homebrew-tap）の Casks/ に置いて使う。
# <user> と sha256 は、GitHub Release に zip を置いてから埋める:
#   ditto -c -k --keepParent "target/release/bundle/osx/Flippy Viewer.app" flippy-viewer-<version>-arm64.zip
#   shasum -a 256 flippy-viewer-<version>-arm64.zip
cask "flippy-viewer" do
  version "0.1.0"
  sha256 "REPLACE_WITH_SHA256"

  url "https://github.com/<user>/flippy-viewer/releases/download/v#{version}/flippy-viewer-#{version}-arm64.zip"
  name "Flippy Viewer"
  desc "Minimal comic and image viewer with instant page turns"
  homepage "https://github.com/<user>/flippy-viewer"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64

  app "Flippy Viewer.app"

  # 未署名で配るときだけ有効にする（署名・公証済みなら不要）
  # postflight do
  #   system_command "/usr/bin/xattr",
  #                  args: ["-dr", "com.apple.quarantine", "#{appdir}/Flippy Viewer.app"]
  # end

  zap trash: [
    "~/Library/Saved Application State/com.cato.flippy-viewer.savedState",
  ]
end
