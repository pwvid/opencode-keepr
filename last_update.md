# Last update — opencode-keepr v2.0.1 (2026-12-19)

Pekerjaan terakhir yang dilakukan: perbaikan deteksi OpenCode Desktop untuk
layout upstream terbaru, dirilis sebagai **v2.0.1**.

- Commit: `6bf4248` — "Detect upstream OpenCode Desktop v2.6.2 (Rune shell layout)"
- Tag: `opencode-keepr-v2.0.1`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.1

## Masalah

OpenCode upstream v2.6.2 mengganti Desktop Electron
(`OpenCode.exe` + `resources\app.asar`) dengan shell baru
(`Programs\OpenCode\opencode-desktop.exe` + `opencode-desktop.dll`, CLI di
root install, tanpa asar). opencode-keepr 2.0.0 hanya mengenal layout lama,
sehingga Launch Desktop dan shim `opencode-desktop` melaporkan
"OpenCode Desktop was not found on this computer." padahal Desktop terpasang.

## Perubahan

- `src/core/opencode.rs` — satu helper deteksi bersama
  (`find_desktop_install`, `DesktopKind`, `patchable`, `is_desktop_binary`):
  mengenali layout Rune baru dan install Electron lama, tidak pernah
  cocok dengan folder aplikasi terpisah `Programs\OpenCode Rune`, dan
  launcher GUI tidak pernah lolos sebagai CLI. `find_cli()` kini juga
  mengenal `Programs\OpenCode\opencode-cli.exe` di root install.
- `src/desktop_brand.rs` — `validate_install()` membedakan Electron (cek
  asar) vs Rune (cek exe/dll terbaca); patch wordmark/kartu free-limit
  menjadi no-op senyap di install Rune; `desktop_running()` cocokkan juga
  `opencode-desktop.exe`.
- `src/core/service.rs`, `src/core/auto_resume.rs` — guard duplikat
  asar-only diganti helper bersama `is_desktop_binary`.

## Adopsi dari opencode-infinite 2.67.0

- Sync layout upstream v2.6.2 diadopsi (inti pekerjaan di atas).
- Classical TLS fallback (!133) tidak relevan: proxy keepr passthrough
  CONNECT (TLS end-to-end di client), trace/update memakai `curl.exe`.
- Auto prompt toggle dilewati (fitur tidak ada di keepr). Item 2.65–2.66.1
  (fallback model, fail-closed) sudah ada; sisanya arsitektur berbeda.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (59 lolos, 4 ignored),
  `cargo build --release` bersih.
- `--doctor`, `--desktop-sync`, `--desktop-restore` exit 0 pada layout baru.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`b451687d…ceb812c`).

## Belum dilakukan

- Launch Desktop end-to-end dari GUI belum diuji manual.
- Binary terinstall lokal masih 2.0.0; ambil 2.0.1 via
  `opencode-keepr --self-update`.
