# Last update — opencode-keepr v2.0.8 (2026-12-28)

Pekerjaan terakhir yang dilakukan: plugin wordmark Rune diperbaiki
memakai API entry/UI yang sebenarnya, dirilis sebagai **v2.0.8**.
Verifikasi live 2.0.7 pada hari yang sama membuktikan gerbang
free-tier sudah mati, IP probe bekerja dua verdict, dan auto-resume
terkirim ke dua chat.

- Commit: `3468dbe` — "Fix Rune wordmark plugin entry to defineWindow/@opencode/ui, bump to v2.0.8"
- Tag: `opencode-keepr-v2.0.8`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.8

## Masalah

Plugin wordmark 2.0.6 tidak pernah me-render: entry
`export default function init(ctx)` dan akses `view.ui` bukan API
host Desktop. Menurut referensi resmi (contract 1.22/1.23), entry
window-half adalah `plugin.defineWindow((ctx) => ...)` dari
`@opencode/plugin`, dan node UI dibangun dari
`require("@opencode/ui")` — bukan properti view render. Plugin lama
terinstall diam-diam dan gagal tanpa error load yang terlihat.

## Perubahan

- `src/desktop_brand.rs` — Template `init.js` memakai
  `require("@opencode/plugin")` + `defineWindow` dan
  `require("@opencode/ui")`; `Images.FromSvg` tetap dipakai untuk
  SVG wordmark. Test generate ditambah assert
  `defineWindow`, `require("@opencode/ui")`, dan ketiadaan `view.ui`.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.8`; `CHANGELOG.md` entri
  2.0.8. Catatan rilis GitHub berisi ringkasan yang sama; bukan
  prerelease dan `/releases/latest` menunjuk v2.0.8.

## Verifikasi

- Live 2.0.7 (sebelum perbaikan ini): sejak guard restart 15:44,
  tidak ada lagi baris gerbang free-tier; urutan
  `rotated #110` → `[ip-probe] spent` → `rotated #111` →
  `[ip-probe] works` → continue terkirim dan tiba di 2 chat.
  Baris probe `spent` terverifikasi dari DB (error
  `provider.free-limit` sungguhan pada chat uji, retryAfterMs
  4.002.000), dan `works` dari baris assistant tanpa error —
  bukan false positive.
- `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`
  (69 lolos, 4 ignored), `cargo build --release` bersih; binary
  melaporkan `opencode-keepr 2.0.8`.
- `--desktop-sync` binary rilis memasang ulang plugin (folder
  `~/.config/opencode/plugins/opencode-keepr/` berisi entry baru),
  dan tidak ada error load plugin keepr di log OpenCode (yang gagal
  hanya plugin lain yang tidak terkait).
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`91aee1e9…3ec5ea`).
- **Belum terverifikasi visual**: overlay wordmark di jendela Rune
  hanya bisa dipastikan dengan membuka halaman new-session —
  lakukan setelah self-update ke 2.0.8.

## Belum dilakukan

- Binary terinstall lokal masih 2.0.7 (folder plugin sudah diperbarui
  oleh binary rilis 2.0.8 di atas); ambil 2.0.8 via
  `opencode-keepr --self-update` bila diinginkan.
