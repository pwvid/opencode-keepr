# Last update — opencode-keepr v2.0.3 (2026-12-20)

Pekerjaan terakhir yang dilakukan: auto-resume diperbaiki untuk
OpenCode Desktop layout Rune, dirilis sebagai **v2.0.3** (bump patch
biasa, tanpa sufiks — checker versi lama dapat membacanya dari semua
jalur 2.0.1/2.0.2/2.0.2-b1). Perilaku v2.0.2-b1 lainnya (proxy
fail-closed, UI jujur di Rune, reopen setelah update) tidak berubah.

- Commit: `665ca1d` — "Fix auto-resume CLI detection on Rune, bump to v2.0.3"
- Tag: `opencode-keepr-v2.0.3`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.3

## Masalah

Sejak sinkronisasi layout Rune di v2.0.1, `find_cli()` mengembalikan
`opencode-cli.exe` di root install tetapi `is_desktop_binary()`
menandainya sebagai desktop binary, sehingga auto-resume selalu gagal
dengan "OpenCode Desktop was selected instead of the CLI" — chat tidak
pernah ter-continue otomatis setelah rotasi IP (terlihat berulang di
guard.log, mis. hop #77–#80 pada 2026-12-20). Pemeriksaan yang sama
juga mencegah `service set env` memakai CLI tersebut.

## Perubahan

- `src/core/opencode.rs` — klausa CLI-sibling dihapus dari
  `is_desktop_binary()`; hanya GUI launcher (`opencode-desktop.exe`,
  `OpenCode.exe`) yang ditolak. `cli_candidate()` tetap menolak nama
  GUI dan tetap memilih sibling CLI.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.3`; `CHANGELOG.md` entri
  2.0.3. Catatan rilis GitHub berisi ringkasan changelog yang sama;
  rilis bukan prerelease dan `/releases/latest` menunjuk v2.0.3.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (64 lolos,
  4 ignored — termasuk test baru `install_root_cli_sibling_is_not_a_desktop_binary`),
  `cargo build --release` bersih; binary melaporkan
  `opencode-keepr 2.0.3`.
- Binary rilis: `--doctor` exit 0.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`2ea2b6b1…5188`).

## Belum dilakukan

- Perilaku live auto-resume belum diamati sampai wall berikutnya;
  verifikasi kali ini level kode + unit test. Pada wall berikutnya
  guard.log seharusnya menunjukkan continue terkirim, bukan bail.
- Pool egress WARP yang jenuh (banyak prefix /64 terbakar sampai reset
  harian) di luar kendali kode — itu yang membuat limit datang lagi
  belakangan ini, sekarang chat akan ter-continue sendiri setelah hop
  berhasil.
- Binary terinstall lokal masih 2.0.2-b1 (Downloads) / 2.0.2 (bin);
  ambil 2.0.3 via `opencode-keepr --self-update` dari b1, atau
  download manual dari 2.0.2 seperti biasa.
