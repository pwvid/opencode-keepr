# Changelog

All notable changes to opencode-keepr are documented here.

## [2.1.1] - 2026-12-29

### Fixed
- **Psiphon now uses the right proxy port (18121) and says so when it
  cannot start.** 2.1.0 guessed port 1194 — not the Psiphon core's
  configured port in the Infinite engine (18121) — so the tunnel
  probe and forwarding never agreed with the core that was spawned.
  Starting/rotating Psiphon now also reports the exact failure (core
  not found, didn't connect in 60 s, …) in the dashboard and keeper
  log instead of silently leaving the WARP status on screen, and the
  snapshot reads its connected state from the Psiphon probe itself.

## [2.1.0] - 2026-12-29

### Added
- **Psiphon egress mode.** A third egress alongside WARP app-only and
  whole-PC: OpenCode traffic goes through the Psiphon core's local
  HTTP proxy instead of WARP. keepr does not bundle the core — it uses
  the official Psiphon app's running proxy when there is one, else your
  own `psiphon-tunnel-core.exe` from the usual install folders, PATH,
  or `OPENCODE_PSIPHON_CORE`. Get a new IP rotates to a new region;
  the IP probe and auto-resume work unchanged. Adopted from OpenCode
  Infinite's `engine/psiphon.rs`.

### Changed
- **Status tab starts with the Connection card.** Egress choice
  (WARP app-only / whole-PC / Psiphon), Get a new IP, and Stop
  OpenCode backend now sit together at the top — the actions used
  every day — with Launch Desktop / Launch CLI right below them and
  the read-only cards after. The egress picker on the Protection tab
  is the same control, so both tabs always agree.

## [2.0.11] - 2026-12-29

### Fixed
- **WARP is no longer full-reset on every keeper tick.** The 45-second
  tick ran a complete tunnel reset (endpoint reset + rotate-keys)
  whenever one status check read disconnected, so a flapping tunnel
  was reset back-to-back — sometimes several times in minutes — which
  can leave registration half-reset (WARP then asks to accept its
  terms again). Full resets are now throttled to one per five
  minutes; other ticks only try a plain reconnect. Manual "Get a new
  IP" and the leak repair path are unchanged.

## [2.0.10] - 2026-12-29

### Fixed
- **Duplicate keepers can no longer run side by side.** The worker
  mutexes used the `Local\` namespace, which is per Windows session:
  a keeper from the sign-in task and one from the GUI each acquired
  their own copy, so both ran — one log-spamming proxy bind failures
  (port 41987) every few seconds while both double-repaired WARP,
  which looked like repeated connect/disconnect. The mutexes now use
  `Global\`, and a keeper whose proxy port is already held by another
  opencode-keepr process exits cleanly instead of retrying forever.

## [2.0.9] - 2026-12-28

### Fixed
- **Dashboard no longer sticks on "Fixing the free limit".** The
  hidden IP-probe test chat (archived) entered the guard's pending
  set when its first probe hit the limit, and nothing ever removed
  it, so the status stayed amber long after the user's chats were
  resumed. Archived chats are now filtered out when pending is
  recorded and when it is counted, so the dashboard shows
  "Everything is working" once real chats are through.

## [2.0.8] - 2026-12-28

### Fixed
- **The Rune wordmark overlay actually renders now.** The 2.0.6 GUI
  plugin used a guessed entry shape (`export default function init`
  plus `view.ui`), neither of which the desktop host provides, so the
  plugin never drew anything: `defineWindow` and
  `require("@opencode/ui")` are the real entry/UI APIs. The installed
  plugin folder is refreshed on the next sync.

## [2.0.7] - 2026-12-28

### Fixed
- **Rotation is no longer skipped for free-tier chats.** The 2.0.6
  refusal gate treated every `opencode/...` model as the anonymous
  free tier whose limit no address can move, so the guard stopped
  rotating entirely and chats sat on the limit card until the daily
  reset. That gate is removed; walls rotate again as before, with the
  IP probe (2.0.6) as the only pre-resume check.

## [2.0.6] - 2026-12-28

### Added
- **opencode-keepr wordmark on the Rune desktop.** The Rune shell has no
  `app.asar` to patch, so the wordmark is now drawn by a small GUI
  plugin installed into OpenCode's plugins folder: on the new-session
  page a background-colored strip covers OpenCode's own wordmark and
  the keepr wordmark is drawn in its place. The Electron desktop keeps
  using the asar patch; the free-limit card switch remains
  Electron-only. Adopted from OpenHop's `oc_plugin` overlay pattern.
- **IP probe before resuming chats.** After a rotation, a hidden test
  chat (sent through the same proxy path, never shown in the chat
  list) answers first. If the fresh address is already spent, it is
  blacklisted and rotation continues without sending "continue" to
  the user's chats, so they don't collect a stack of them. An
  inconclusive probe falls back to today's behavior.
- **Refusals are classified before rotating.** A refusal on
  OpenCode's anonymous free tier can't be moved by a new address, so
  the guard now leaves those chats alone instead of spinning through
  the pool; network-scoped refusals rotate right away. Adopted from
  opencode-hop's refusal handling.

## [2.0.5] - 2026-12-20

### Changed
- **One place to launch OpenCode.** The Setup tab's "Start OpenCode"
  card duplicated the Status tab's Launch Desktop / Launch CLI buttons
  exactly (same handlers; the "protected" wording was wrong whenever
  protection was off), so the card is removed. The
  "Stop OpenCode backend" button (new in 2.0.4) moves with them: the
  Status action row is now Launch Desktop | Launch CLI |
  Stop OpenCode backend | Get a new IP.

## [2.0.4] - 2026-12-20

### Added
- **"Stop OpenCode backend" button (Setup tab) and `--stop-backend`
  flag.** Both OpenCode Desktop builds share one background service
  (`serve --service` on `service.json`'s port), so switching between
  them meant hunting the backend down in Task Manager. This stops it
  gracefully via the official `service stop` (falling back to ending
  the owning `opencode-cli` process only if the port stays busy) and
  reports success only once the port is actually free. The keepr
  proxy (41987) is never touched.

## [2.0.3] - 2026-12-20

### Fixed
- **Auto-resume works on the Rune desktop again.** Since the v2.0.1
  layout sync, `find_cli()` returns the install-root `opencode-cli.exe`,
  but `is_desktop_binary()` classified every `opencode-cli.exe` inside a
  Desktop folder as a desktop binary — so auto-resume bailed with
  "OpenCode Desktop was selected instead of the CLI" on every attempt
  and chats were never continued automatically after an IP rotation
  (the same check also kept `service set env` from using that CLI). The
  CLI sibling is the real CLI and is no longer flagged; only the GUI
  launchers are.

## [2.0.2-b1] - 2026-12-20

### Fixed
- **The app reopens after a successful update.** The swap helper now
  relaunches the new binary once it is in place (and the update lock is
  cleared) instead of only restarting the background tasks and leaving
  the window closed. Applies to both Settings > Install update and
  `--self-update`.
- **Build suffixes compare newer than their base release.**
  `2.0.2-b1` is now correctly offered as an update to `2.0.2` installs
  (it previously compared equal), while staying below `2.0.3`.

### Changed
- The sidebar header now reads `v2.0.2-b1 · by latiefahmad`.

## [2.0.2] - 2026-12-19

### Fixed
- **The local proxy no longer falls back to a direct connection.** In
  app-only mode, hosts other than `opencode.ai/.com` used to go out with the
  real IP when WARP's SOCKS proxy was down; in whole-PC mode an unpinned
  direct socket could carry OpenCode traffic when pinning to the WARP
  adapter failed. Traffic through the proxy now fails closed in both
  scopes until WARP is reachable again (loopback stays direct).
- **A stale WARP trace blocks instead of passing.** The proxy now requires
  a fresh keeper trace (≤120 s) proving `warp=on/plus` before sending
  traffic out, refreshing the trace once when it is missing or stale.
  While the keeper is paused, only a record that positively proves a leak
  blocks traffic, as before.

- **Desktop brand switches say when they don't apply.** On the Rune
  desktop (upstream v2.6.2+, no `app.asar`) the wordmark and free-limit
  card switches are now disabled with an explanation instead of looking
  functional; `--desktop-sync`/`--desktop-restore` report the same
  instead of a silent "already up to date". They still work on the
  classic Electron desktop.
- **Error notices are distinguishable.** Failures (`Couldn't…`, failed
  updates, WARP not found, and the like) now show in red and stay up for
  15 s instead of fading with the info notices after 6 s.
- **Switches work from the keyboard.** Custom switches take Tab focus,
  toggle with Space/Enter, and show a focus ring; disabled switches are
  skipped.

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
