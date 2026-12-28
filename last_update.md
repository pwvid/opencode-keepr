# Last update — opencode-keepr v2.0.6 (2026-12-28)

Pekerjaan terakhir yang dilakukan: tiga adopsi dari upstream
(Infinite plugin + OpenHop + opencode-hop) dirilis sebagai
**v2.0.6** — wordmark overlay untuk Rune, IP probe sebelum resume,
dan klasifikasi refusal per kelas.

- Commit fitur: `e73ebf6` — "Add Rune wordmark overlay, IP probe and refusal classification, bump to v2.0.6"
- Tag: `opencode-keepr-v2.0.6`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.6

## Perubahan

- `src/desktop_brand.rs` — Jalur Rune: plugin GUI Psychoscript
  (contract 1.21) ditulis ke `~/.config/opencode/plugins/opencode-keepr/`;
  slot `composer.before` menutupi wordmark asli dengan strip
  `bg-base` dan menggambar wordmark keepr (SVG dari `wordmark_svgs()`
  yang sudah ada), pola adopsi dari OpenHop `oc_plugin.py`. Folder
  hanya ditulis/dihapus bila kosong atau bermarker keepr. Electron
  tetap patch asar; switch free-limit card tetap Electron-only.
- `src/core/ip_probe.rs` (baru) + `src/guard.rs` — Setelah rotasi
  berhasil, chat uji tersembunyi (`--archived`, folder `guard/ip-test`,
  model sama, lewat proxy keepr yang sama) menjawab dulu sebelum
  `dispatch_auto_resume`. `Spent` → prefix baru di-blacklist dan
  `probe_spent` dipasang, pending utuh (mesin status lama yang
  menggerakkan hop berikutnya), chat user tidak disentuh.
  `Works`/`Unknown` → resume seperti sebelumnya. Deteksi “back at”
  sama antar dua IP → chat uji dibuang. Porting dari `ip_probe.py`.
- `src/core/refusal.rs` (baru) + `src/guard.rs` — Klasifikasi refusal
  dari model + teks error DB: tier `opencode/*` (free anonim) tidak
  lagi di-spin (dibiarkan sampai reset harian), network-scoped
  langsung rotasi, provider-requested di-cap 2 menit (helper
  `cap_provider_wait`). Adopsi dari opencode-hop (2.4.5/2.3.5).
- `Cargo.toml`/`Cargo.lock` — versi `2.0.6`; `CHANGELOG.md` entri
  2.0.6. Catatan rilis GitHub berisi ringkasan yang sama; bukan
  prerelease dan `/releases/latest` menunjuk v2.0.6.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (73 lolos,
  4 ignored — termasuk test isi plugin hasil generate, parser
  `last seq`/verdict/fresh-limit di probe, dan klasifikasi refusal),
  `cargo build --release` bersih; binary melaporkan `opencode-keepr 2.0.6`.
- Binary rilis `--desktop-sync` melaporkan plugin overlay Rune
  terpasang (exit 0) dan folder plugin terverifikasi isinya di disk.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`15b6586d…a85462`).
- **Belum terverifikasi live**: tampilan overlay di jendela Rune dan
  perilaku probe saat pool jenuh — keduanya perlu diamati di Desktop
  dan guard.log setelah self-update ke 2.0.6.

## Belum dilakukan

- Binary terinstall lokal masih 2.0.5; ambil 2.0.6 via
  `opencode-keepr --self-update` bila diinginkan.
