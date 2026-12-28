# Last update — opencode-keepr v2.0.10 (2026-12-29)

Pekerjaan terakhir yang dilakukan: keeper duplikat tidak bisa lagi
berjalan berdampingan (mutex `Global\` + exit bersih bila port
sudah dipegang keepr lain), dirilis sebagai **v2.0.10**.

- Commit: `0c3bb5d` — "Use Global mutex namespace and exit duplicate keeper cleanly, bump to v2.0.10"
- Tag: `opencode-keepr-v2.0.10`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.10

## Masalah

Di komputer lain, dua keeper berjalan bersamaan: yang satu
mengikat port 41987, yang lain loop `service proxy bind failed …
os error 10048 (retrying)` tiap 3 detik dan keduanya mengeksekusi
repair WARP (`isolated tunnel disconnected — rotating keys &
reconnecting` beruntun) — terlihat seperti WARP connect/disconnect
berulang. Akarnya: mutex worker memakai namespace `Local\` yang
per-session, jadi keeper dari scheduled task dan dari GUI tidak
saling melihat.

## Perubahan

- `src/core/mutex.rs` — Nama mutex `Local\` → `Global\` untuk
  acquire dan probe, sehingga deteksi single-instance berlaku
  lintas session. Terverifikasi privilege create-global tersedia
  untuk user interaktif standar.
- `src/keeper.rs` — Supervisor proxy: bila bind gagal dan port
  41987 sudah dipegang proses `opencode-keepr` lain, keeper
  duplikat menulis satu baris log lalu **exit**, bukan loop retry.
  Port yang dipegang proses asing tetap di-retry seperti sebelumnya.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.10`; `CHANGELOG.md` entri
  2.0.10. Catatan rilis GitHub berisi ringkasan yang sama; bukan
  prerelease dan `/releases/latest` menunjuk v2.0.10.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (70 lolos,
  4 ignored), `cargo build --release` bersih; binary melaporkan
  `opencode-keepr 2.0.10`.
- Uji live: keeper kedua (2.0.10) yang dijalankan manual di mesin
  yang keeper utamanya hidup langsung exit 0 dalam <1 detik tanpa
  bind/repair — ditolak mutex Global dengan benar.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`2bab61f6…b392`).
- **Transisi namespace butuh satu restart bersih**: keeper lama
  2.0.9 masih memegang mutex `Local\` lamanya sampai prosesnya
  mati; sampai itu terjadi kedua versi sementara masih bisa hidup
  berdampingan. Matikan GUI+worker lama sepenuhnya, lalu buka
  2.0.10 — sejak itu hanya satu namespace yang dipakai semua start.

## Belum dilakukan

- Binary terinstall lokal masih 2.0.9; ambil 2.0.10 via
  `opencode-keepr --self-update`, lalu lakukan restart bersih
  GUI+task keeper seperti di atas.
