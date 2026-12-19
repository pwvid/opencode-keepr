# Last update — opencode-keepr v2.0.2 (2026-12-19)

Pekerjaan terakhir yang dilakukan: jalur proxy WARP dibuat fail-closed di
kedua scope dan tampilan Settings dibuat jujur di install Rune, dirilis
sebagai **v2.0.2**. Wordmark di Rune tetap tidak didukung (keputusan
pemilik proyek: jalur plugin ditunda/dibatalkan).

- Commit: `632004f` — "Fail closed proxy fallbacks and fix brand UI on Rune, bump to v2.0.2"
- Tag: `opencode-keepr-v2.0.2`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.2

## Masalah

1. Di App-Only, host non-`opencode.ai/.com` jatuh ke koneksi direct (IP
   asli) bila SOCKS WARP down; di Whole-PC/TUN, socket yang gagal di-pin
   ke adapter WARP juga jatuh ke direct untuk host OpenCode.
2. Guard anti-bocor hanya berlaku bila trace terakhir membuktikan leak
   dalam 120 detik; record basi lolos tanpa bukti apa pun.
3. Toggle wordmark dan hide free-limit card di Settings tampak berfungsi
   di Rune, padahal patch-nya no-op senyap dan notice-nya menyesatkan
   ("already up to date"). Semua notice (termasuk error) tampil sama
   persis dan hilang dalam 6 detik; switch tidak bisa dioperasikan dari
   keyboard.

## Perubahan

- `src/proxy.rs` — `open_upstream` fail-closed untuk semua host
  non-loopback di kedua scope; keputusan rute diekstrak ke
  `route_decision()` murni (SOCKS → pinned → FailClosed). Gate baru:
  wajib ada trace keeper segar (≤120 dtk, `warp=on/plus`) sebelum trafik
  dikirim, dengan satu kali refresh sinkron `warp::egress_ip(scope, 10)`
  bila hilang/basi. Saat keeper di-pause, gate lama (blokir hanya bila
  terbukti leak) yang berlaku.
- `src/core/egress.rs` — `path_proven()` + helper murni `proven()`.
- `src/desktop_brand.rs` — varian `Sync::Unsupported` untuk install Rune
  (sebelumnya `Ok` senyap); `keeper.rs`, `main.rs`, `app.rs` menangani
  varian ini.
- `src/monitor.rs` — `Snapshot` membawa `desktop_kind`.
- `src/app.rs` — switch brand di-disable di Rune (atau bila Desktop tak
  ditemukan) dengan penjelasan; notice error berwarna RED dan bertahan
  15 dtk (info tetap MUTED 6 dtk) lewat `UiEvent::NoticeError`;
  switch custom mendukung fokus Tab, Space/Enter, ring fokus, dan state
  disabled. Render GUI lain tidak berubah.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (63 lolos,
  4 ignored — termasuk test matriks `route_decision`, `proven`, expiry
  notice, dan toggle switch), `cargo build --release` bersih.
- Live smoke test proxy (`--ignored`) lolos, termasuk jalur refresh
  deterministik: record trace dihapus di `LOCALAPPDATA` temp, proxy
  me-refresh sendiri, menulis `warp=on`, lalu tembus.
- Binary rilis: `--desktop-sync`/`--desktop-restore` melaporkan
  Unsupported dengan benar di install Rune (exit 0), `--doctor` exit 0.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`9aecaa23…f39179`). Catatan rilis GitHub berisi
  ringkasan CHANGELOG 2.0.2.

## Belum dilakukan

- Scope Whole-PC/TUN belum di-switch live untuk pengujian langsung;
  cabangnya terverifikasi lewat matriks keputusan + kode.
- Binary terinstall lokal masih 2.0.1; ambil 2.0.2 via
  `opencode-keepr --self-update` bila diinginkan.
