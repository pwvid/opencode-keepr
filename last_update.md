# Last update — opencode-keepr v2.1.1 (2026-12-29)

Pekerjaan terakhir yang dilakukan: port proxy Psiphon diselaraskan
ke 18121 (angka Infinite) dan kegagalan start-nya kini dilaporkan
jelas, dirilis sebagai **v2.1.1**.

- Commit: `1c0bbae` — "Fix Psiphon port to 18121 and surface start failures, bump to v2.1.1"
- Tag: `opencode-keepr-v2.1.1`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.1.1

## Masalah

2.1.0 memakai port 1194 hasil tebakan, bukan `PSIPHON_HTTP = 18121`
dari engine Infinite (`engine/mod.rs`). Config yang ditulis keepr
menyuruh core membuka proxy di 1194 — konsisten internal, tapi
beda dari konvensi engine yang bekerja, dan setiap pemeriksaan
`listening()`/probe menembak angka yang sama-sama keliru itu.
Diperparah oleh kegagalan start yang ditelan diam-diam: tanpa core
terpasang pun dashboard tetap показывал status cache WARP,
sehingga terlihat "tidak sinkron, sama sekali tidak konek".

## Perubahan

- `src/core/psiphon.rs` — `PSIPHON_HTTP_PORT` 1194 → 18121 (terkunci
  oleh test `http_port_matches_infinite_engine`).
- `src/keeper.rs` — Tick mode psiphon mencatat alasan gagal start
  ke keeper.log, bukan mengabaikannya.
- `src/app.rs` — `set_psiphon()` dan hop manual melaporkan hasil
  start/rotasi Psiphon secara eksplisit ke notice (sukses dengan
  exit IP, atau error persisnya); rotasi yang gagal juga tercatat
  di keeper.log.
- `Cargo.toml`/`Cargo.lock` — versi `2.1.1`; `CHANGELOG.md` entri
  2.1.1. Catatan rilis GitHub berisi ringkasan yang sama; bukan
  prerelease dan `/releases/latest` menunjuk v2.1.1.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (75 lolos,
  4 ignored), `cargo build --release` bersih; binary melaporkan
  `opencode-keepr 2.1.1`.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`f04afeb9…8894`).
- **Verifikasi live tertunda**: tunnel Psiphon sungguhan butuh
  `psiphon-tunnel-core.exe`/aplikasi Psiphon terpasang (di mesin ini
  tidak ada) — di mesin tujuan, klik Psiphon di pemilih egress
  harus menunjukkan notice sukses dengan exit IP, atau alasan
  gagalnya yang persis.

## Belum dilakukan

- Binary terinstall lokal masih 2.1.0; ambil 2.1.1 via
  `opencode-keepr --self-update` bila diinginkan.
