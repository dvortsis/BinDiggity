# ADR-001: Open-Source Foundation & Dependency Qualification

**Status:** Accepted (Phase 0 Baseline)  
**Requirements:** `PRD-013`, `DEP-001`..`DEP-020`, `SEC-012`..`SEC-017`

## 1. Decision Summary
Build **BinDiggity** (formerly schmoozeNET) as a **new local-first Rust + React/TypeScript modular monolith** using **selective permissive library reuse** (`Approach 4 / Selective Reuse`), rather than forking `NewzDeck`, `nzbfast`, `rustnzb`, `SABnzbd`, `NZBGet`, `Pan`, `Usenet-dl`, or `NzbDAV`.

## 2. Foundation & Reference Application Evaluation

| Candidate | Language | License | Primary Focus | Verdict & Evidence |
|---|---|---|---|---|
| **NewzDeck** (`newzdeckadmin/NewzDeck`) | Python + SABnzbd | `GPL-3.0-only` | Windows-only newsreader + TMDB automation | **Reject fork** (reference only): GPL-3.0-only blocked pending owner license decision (`DEC-001`); Windows-only Python+SABnzbd coupling cannot satisfy Docker/Unraid parity or mandatory single-coordinator / sandboxed-worker contracts. |
| **nzbfast** (`nzbfast/nzbfast`) | Rust | `GPL-3.0-or-later` | Single-binary SABnzbd/NZBGet downloader + optional indexer | **Reject fork** (reference only): GPL-3.0-or-later blocked pending `DEC-001`; architecture centers on downloader APIs rather than 24-view typed `QueryAst` browsing, 3-valued logic, and non-transitive grouping. |
| **rustnzb** (`TheDancingDeveloper-org/rustnzb`) | Rust | `MIT` | High-throughput NZB downloader | **Selective reference**: Permissive MIT, but NZB-downloader-only (lacks group overview ledger, catalog schema, query engine, viewer, and OS worker isolation). |
| **Usenet-dl** (`jvz-devx/usenet-dl`) | Rust | `Apache-2.0` | CLI/downloader | **Reject fork**: Narrow downloader scope without catalog/query/sandbox model. |
| **NZBGet** / **SABnzbd** | C++ / Python | `GPL-2.0-or-later` | Mature downloaders | **Reference & optional explicit handoff target** (`PRD-014`, `CFW-021`): GPL-2.0, downloader-only. |
| **Pan** (`GNOME/pan`) | C++ | `GPL-2.0-only` | Desktop NNTP reader | **Reference only**: GPL-2.0, GTK desktop coupling, lacks web/Docker parity and billion-scale SQLite catalog. |
| **NzbDAV** (`nzbdav-dev/nzbdav` -> `infinidysk`) | C# / TS | `MIT` | Virtual WebDAV mounting of NZBs | **Reference for range-offset ideas only**: C# runtime; WebDAV mount & API emulation explicitly rejected (`CFW-026`). |

## 3. Three-Tier Dependency Incorporation Policy
1. **`permissive_approved`**: `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `CC0-1.0`, `Unicode-3.0`, and **SQLite `Public Domain`**. Eligible for direct compilation after `cargo tree` / `deny.toml` audit.
2. **`lgpl_subprocess_gated`**: `LGPL-2.1+` dynamic/standalone subprocess only (e.g., LGPL-built FFmpeg without `--enable-gpl`/`--enable-nonfree`, or `libvips` only if pure-Rust image stack fails gates). **FFmpeg subprocess launcher is currently `PROVISIONAL — UNQUALIFIED / DEFERRED TO PHASE 4+`** until post-exec confinement is proven on both platforms.
3. **`copyleft_not_approved`**: `GPL-*`, `AGPL-*` (e.g., `rapidyenc-rs` AGPL). BinDiggity is `GPL-3.0-or-later` (`DEC-001`), so GPL-3.0-compatible code could now be combined legally. `deny.toml` and `audit_lockfiles.py` still reject it; allowing a package needs its own decision. `GPL-2.0-only` code stays incompatible.

## 4. Qualified Phase 0–1 Core Crate Stack (Verified via `cargo info` on `rustc 1.99.1`)

| Responsibility | Selected Crate(s) | Verified Version & License | Notes / Rejected Alternatives |
|---|---|---|---|
| **Async / HTTP / TLS** | `tokio`, `axum`, `rustls` | `tokio 1.54.2` (`MIT`), `axum 0.8.9` (`MIT`), `rustls 0.23.x` (`Apache-2.0 OR ISC OR MIT`) | Use stable `rustls 0.23` (avoid `0.24.0-dev`); zero plaintext NNTP fallback. |
| **NNTP Client** | `nntp-rs` (evaluated vs custom thin `tokio`+`rustls` framed client) | `nntp-rs 0.3.0` (`MIT`, MSRV `1.93`, `#![forbid(unsafe_code)]`) | `nzb-nntp 0.2.27` rejected for Phase 0–1 because its MSRV is `rustc 1.100` (> installed `1.99.1`). Worker A wraps NNTP behind narrow adapter (`DEP-006`) so capability-tier / epoch / cancellation semantics (`EFM-001..005`) are 100% honored. |
| **yEnc + CRC32** | `simd-yenc` | `simd-yenc 0.2.0` (`MIT`) | Port of public-domain `rapidyenc` (SSE2..AVX-512/NEON); avoids AGPL `rapidyenc-rs`. |
| **MIME / Charset / XML** | `mail-parser`, `encoding_rs`, `quick-xml` | `mail-parser 1.0.5` (`Apache-2.0 OR MIT`, MSRV `1.98`), `encoding_rs 0.8.44` (`(Apache-2.0 OR MIT) AND BSD-3-Clause`), `quick-xml 0.42.0` (`MIT`) | `quick-xml` disables external DTD/entity resolution (`NNT-020`). |
| **Authoritative Catalog** | `rusqlite` (`bundled`, `fts5`, `dbstat_vtab`, `backup`) | `rusqlite 0.44.0` (`MIT`), `libsqlite3-sys 0.41.0` (`MIT`), bundled SQLite (**Public Domain**) | Startup MUST assert `sqlite3_libversion_number() >= 3051003` (`>= 3.51.3` WAL-reset fix) + `ENABLE_FTS5` + `ENABLE_DBSTAT_VTAB`. |
| **Hashing / Serialization / Errors** | `blake3`, `serde`, `serde_json`, `thiserror`, `tracing` | `blake3 1.8.9` (`CC0-1.0 OR Apache-2.0`), `serde 1.0.230`, `tracing 0.1.44` (`MIT`) | Redacted structured logging only (`SEC-009`). |
| **Image Worker (Phase 1)** | `image`, `zune-jpeg`, `fast_image_resize` | `image 0.25.10` (`MIT OR Apache-2.0`), `zune-jpeg 0.4.x/0.5.x` (`MIT OR Apache-2.0 OR Zlib`), `fast_image_resize 6.2.0` (`MIT OR Apache-2.0`) | Pure-Rust inside OS-sandboxed `media-worker` first; `libvips` (`LGPL-2.1+`) deferred unless pure-Rust fails Phase 4 gates. |
| **Desktop Bootstrap** | `tauri` (`2.x` stable) + Win32 / Linux syscalls | `tauri 2.x` (`Apache-2.0 OR MIT`) | Pre-WebView Win32 folder picker before WebView2 starts (`SEC-016`). |
| **Frontend** | React, TypeScript, Vite, Radix UI, TanStack Table/Virtual/Query, Lucide, Vitest, Playwright, axe-core | Permissive (`MIT`) | Bundled assets/fonts only (`SEC-011`, `PRD-011`). |
| **Testing** | `proptest`, `cargo-test` / `nextest` | `proptest 1.12.0` (`MIT OR Apache-2.0`) | Zero AI/LLM/ML crates anywhere in `Cargo.lock` or `package-lock.json` (`DEP-013`). |

## Amendments (2026-12-22 audit)

The table above is the Phase 0 evaluation. The code has since diverged; these entries are the current truth.

| Responsibility | Actual | Note |
|---|---|---|
| NNTP client | Custom thin `tokio` + `tokio-rustls` client in `crates/engine/src/nntp` | `nntp-rs` was evaluated and not adopted. |
| Catalog | `rusqlite 0.44.0` with `bundled`, `backup`, `vtab`, `functions` | FTS5 and `dbstat` are asserted from `PRAGMA compile_options` at startup. |
| Cold tier | `rocksdb =0.25.0` / `librocksdb-sys =0.19.0` (RocksDB 11.8.1, static, LZ4 + zstd; `Apache-2.0`) plus a C++ `FileSystemWrapper` shim | Added for the unlimited-articles work. Linked but not opened by the shipped runtime; its adoption is an open owner decision (plan amendments §2). |
| Logging | `tracing 0.1` + `tracing-subscriber 0.3` (`MIT`), `fmt` + `env-filter` to stderr | Added by the audit; before it no subscriber was installed and all events were dropped. Level via `BINDIGGITY_LOG` (default `info`). |
| PAR2 repair | `rust-par2 0.2` (`MIT OR Apache-2.0`), `md-5 0.11` (`MIT OR Apache-2.0`) | Supplies the GF(2^16) arithmetic. Packet parsing, volume selection and the bounded-memory solver are in `crates/engine/src/repair`. Results were compared with the reference `par2` tool. |
| Video tools | FFmpeg and ffprobe as separate confined processes, LGPL build from `packaging/ffmpeg` (Debian source for Docker, the pinned 9.1 release for Windows), with libvpx and opus (`BSD-3-Clause`) linked in | Replaces the "provisional" note in section 3. The sandbox tests run on both platforms. |
| Desktop bootstrap | Win32 folder picker and loopback bootstrap in `crates/desktop` | Amended 2026-12-22: `tauri` is not a dependency. The Windows app window uses `wry`, `tao` (both `Apache-2.0`/`MIT`) and `webview2-com` (`MIT`), on Windows only. The Linux and Docker builds have no new dependency. `winresource` (`MIT`) adds the icon and manifest at build time. See [plan amendments](../specifications/PLAN_AMENDMENTS_v21.1.md) §3. |
| Frontend | React 19, TypeScript, Vite 6, Vitest 5, jsdom 31 | Radix, TanStack, Lucide, Playwright and axe-core are not dependencies. |
| TLS crypto provider | `aws-lc-rs` only, for TLS and the Linux credential vault | `rustls` deprecates its `ring` provider for lacking post-quantum key exchange. `ring` is built only for the test simulator. |
