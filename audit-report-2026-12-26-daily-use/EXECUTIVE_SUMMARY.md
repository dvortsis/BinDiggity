# Executive Summary — BinDiggity Daily-Use Audit (`d87f8ed`)

**Tested:** `100,000,000` posts (`10.5M` files, `250k` sets, **`34.50 GB` on disk**, exceeding `31.7 GB` RAM), dual-provider TLS NNTP simulator, and calibrated slow-drive contention. **Production target:** ~`166M` posts / ~`60 GB` on encrypted exFAT *(all 166M figures are estimates)*.

## Verdict: Dependable at This Size?

**Reliable with the tested recovery cases, not yet dependable for smooth daily browsing and control.**

Sampled server memory stayed disciplined (`351.8 MiB` WS / `339.1 MiB` private). Hard-kill integrity checks passed. Manual TLS-drop tests recovered, interrupted deletion resumed, and all four J5 archives matched their expected SHA-256 hashes.

Daily smoothness breaks on **synchronous waits and long single-writer holds**. Under slow I/O, background work and Tier A backup held the SQLite writer for **6–46 s** (`45.8 s` Tier A, `38.0 s` one-time rejoin, `14.1 s` auto-grouping, `6.1 s` crawl ingest). Foreground actions share that writer — consistent with measured stalls of **`25.4 s` queue reorder**, **`11.2 s` pause (request + poll)**, **`6.8 s` add group**, and a **`272.2 s` download observation window during crawling**. Per-request lock-wait attribution was not separately logged. At `166M` posts on encrypted exFAT *(est.)*, contention stalls are likely to be longer unless bounded.

## Five Fixes That Matter Most

1. **Bound background writes and move Tier A export off the writer** (target: foreground writes `< 200 ms` p95).
2. **Return foreground browse, summary, and facet responses immediately** without blocking `100–2,000 ms` on background aggregates.
3. **Protect manually paused crawls from automatic takeover** and preserve original crawl totals across retries instead of `94,000/94,000` or `1/1`.
4. **Fix slow plan endpoints and common FTS/sender queries** (target: policy/delete previews and first matching search rows `< 2 s`).
5. **Show immediate pending UI and truthful status copy**, including async Tier B backup (`HTTP 202`), no catalog-wide bounds in active search headers, and distinct `Include`/`Exclude` filter buttons.

## What Already Works Well

- **Cold open & RAM:** Opens the `34.50 GB` catalog in `40–426 ms` (`ready_ms=568–682`) using `351.8 MiB` sampled peak WS.
- **Tested durability:** Observed hard kills (crawl, download, delete start) kept `integrity: ok` and resumed; 4/4 archive downloads matched SHA-256; 1,000-file NZB export + preview round-tripped in `356 ms`.
- **Sandboxed media:** 12/12 JPEG (`62–65 ms` med) and 6/6 WebM/AVI (`193–225 ms` med) thumbnails succeeded via AppContainer/FFmpeg *(live crawl overlap during the 2-connection probe unverified)*.
- **Upgrade, unmount & small restore:** `v18 → v20` migrated to health in `505 ms` (`groups_preserved=1`; saved search unverified); `subst W:` unmount exited cleanly (`< 15 s`); small-catalog CLI restore succeeded (`499 ms`).
- **100-row scroll proxy:** Zero empty-scroller samples or direction reversals (`16.8–33.4 ms` max rAF gap).
