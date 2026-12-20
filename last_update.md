# Last update — opencode-keepr v2.0.5 (2026-12-20)

Pekerjaan terakhir yang dilakukan: tombol launch yang duplikat
dihapus dan tombol Stop OpenCode backend dipindah ke tab Status,
dirilis sebagai **v2.0.5**.

- Commit: `ad7f672` — "Deduplicate launch buttons; move Stop OpenCode backend to Status, bump to v2.0.5"
- Tag: `opencode-keepr-v2.0.5`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.5

## Perubahan

- `src/app.rs` — Kartu "Start OpenCode" di tab Setup dihapus:
  `Launch protected Desktop` dan `Launch protected CLI` di sana
  memanggil handler yang persis sama dengan `Launch Desktop` /
  `Launch CLI` di tab Status (label "protected" menyesatkan saat
  proteksi mati, karena handler-nya bercabang sendiri). Baris aksi
  tab Status kini empat kolom: Launch Desktop | Launch CLI |
  **Stop OpenCode backend** | Get a new IP — tombol stop (baru di
  2.0.4) pindah ke kiri Get a new IP.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.5`; `CHANGELOG.md` entri
  2.0.5. Catatan rilis GitHub berisi ringkasan yang sama; bukan
  prerelease dan `/releases/latest` menunjuk v2.0.5.

## Verifikasi

- `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`
  (66 lolos, 4 ignored), `cargo build --release` bersih; binary
  melaporkan `opencode-keepr 2.0.5`.
- Tidak ada sisa teks `Launch protected` / `Start OpenCode` di
  `app.rs`; satu-satunya tombol Stop OpenCode backend berada di
  baris aksi Status.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`60066517…3d73`).

## Belum dilakukan

- Binary terinstall lokal masih 2.0.4/2.0.3; ambil 2.0.5 via
  `opencode-keepr --self-update` bila diinginkan.
