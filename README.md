# opencode-keepr

A native Windows control center for [OpenCode](https://opencode.ai) that keeps
traffic on Cloudflare WARP, rotates to a fresh address when the free limit is
reached, and can continue interrupted chats automatically.

One executable. No WebView2, no browser shell, and no managed runtime.

## What it does

- **WARP-only routing.** OpenCode traffic leaves through Cloudflare WARP in
  app-only mode or whole-PC mode. OpenCode hosts never fall back to your own
  connection.
- **Local proxy.** The keeper serves an HTTP/CONNECT proxy on
  `127.0.0.1:41987` and keeps the WARP tunnel alive.
- **Free-limit guard.** The guard watches OpenCode's log. When the free limit
  appears, it rotates the WARP `/64`, waits for a usable address, clears the
  stale free-limit rows, and optionally resumes the affected chats.
- **Auto-continue.** A visible switch and status on the Protection page. When
  it is off, chats stay stopped until you type `continue`.
- **Manual hop.** Get a new WARP address immediately from the window, tray, or
  `opencode-keepr --hop`.
- **Desktop launcher.** `--lane` starts OpenCode through an ephemeral local
  proxy. The optional Desktop patch restores the opencode-keepr wordmark and
  hides the free-limit card, with a byte-exact backup and restore.
- **Setup and Troubleshoot.** Real checks for WARP, the proxy port, the
  installed copy, command shims, PATH, sign-in tasks, workers and Desktop
  wiring, each with an automatic fix where one is safe.
- **Tray and status.** Tray IP feedback, protected launch, master off/on, and a
  monochrome window with colored status dots only.

## Requirements

- Windows 10 or 11, x64.
- Cloudflare WARP installed and signed in.
- OpenCode CLI and/or OpenCode Desktop.
- To build: Rust 1.85 or newer with the MSVC toolchain.

## Install

Download `opencode-keepr.exe` from the latest release and run it. Setup and
Troubleshoot are in the window.

For a full install with command shims, PATH and sign-in tasks:

```powershell
.\install.ps1
```

The installer copies the binary to `%LOCALAPPDATA%\opencode-keepr\bin`, writes
the `opencode` / `opencode-keepr` shims, adds that folder to the user PATH,
registers the keeper and guard tasks, starts background protection and runs
`--doctor`.

Build from source first, then install without rebuilding:

```powershell
cargo build --release --locked
.\install.ps1 -SkipBuild
```

## Commands

| Command | Purpose |
| --- | --- |
| `opencode-keepr` | Open the control center |
| `opencode-keepr --worker keeper` | Run the proxy and WARP keeper |
| `opencode-keepr --worker guard` | Run the free-limit guard |
| `opencode-keepr --hop` | Rotate the WARP address once |
| `opencode-keepr --lane ...` | Launch OpenCode through the local proxy |
| `opencode-keepr --desktop-sync` | Apply the Desktop wordmark/limit patch |
| `opencode-keepr --desktop-restore` | Remove the Desktop patch |
| `opencode-keepr --doctor` | Check the environment |
| `opencode-keepr --check-update` | Check for a newer release |
| `opencode-keepr --self-update` | Download, verify and install the latest release |
| `opencode-keepr --version` | Print the version |

## Data

Everything lives in `%LOCALAPPDATA%\opencode-keepr`:

- `app_settings.json` - UI and protection settings
- `guard\state.json`, `guard\guard.log` - guard state and history
- `keeper\keeper.log`, `keeper\heartbeat.txt` - keeper health
- `lane\` - egress mode, pause markers and lane state
- `desktop_backup\` - byte-exact OpenCode Desktop backup

Uninstall with `.\uninstall.ps1`. Use `-KeepData` to keep settings and logs, or
`-KeepDesktopLook` to leave the Desktop patch in place.

## How it fits together

The GUI, keeper and guard are separate processes from one binary. The GUI reads
status and sends actions; the keeper owns WARP and the proxy; the guard owns
rotation, pacing and auto-continue. Named mutexes and scheduled tasks make sure
only one of each role runs.

The proxy binds loopback only. App-only mode forwards through WARP's local
SOCKS5 proxy on port 40000; whole-PC mode uses the WARP adapter's IPv6 address.
The guard rotates the WARP `/64` through `warp-cli`, checks the new egress
address against Cloudflare's trace endpoint, and records failures so a bad
address is not reused.

## Updates and fallback model

The app can update itself from GitHub releases. Settings > About can check
for a newer release, download it, verify its SHA-256 against the published
`SHA256SUMS.txt`, and swap the binary in place (background workers restart;
a `.bak` copy of the previous binary is kept for rollback). The same flow is
available from the terminal with `--check-update` and `--self-update`.

If no fresh WARP address can be found after several rotations, the guard can
continue a stuck chat once on an optional fallback model (`provider/model` in
Protection > Auto-continue, or the `OPENCODE_KEEPR_FALLBACK_MODEL`
environment variable). It is off unless set, and each chat gets at most one
fallback attempt per stuck episode.

Token totals (input + output + reasoning, cache excluded) are read from
OpenCode's database and shown with your work stats on the Status page.
Per-address token counts in the Spent addresses card are credited at hop
time.

## Development

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
```

GitHub Actions runs the same checks on Windows. Pushing a tag such as
`opencode-keepr-v1.0.0` builds the release binary, writes `SHA256SUMS.txt`, and
attaches both files to the GitHub release.

## License

MIT. See [LICENSE](LICENSE).
