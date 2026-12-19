# Changelog

All notable changes to opencode-keepr are documented here.

## [2.0.1] - 2026-12-19

### Fixed
- **OpenCode Desktop (upstream v2.6.2+) is detected again.** Upstream
  replaced the Electron desktop with a Rune shell
  (`opencode-desktop.exe` launcher + `opencode-desktop.dll`, CLI in the
  install root, no `app.asar`). opencode-keepr now recognizes that layout
  alongside older Electron installs, so Launch Desktop, the
  `opencode-desktop` shim and pre-launch validation work again instead of
  reporting "OpenCode Desktop was not found on this computer."
- The separate "OpenCode Rune" app is never mistaken for upstream Desktop.

### Changed
- The wordmark / free-limit-card patch is Electron-only and now skips
  silently on Rune-shell installs (it still applies to older Electron
  installs).
- All Desktop/CLI detection now shares one layout definition
  (`find_desktop_install`, `is_desktop_binary`); the Desktop launcher is
  never resolved as the CLI.
