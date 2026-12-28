# Last update — opencode-keepr v2.0.7 (2026-12-28)

Pekerjaan terakhir yang dilakukan: gerbang klasifikasi refusal
free-tier dari v2.0.6 dicabut karena memblokir rotasi sama sekali,
dirilis sebagai **v2.0.7**. Wordmark overlay Rune dan IP probe dari
2.0.6 tidak berubah dan tetap aktif.

- Commit: `4df398c` — "Remove free-tier refusal gate blocking rotation, bump to v2.0.7"
- Tag: `opencode-keepr-v2.0.7`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.7

## Masalah

Di v2.0.6, klasifikasi refusal menganggap semua model `opencode/*`
sebagai tier gratis anonim yang tidak bisa digerakkan alamat baru,
sehingga guard melewatkan rotasi sama sekali (“leaving it until the
daily reset”) pada setiap wall. Akibatnya pindah sesi selalu mentok
di kartu “You've used today's free messages”, dan Stop OpenCode
backend tidak berpengaruh karena tidak ada rotasi yang menunggu
dijalankan. Terlihat berulang di guard.log sejak 2.0.6 terpasang
(2026-12-28 15:24 dst).

## Perubahan

- `src/guard.rs` — Blok gerbang free-tier di jalur wall dan helper
  `newest_refusal()` dihapus; jalur utama kembali persis seperti
  sebelum 2.0.6 (wall → pending → cooldown/hunting → rotate →
  dispatch). Pengecualian model `opencode/` di gerbang probe juga
  dihapus — probe kini menguji model apa pun yang berhenti (tetap
  fail-open ke `Unknown`).
- `src/core/refusal.rs` — Dihapus bersama test-nya; tidak ada lagi
  jalur yang memblok rotasi berdasarkan kelas refusal.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.7`; `CHANGELOG.md` entri
  2.0.7. Catatan rilis GitHub berisi ringkasan yang sama; bukan
  prerelease dan `/releases/latest` menunjuk v2.0.7.

## Verifikasi

- `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`
  (69 lolos, 4 ignored), `cargo build --release` bersih; binary
  melaporkan `opencode-keepr 2.0.7`.
- Tidak ada sisa referensi `refusal`/`FreeTier`/`anonymous free tier`
  di `guard.rs`.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`593e5342…954fb`).
- **Verifikasi live tertunda**: pada wall berikutnya guard.log harus
  menunjukkan urutan `wall detected` → `rotated #N` → `[ip-probe]` →
  `[auto-resume]`, tanpa baris “anonymous free tier”.

## Belum dilakukan

- Binary terinstall lokal masih 2.0.6; ambil 2.0.7 via
  `opencode-keepr --self-update` bila diinginkan. Selama masih 2.0.6,
  gerbang lama tetap aktif di mesin ini.
