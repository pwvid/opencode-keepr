# Last update — opencode-keepr v2.0.4 (2026-12-20)

Pekerjaan terakhir yang dilakukan: tombol **Stop OpenCode backend**
(dashboard) dan flag `--stop-backend` ditambahkan agar berpindah antara
OpenCode Desktop asli dan build komunitas (Infinite Rune) tidak perlu
lagi memburu proses backend lewat Task Manager. Dirilis sebagai
**v2.0.4** (bump patch biasa).

- Commit: `a2bec1a` — "Add Stop OpenCode backend button and --stop-backend flag, bump to v2.0.4"
- Tag: `opencode-keepr-v2.0.4`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.4

## Latar belakang

Kedua build Desktop memakai satu backend service bersama
(`serve --service` pada port dari `service.json`, default 4096) dan
database yang sama, tetapi dengan versi CLI berbeda (upstream 2.6.5,
Infinite 2.6.2). Service yang terakhir berjalan memegang port;
membuka build lain sebelum service lama berhenti menghasilkan
"tidak bisa konek". Sebelumnya jalan keluar praktisnya adalah
mengakhiri proses backend (`bun-opencode`/`opencode-cli`) secara manual
lewat Task Manager setiap kali berganti app.

## Perubahan

- `src/core/service.rs` — `stop_backend()`: bila port service bebas,
  langsung sukses; bila tidak, jalankan `opencode-cli service stop`
  resmi (timeout 15 dtk); bila port masih sibuk, fallback terminasi
  hanya PID pemilik port yang bernama `opencode-cli`; sukses hanya
  bila port terverifikasi bebas. Port dibaca dari `service.json`
  (`port_from_service_json`, default 4096). Proxy keepr (41987) tidak
  pernah disentuh.
- `src/app.rs` — tombol sekunder "Stop OpenCode backend" di kartu
  Start OpenCode (tab Setup) dengan guard sibuk
  (`backend_stop_running`) dan laporan lewat notice (error merah).
- `src/main.rs` — flag `--stop-backend` + baris help.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.4`; `CHANGELOG.md` entri
  2.0.4. Catatan rilis GitHub berisi ringkasan changelog yang sama;
  rilis bukan prerelease dan `/releases/latest` menunjuk v2.0.4.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (66 lolos,
  4 ignored — termasuk test `port_from_service_json` dan
  `parse_port_owner`), `cargo build --release` bersih; binary
  melaporkan `opencode-keepr 2.0.4` dan `--help` memuat
  `--stop-backend`.
- Lookup fallback diverifikasi read-only: pemilik port 4096 terdeteksi
  sebagai proses `opencode-cli` yang benar.
- Stop live sengaja tidak dijalankan dari sesi agent (akan memutus
  backend sesi itu sendiri); klik tombolnya adalah uji finalnya.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`34b6ed6b…7e31`).

## Belum dilakukan

- Binary terinstall lokal masih 2.0.3/2.0.2-b1 di dua lokasi; ambil
  2.0.4 via `opencode-keepr --self-update` (dari b1/2.0.3 tombol
  reopen-nya sudah ada) atau download manual dari 2.0.2.
- Database sesi yang menyusut kemarin (1.442 MB → 756 MB via hapus
  sesi Pegboard + VACUUM, backup di `db-backups\`) tidak berubah oleh
  rilis ini.
