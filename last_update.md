# Last update — opencode-keepr v2.0.9 (2026-12-28)

Pekerjaan terakhir yang dilakukan: status dashboard tidak lagi
macet di "Fixing the free limit" karena chat uji IP probe yang
terarsip, dirilis sebagai **v2.0.9**.

- Commit: `6d38f6a` — "Exclude archived chats from pending so dashboard clears, bump to v2.0.9"
- Tag: `opencode-keepr-v2.0.9`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.9

## Masalah

Headline dashboard menyala selama `pending_count() > 0`. Chat uji
probe yang terarsip (`ses_d442…`, "opencode-keepr · IP test") masuk
pending lewat scan wall saat probe pertamanya kena limit, dan
tidak ada jalur yang mengeluarkannya — `dispatch_auto_resume`
hanya menghapus sesi dari daftar resume-nya. Akibatnya dashboard
tetap amber "Fixing the free limit" padahal chat user sudah
ter-resume dan bisa dipakai.

## Perubahan

- `src/guard.rs` — `add_pending()` menyaring sesi arsip (termasuk
  chat uji) sebelum mencatat, dan membuang entri pending yang
  belakangan terarsip dari state lama.
- `src/core/state.rs` — `pending_count()` hanya menghitung sesi
  non-arsip, jadi dashboard bersih segera setelah update tanpa
  menunggu guard menulis ulang state. Ditambah test filter murni.
- `Cargo.toml`/`Cargo.lock` — versi `2.0.9`; `CHANGELOG.md` entri
  2.0.9. Catatan rilis GitHub berisi ringkasan yang sama; bukan
  prerelease dan `/releases/latest` menunjuk v2.0.9.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (70 lolos,
  4 ignored), `cargo build --release` bersih; binary melaporkan
  `opencode-keepr 2.0.9`.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`d2fd177c…f1d9`).
- **Verifikasi live tertunda**: setelah self-update ke 2.0.9,
  dashboard harus menunjukkan "Everything is working" (hijau)
  begitu tidak ada wall sungguhan yang pending — entri chat uji
  lama di state langsung terabaikan oleh `pending_count()` baru.

## Belum dilakukan

- Binary terinstall lokal masih 2.0.8; ambil 2.0.9 via
  `opencode-keepr --self-update` bila diinginkan.
