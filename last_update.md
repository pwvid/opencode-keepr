# Last update — opencode-keepr v2.0.2-b1 (2026-12-20)

Pekerjaan terakhir yang dilakukan: aplikasi kini terbuka lagi otomatis
setelah self-update berhasil, dan dirilis sebagai **v2.0.2-b1** (build
kedua di atas 2.0.2). Header sidebar sekarang membaca
`v2.0.2-b1 · by latiefahmad`.

- Commit: `ab54bb7` — "Reopen app after self-update, bump to v2.0.2-b1"
- Tag: `opencode-keepr-v2.0.2-b1`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.2-b1

## Masalah

Setelah update dari Settings atau `--self-update` berhasil, helper swap
hanya menukar binary dan men-restart task Keeper/Guard — jendela aplikasi
tetap tertutup dan versi baru tidak pernah terbuka. Selain itu,
perbandingan versi memperlakukan `2.0.2-b1` sama dengan `2.0.2`,
sehingga build bersufiks tidak akan ditawarkan sebagai update ke
install 2.0.2.

## Perubahan

- `src/core/update.rs` — `APPLY_SCRIPT` kini me-`Start-Process` binary
  baru setelah lock update dibersihkan (hanya bila copy sukses; gagal
  copy tetap rollback ke `.bak` tanpa relaunch). Berlaku untuk update
  dari GUI maupun `--self-update` karena memakai script yang sama.
  `version_parts()` memperlakukan sufiks build (`-b1`) sebagai komponen
  ekstra di atas rilis dasar: `2.0.2-b1 > 2.0.2` dan `< 2.0.3`.
- `src/app.rs` — notice update berbunyi "the app will close and reopen
  with the new version"; header sidebar `v{VERSION} · by latiefahmad`.
- `src/main.rs` — pesan CLI `--self-update` diselaraskan.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.2-b1`; `CHANGELOG.md` entri
  2.0.2-b1. Catatan rilis GitHub berisi ringkasan changelog yang sama
  dan terverifikasi bukan prerelease (`/releases/latest` menunjuk b1).

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (63 lolos,
  4 ignored — termasuk kasus sufiks build di `compares_versions` dan
  `info_from_tag`), `cargo build --release` bersih; binary melaporkan
  `opencode-keepr 2.0.2-b1`.
- Script swap diekstrak dari binary dan dijalankan persis seperti
  produksi dengan dest temp: parse PowerShell bersih, exit 0, backup
  `.bak` dibuat, lock dibersihkan, dan proses GUI baru bangkit dari
  binary hasil swap. Install utama tidak tersentuh dan tetap sehat
  (proxy `warp=on` setelah simulasi).
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`f8374c8e…2f75`).

## Belum dilakukan

- Relaunch otomatis baru aktif untuk update **dari** b1 ke depannya:
  script yang berjalan adalah milik binary lama saat update, jadi
  update menuju b1 (mis. dari 2.0.1 terinstall) masih menutup tanpa
  membuka lagi. Sekali b1 terinstall, update berikutnya akan membukanya.
- Install 2.0.2 tidak akan ditawari b1 oleh pemeriksa update lama
  (perbandingan lama menganggap keduanya sama); install 2.0.1 ke atas
  tetap menerima b1 lewat `/releases/latest`.
- Binary terinstall lokal masih 2.0.1; ambil 2.0.2-b1 via
  `opencode-keepr --self-update` bila diinginkan.
