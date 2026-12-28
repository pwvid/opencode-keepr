# Last update — opencode-keepr v2.0.11 (2026-12-29)

Pekerjaan terakhir yang dilakukan: reset penuh tunnel WARP
(endpoint reset + rotate-keys) di-throttle menjadi maksimal satu
kali per lima menit, dirilis sebagai **v2.0.11**.

- Commit: `358e257` — "Throttle full WARP tunnel resets to one per five minutes, bump to v2.0.11"
- Tag: `opencode-keepr-v2.0.11`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.0.11

## Masalah

Di komputer lain, keeper menjalankan reset tunnel penuh setiap
sekali status terbaca disconnected dari tick 45 detiknya
(`ensure_connected`) — kelompok 4–6 kali dalam beberapa menit
(terlihat di keeper.log 15–20 Des). Reset beruntun dapat
meninggalkan registrasi WARP setengah ter-reset, sehingga GUI-nya
kembali ke halaman "Accept its terms" dan status CLI-nya
"not connected" walau semua check keepr lain `[ok]`
(diagnostics 28 Des). Jalur leak-repair (`repair_leaking`) sudah
mensyaratkan dua trace buruk + gap, jadi sumber reset beruntunnya
adalah jalur tick ini.

## Perubahan

- `src/warp.rs` — `full_reset_allowed()`: reset penuh diingat
  timestamp-nya (atomik proses) dan hanya diizinkan satu kali per
  5 menit (`FULL_RESET_GAP`); tick lain hanya menjalankan
  reconnect biasa. Keputusan throttle adalah fungsi murni
  `reset_due()` yang teruji unit. Jalur manual "Get a new IP"
  (`hop_once`) dan `repair_leaking` tidak berubah.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (71 lolos,
  4 ignored — termasuk test `full_reset_is_throttled`),
  `cargo build --release` bersih; binary melaporkan
  `opencode-keepr 2.0.11`.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`9ae1f12f…8bac0`).
- **Verifikasi live tertunda**: di komputer lain, setelah update ke
  2.0.11, kelompok `isolated tunnel disconnected` seharusnya tidak
  lagi muncul beruntun dalam satu menit; registrasi yang sudah
  setengah-reset tetap perlu Accept manual sekali di GUI WARP.

## Belum dilakukan

- Binary terinstall lokal masih 2.0.10; ambil 2.0.11 via
  `opencode-keepr --self-update` bila diinginkan.
