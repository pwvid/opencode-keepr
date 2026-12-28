# Last update — opencode-keepr v2.1.0 (2026-12-29)

Pekerjaan terakhir yang dilakukan: mode egress Psiphon ditambahkan
dan tab Status ditata ulang (kartu Connection di puncak), dirilis
sebagai **v2.1.0**.

- Commit: `e7021c2` — "Add Psiphon egress mode and reorganize Status tab, bump to v2.1.0"
- Tag: `opencode-keepr-v2.1.0`
- Release: https://github.com/pwvid/opencode-keepr/releases/tag/opencode-keepr-v2.1.0

## Perubahan

- `src/core/psiphon.rs` (baru) — Porting dari
  `plugin/sidecar/vendor/infinite-core/src/engine/psiphon.rs`:
  config JSON dengan nilai bootstrap publik Psiphon ke folder data
  keepr, spawn `psiphon-tunnel-core.exe` (dicari dari
  `OPENCODE_PSIPHON_CORE`, folder install resmi, PATH; tidak
  dibundel), pinjam port aplikasi Psiphon resmi yang sedang jalan
  via registry `PsiphonProxyInfo`, tunggu tunnel ≤60 dtk sambil
  memprobe exit IP. Rotasi = restart core dengan region acak baru,
  fallback best-server bila region ditolak.
- `src/core/egress.rs` — Mode `psiphon` di `egress_mode.json`
  (scope WARP lama dipertahankan untuk kembali ke WARP);
  `is_psiphon()`.
- `src/proxy.rs` — Rute `HttpProxy`: di mode psiphon, CONNECT
  diteruskan ke proxy HTTP Psiphon (fail-closed bila core tidak
  menjawab); request non-CONNECT memakai URL absolut; gerbang
  `path_proven` WARP dilewati di mode ini.
- `src/warp.rs` — `trace`/`egress_ip` membaca lewat proxy Psiphon
  di mode psiphon (warp field tidak relevan di sana).
- `src/guard.rs`, `src/app.rs` (hop manual), `src/keeper.rs`
  (tick: start psiphon bila exit IP hilang), `src/monitor.rs`
  (snapshot mode + status psiphon) — semua mengikuti mode aktif.
- `src/app.rs` — Penataan ulang Status: kartu **Connection** di
  puncak berisi pemilih egress (WARP App only / Whole PC /
  Psiphon), **Get a new IP**, **Stop OpenCode backend**, dan
  baris status egress; **Launch Desktop / Launch CLI** tepat di
  bawahnya sebagai dua kolom; kartu Protection/token tetap di
  bawah. Pemilih egress yang sama dipakai tab Protection.

## Verifikasi

- `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (74 lolos,
  4 ignored — termasuk test parser registry Psiphon, rotasi region,
  dan status CONNECT), `cargo build --release` bersih; binary
  melaporkan `opencode-keepr 2.1.0`.
- Release CI sukses; SHA-256 asset terverifikasi cocok dengan
  `SHA256SUMS.txt` (`7bed72c9…8375`).
- **Verifikasi live tertunda**: tunnel Psiphon sungguhan (start,
  rotasi region, probe) hanya bisa diamati dengan core terpasang
  di mesin — di mesin ini tidak ada `psiphon-tunnel-core.exe`,
  jadi jalur error-nya yang terverifikasi unit.

## Belum dilakukan

- Binary terinstall lokal masih 2.0.11; ambil 2.1.0 via
  `opencode-keepr --self-update` bila diinginkan. Untuk memakai
  mode Psiphon perlu aplikasi Psiphon resmi terpasang (atau core di
  PATH / `OPENCODE_PSIPHON_CORE`).
