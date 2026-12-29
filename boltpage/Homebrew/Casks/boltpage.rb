cask "boltpage" do
  version "3.2.3"

  name "BoltPage"
  desc "Fast, lightweight Markdown viewer and editor"
  homepage "https://github.com/Silverfell/BoltPage"

  on_arm do
    url "https://github.com/Silverfell/BoltPage/releases/download/v#{version}/BoltPage-#{version}-arm64.dmg"
    sha256 "dea8fabc1a86b6cd15ca71a18a1106e3057dae703677f79213ad91f91fb13bcb"
  end

  on_intel do
    url "https://github.com/Silverfell/BoltPage/releases/download/v#{version}/BoltPage-#{version}-x64.dmg"
    sha256 "0a65e8d0bafb3810a4dbe6c62925043b289822b2013fcb895ae16e8b19ada709"
  end

  auto_updates false

  # No `depends_on macos:`: Homebrew rejects a minimum as old as the app's 10.13
  # (tauri.conf.json bundle.macOS.minimumSystemVersion).
  app "BoltPage.app"

  binary "#{appdir}/BoltPage.app/Contents/MacOS/BoltPage", target: "boltpage"

  zap trash: [
    "~/Library/Application Support/BoltPage",
    "~/Library/Application Support/com.dpm.boltpage",
    "~/Library/Application Support/com.dpm.boltpage/.boltpage.dat",
    "~/Library/Preferences/com.dpm.boltpage.plist",
    "~/Library/Saved Application State/com.dpm.boltpage.savedState",
    "~/Library/Logs/BoltPage",
  ]
end
