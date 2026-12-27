# Ranked Findings — BinDiggity Daily-Use Audit (`main` @ `d87f8ed`)

Every finding below was **reproduced or directly measured** on the `100,000,000`-post (`34.50 GB`) synthetic catalog (or isolated `1M`/`100k` roots for destructive fault tests) and confirmed in code at `d87f8ed`. No style, theoretical, multi-user, or public-release items are included. Overlap with `audit-report-2026-12-26/REVIEW.md` is noted where relevant; none duplicate open items.

## Rating Rubric (`Score = (Frequency × Pain) / Effort`)

All scores are rounded half-up to one decimal and sorted **strictly descending (zero ties)**. Ratings are owner daily-use estimates anchored as follows:

- **Frequency (1–5):** `5` = multiple times every session · `4` = most sessions · `3` = weekly or during routine outages/retries · `2` = occasional targeted action (backups, policy plans) · `1` = rare check, edge API call, or one-time migration per catalog.
- **Pain (1–5):** `5` = blocks core action >10 s, times out, or risks severe confusion/loss of control · `4` = >1–2 s delay, misleading progress, or repeated workflow friction · `3` = noticeable delay (100 ms–2 s) or confusing diagnostic/log copy · `2` = minor copy/API defect · `1` = trivial annoyance.
- **Effort (1–5):** `1` = small local change (flag, message, branch) · `2` = scoped single-module change or index · `3` = multi-step scheduling/batching/async lifecycle change · `4` = query-planner/search-architecture change · `5` = cross-cutting rewrite.

*(Note: Writer-lock hold logs below come from `results/deep-probes-100m.json:385`, a later run than `results/journeys-1-6-100m.json`. `repository.rs:250-258,1368-1375` logs **hold duration after acquisition**, not individual waiting-request latency. Attribution of earlier foreground delays to specific holds is therefore a supported shared mechanism, not a 1:1 timestamped trace.)*

---

### 1. Foreground photo browse and sort wait 100 ms for background counts (`Score: 15.0 = 5 × 3 / 1`)
- **What the user sees:** Opening Photos or sorting by size/name during a crawl jumps from `3.4–3.8 ms` to a flat **`108–110 ms` plateau** (28×–32× slower). Videos sit consistently near **`110 ms`** regardless of crawl (`110.05 ms` idle / `108.45 ms` crawl).
- **Steps:** Run `default_photos_followed`, `sort_size_desc_photos`, `sort_name_asc_photos`, and `default_videos_followed` (5 reps each, idle vs crawl) on `root-100m`.
- **Measurement:** Photos idle `3.40–3.82 ms` median → crawl `108.18–108.94 ms` median (`110.48 ms` worst); Videos `110.05 ms` idle / `108.45 ms` crawl (`results/journeys-1-6-100m.json:43-55,680-692`).
- **Cause:** `crates/server/src/api.rs:828-835` passes `AggregateWait::default()`, which sets `large = 100 ms` (`crates/engine/src/catalog/browse.rs:68-73`). `crates/engine/src/catalog/browse.rs:1151-1155` fetches rows first, then blocks on the condition variable at `crates/engine/src/catalog/aggregate.rs:344-370,440-458`.
- **Smallest fix:** Use `AggregateWait::NONE` for large foreground file pages so ready rows return immediately with `pending` summary metadata.
- **Regression test:** Hold an aggregate unfinished; query photo date, size, filename, and video pages during ingest and assert 100 rows return without the 100 ms plateau, followed by eventual exact counts.

---

### 2. Queue move, pause, and add group stall for 7–25 s without immediate UI feedback (`Score: 12.5 = 5 × 5 / 2`)
- **What the user sees:** Moving a queued download takes **`25.4 s`**, pausing a crawl takes **`11.2 s` (request + poll)**, and adding a group takes **`6.8 s`**. Controls disable without explaining why or showing pending intent.
- **Steps:** On `root-100m` under slow I/O, add `alt.binaries.test.crawltarget`, pause `job 4`, or call `POST /api/v1/downloads/queue/move` (`to: "first"`) during active background work (`results/journeys-1-6-100m.json`).
- **Measurement:** `reorder_ms: 25,421.6 ms` (vs `4.3 ms` in `smoke-1m-v5.json`, which had pre-existing downloads and an already-covered crawl); `pause_ack_ms: 11,244.9 ms` (POST + confirmation poll); `add_group_ms: 6,803.9 ms`.
- **Cause:** `crates/server/src/download_queue.rs:406-412` + `crates/engine/src/jobs/queue.rs:92-155`, `crates/server/src/api.rs:1798-1809` + `crates/engine/src/catalog/repository.rs:1905-1924`, and `crates/server/src/worker.rs:497-502` + `crates/engine/src/jobs/mod.rs:465-476` all acquire the global writer lock. Sharing that writer is a confirmed blocking mechanism, though individual request lock-wait times were not logged separately. `frontend/src/components/FileDetails.tsx:152-165` and `DownloadQueue.tsx:244-258,293,332-337` provide no optimistic pending state, and `AppShell.tsx:469-473` waits 3 minutes of crawl silence before showing a long-write notice.
- **Smallest fix:** *(Effort `2` covers the incremental feedback, notice, and lock-wait logging below; background write fixes are scored separately in `#5`, `#10`, and `#17`.)* Show optimistic pending feedback within `200 ms` (`"Pausing…"`, `"Moving to top…"`), surface `writing_secs` after `2 s`, and log lock wait separately from hold duration.
- **Regression test:** Hold the writer for `30 s`; verify pending feedback within `200 ms`, delayed-write notice after `2 s`, rollback on failure, and p95 `< 200 ms` for move/add/pause once background transactions are bounded.

---

### 3. Summary and cold facet endpoints deliberately block for 2 seconds (`Score: 10.0 = 5 × 4 / 2`)
- **What the user sees:** Summary counts and cold facet requests stall for **~2 seconds**; pending facets emit `total_matching: 0`, and nav badges lose the `pending` flag.
- **Steps:** Call `POST /api/v1/query/summary` and `POST /api/v1/query/facets` on `root-100m` (`results/journeys-1-6-100m.json`, `results/deep-probes-100m.json`).
- **Measurement:** `query_summary_photos`: `2,010.89 / 2,016.82 ms` idle, `2,006.33 / 2,009.79 ms` crawl (last sampled response in each phase had `pending: true, total_is_exact: false`). `facets_photos_default`: worst `2,057.09 ms` idle / `2,113.57 ms` crawl (`2,234.8 ms` deep probe, `total_matching: 0`). Later warm samples dropped to `~63 ms`.
- **Cause:** `crates/server/src/api.rs:843,858-860,2746-2750` waits up to `2 s` for aggregates; `crates/engine/src/catalog/facets.rs:484-524` emits `total_matching=0` while pending; `crates/engine/src/catalog/aggregate.rs:320-324` drops subsequent waits to `50 ms` once a provisional result exists; `frontend/src/App.tsx:139-153` drops `pending` when updating navigation counts.
- **Smallest fix:** Return cached/provisional results immediately (`< 200 ms`), distinguish unknown from `0`, and retain `pending` on navigation count badges.
- **Regression test:** Delay exact counts by `5 s`; assert initial response `< 200 ms`, no definitive zero in nav or facet panel, and eventual exact totals.

---

### 4. Network and auth-required errors log wrapped as `"internal persistence error"` (`Score: 9.0 = 3 × 3 / 1`)
- **What the user sees:** Logs wrap remote NNTP outages and authentication-required responses inside `"internal persistence error:"`, misleading troubleshooting.
- **Steps:** Trigger a TLS drop (`task-403`, `task-409`) or missing-auth NNTP `480` (`Authentication required` in `harness/nntp_sim.py:555`; note `481` is `Authentication rejected` at line `545`).
- **Measurement:** Verbatim strings recorded in retained stderr log (`results/j7t-err.txt:5`) and `results/empirical-summary.md:96`:
  - `"internal persistence error: NNTP crawl error (TransientRemote): connection interrupted"`
  - `"internal persistence error: NNTP crawl error (UserOrConfigAction): NNTP status 480"`
- **Cause:** `crates/engine/src/jobs/crawl.rs:528-529` wraps NNTP errors in `ContractError::Persistence`, `crates/contracts/src/error.rs:34` prepends `"internal persistence error:"`, and `crates/server/src/worker.rs:1427-1430` logs the formatted string instead of the classified remote error (`crates/server/src/failure_text.rs:74-104`).
- **Smallest fix:** Emit the classified NNTP detail at the worker log site without the persistence wrapper (leaving frozen contracts untouched).
- **Regression test:** Capture logs for TLS drop, NNTP `480` (auth required), NNTP `481` (auth rejected), and a real SQLite error; assert remote/auth wording for NNTP errors and persistence wording only for SQLite.

---

### 5. Recurring auto-grouping and crawl ingest hold the global writer for 6–14 s (`Score: 8.3 = 5 × 5 / 3`)
- **What the user sees:** Background grouping and ingest transactions hold the single SQLite writer for multiple seconds under slow I/O, leaving competing writes waiting behind them.
- **Steps:** Run crawl ingest and post-crawl grouping on `root-100m` under calibrated 10-worker `slow_io.py` contention and inspect `WARN a write kept all others waiting` (`results/deep-probes-100m.json:385`).
- **Measurement:**
  - `crates/engine/src/catalog/auto_grouping.rs:599:31` (6× observed): **`14,055 ms`, `13,632 ms`, `12,892 ms`, `12,092 ms`, `8,497 ms`, `5,766 ms`**.
  - `crates/engine/src/catalog/crawl_ingest.rs:642:31` (1× observed): **`6,062 ms`**. *(Approximate observational note from `empirical-summary.md:26`: `job 7` ran ~`400 art/s`; no matched 1M timed baseline exists, so no slowdown ratio is claimed.)*
- **Cause:** `crates/server/src/grouping.rs:18,50-73` submits `5,000` files per transaction under the **ordinary writer** (not `lock_after_others`), expanding across keys/members (`auto_grouping.rs:294-297,430-469,599-681`). `crawl_ingest.rs:642` **already uses `lock_after_others()`**, but `crates/engine/src/jobs/crawl.rs:1997-2012` coalesces chunks up to `25,000` observations (`ingest.rs:9`) when busy, holding the writer through lookups, storage, projections, coverage, and commit (`crawl_ingest.rs:642-714`).
- **Smallest fix:** Move `auto_grouping` to `lock_after_others`, bound regroup fan-out, and shrink both grouping and crawl-ingest commit batches adaptively when measured hold time exceeds a target budget (e.g., `250 ms`) or foreground writers wait.
- **Regression test:** Ingest `250k` articles and trigger regroup on `10.5M` files under slow I/O while sending foreground writes every `100 ms`; assert bounded lock holds and identical final sets/coverage after kill and reopen.

---

### 6. Automatic crawl takes over a manually paused group and starves resume (`Score: 7.5 = 3 × 5 / 2`)
- **What the user sees:** Pausing a `250,000`-article manual crawl (`job 4`) at `2,000` (`0.8%` computed; UI rounds to `1%`) and clicking **Resume** left `job 4` still `queued` at the last sample, `239.759 s` into completion polling.
- **Steps:** Start a `250k` crawl on `alt.binaries.test.crawltarget` on `root-100m`, pause at `2,000`, then immediately resume (`results/journeys-1-6-100m.json:465-480,593-601`).
- **Measurement:** `resume_to_end_ms: 240,220.2 ms` (resume-request-plus-completion-poll window, not HTTP POST latency); `tail_history` recorded `job 4` still `queued` at `2,000/250,000` (`pct: 0.8`) at `239,759 ms`. Separate follow-up observation (`results/empirical-summary.md:26-27`): auto-queued `job 7` (`228,000` articles) ran ahead of `job 4`, which later finished showing `1/1`.
- **Cause:** `crates/server/src/scheduler.rs:537-558` excludes `paused` scans from the occupied-group set, letting lines `575-625` enqueue an automatic scan. `crates/engine/src/jobs/group_crawl.rs:222-239` and `crates/server/src/worker.rs:875-892` allow only one running crawl per group. `frontend/src/components/JobList.tsx:103-126` does not name the blocking job.
- **Smallest fix:** Suppress automatic scans overlapping an unfinished manually paused crawl of the same group/epoch; when a conflict exists anyway, show `"Queued behind automatic crawl #N"`.
- **Regression test:** Pause a `250k` manual crawl at `2,000`, fire scheduler ticks, resume, and assert no competing auto-scan steals the group.

---

### 7. Six-download queue observation takes 272.2 seconds during crawling (`Score: 6.7 = 4 × 5 / 3`)
- **What the user sees:** Queuing six small files (`4×2 MiB` archives + `2` small videos) during an active crawl yields a **`272.2 s` (4.5 min)** observation window.
- **Steps:** Queue `jobs 8–13` on `root-100m`, set `at_once=2`, resume queue while crawling, and poll jobs sequentially (`results/journeys-1-6-100m.json:1166-1202`; `harness/drive_journeys.mjs:1120-1129`).
- **Measurement:** Total queue-resume and sequential-observation window **`272,177.7 ms`** (vs `320.7 ms` in `smoke-1m-v5.json`, which had pre-existing downloads and an already-covered crawl). Sequential poll windows: jobs `8` (`90,112 ms`) and `9` (`90,234 ms`) timed out polling with no terminal state in JSON; job `10` succeeded at `86,740 ms`; jobs `11–13` were observed `succeeded` in `314 / 309 / 1 ms` windows (relative timing to crawl end unrecorded). **4/4 archive SHA-256 hashes matched `sample_payload.bin`.**
- **Cause:** `crates/engine/src/jobs/mod.rs:374-426`, `crates/server/src/worker.rs:1018-1023,1107-1111`, and `crates/engine/src/storage/intents/staged.rs:363,389,466,515-516` acquire the contended global writer for claim, partial lookups, staging, progress persistence, and checkpoints. The exact share of elapsed time spent waiting on individual checkpoints was not measured. *(Distinct from `REVIEW.md` F-010 disk reserve.)*
- **Smallest fix:** Bound background writer holds (`#5`, `#10`, `#17`), move read-only partial lookups to readers, and coalesce non-checkpoint progress writes.
- **Regression test:** Timestamp enqueue → claim → first byte → checkpoint wait → done concurrently for all 6 jobs during crawl; require bounded time-to-first-byte and 4/4 SHA-256 matches.

---

### 8. Sender equality filter misses the indexed `few_of_sender` shortcut (`Score: 6.0 = 3 × 4 / 2`)
- **What the user sees:** Filtering Photos by one sender hits **`1,978.04 ms` worst** (`140.60 ms` median idle).
- **Steps:** `POST /api/v1/query` with `member_selector: { node: "leaf", value: { op: "eq", field: "sender", value: "poster001@test.invalid" } }` on `root-100m` (`harness/drive_journeys.mjs:507-512`).
- **Measurement:** Idle **`140.60 ms` median / `1,978.04 ms` worst**; crawl `125.30 ms` median / `125.53 ms` worst (`results/journeys-1-6-100m.json`).
- **Cause:** `crates/engine/src/catalog/browse.rs:686-704` recognizes sender equality only inside the grouping path, not in `member_selector` (`browse.rs:1231-1249`), bypassing the indexed `few_of_sender` shortcut (`browse.rs:706-741,904-910`).
- **Smallest fix:** Recognize simple sender equality in ordinary `member_selector` and route through `few_of_sender`.
- **Regression test:** Cold-query `poster001@test.invalid` across 5,000 senders; assert index usage, identical ordered IDs, and `< 200 ms` latency under contention.

---

### 9. Common FTS search walks newest nonmatching rows and returns a scope upper bound (`Score: 5.3 = 4 × 4 / 3`)
- **What the user sees:** Searching `"landscape"` took **`2,134.23 ms` idle median / `2,150.55 ms` crawl median**, with the last sample in each phase returning zero rows. The separate **`2,767.2 ms`** deep probe captured zero items, `pending: true`, and a scope upper bound of `4,109,871`, with `final_is_exact: false` on the final poll. By code inspection, while advancing empty continuation pages, `browseCatalog.ts:214-232` emits `"Still searching…"` in a visually hidden live region, then replaces it once results publish; for populated pending responses, `BrowseView.tsx:687-693` renders the qualified `"up to 4,109,871"` count and visible `"Counting…"`.
- **Steps:** `POST /api/v1/query` with `search_phrase: "landscape"` on `root-100m` (`results/journeys-1-6-100m.json:133-146,770-783`, `results/deep-probes-100m.json:4-24`). *(Caveat: `deep_probes_100m.mjs` re-polled page 1 without advancing `next_cursor`, so its `15.1 s` wait does not prove a permanent UI hang; the empty pending API response was not observed rendered in Chrome.)*
- **Measurement:** Idle median **`2,134.23 ms`** (worst `2,299.16 ms`), crawl median **`2,150.55 ms`** (worst `2,263.19 ms`), sample range `1,769.33–2,299.16 ms`; separate deep first call **`2,767.2 ms`** (`items: 0, pending: true, total_distinct: 4,109,871`; final deep response `final_is_exact: false`). Actual matches: **`375,000`** cross-type FTS hits (`results/empirical-summary.md:57`) / ~**`200,000`** seeded photo matches (`harness/seeder/src/main.rs:473-480,519-546`).
- **Cause:** `crates/engine/src/catalog/browse.rs:27,626-638` rejects FTS-led collection above `20,000` matches and falls back to date-order walking (`911-918`) with per-row correlated `MATCH` probes (`crates/engine/src/query/mod.rs:473-482`), hitting the `1,500 ms` budget (`browse.rs:39,934-974`). `quick_total` returns `size.files` while `pending=true` (`browse.rs:1255-1265,1307-1329`). *(Note: `BrowseQueryControls.tsx:282,364-399,431` already provides removable search chips, Clear all, and Save search.)*
- **Smallest fix:** Add an FTS-led filtered candidate branch (Effort `3`, scoped to `browse.rs` when date-order selectivity fails); omit the scope upper bound when a filter/search is active and `pending=true`; make `"Searching for <term>…"` + elapsed time visible alongside skeletons.
- **Regression test:** Place `375k` cross-type hits (~`200k` photos) behind a large newer nonmatching prefix; follow real continuation cursors and assert first matching rows `< 2 s`, no catalog-wide upper bound displayed as a match count while pending, and exact photo-scoped final count (`200,000`, pre-visibility filter).

---

### 10. Tier A read-only backup holds the global writer for 45.8 seconds (`Score: 5.0 = 2 × 5 / 2`)
- **What the user sees:** Triggering a settings/intent backup (`Tier A`) times out the HTTP client at **`60.0 s`** and holds the global writer for **`45.8 s`**.
- **Steps:** `POST /api/v1/backups { "tier": "tier_a" }` on `root-100m` (`250k` sets, `results/deep-probes-100m.json:288-291,385`).
- **Measurement:** Client timed out at **`60,008.7 ms` (`status: 0`)**; verbatim writer hold at `crates/engine/src/storage/lifecycle.rs:1077:34`: **`45,765 ms`**. *(Note: `lifecycle.rs:1076-1105` releases the writer before serialization, file write, sync, and receipt creation; the exact publication timestamp was not logged, though `empirical-summary.md:101` separately reported the JSON file existed afterward.)* *(Distinct from `REVIEW.md` F-001/F-002.)*
- **Cause:** `crates/engine/src/storage/lifecycle.rs:1076-1086` acquires `catalog.lock()` (global writer) for a deferred read transaction encompassing the `sets` and `set_members` export queries at lines `1030-1045`.
- **Smallest fix:** Read the Tier A snapshot on `open_dedicated_read_connection()` and acquire the writer only briefly to persist the receipt.
- **Regression test:** Export Tier A on `250k` sets during continuous foreground writes; verify zero multi-second writer holds and successful restore.

---

### 11. Grouped and threaded cold views wait before building provisional samples (`Score: 4.5 = 3 × 3 / 2`)
- **What the user sees:** Cold grouped and threaded queries stall `649–881 ms` before returning provisional results.
- **Steps:** Call `POST /api/v1/query/grouped` (Photos by sender) and `POST /api/v1/query/thread-nodes` (Videos) on `root-100m`.
- **Measurement:** Grouped idle `62.79 ms` med / **`786.99 ms` worst** (`63.64 / 64.42 ms` crawl); threaded idle `63.16 ms` med / **`649.29 ms` worst** (`61.77 / 191.32 ms` crawl; separate deep probe **`880.6 ms`**, `pending: true, branches_len: 50`).
- **Cause:** `crates/engine/src/catalog/grouped_list.rs:35-37,784-816` waits up to `700 ms` before sampling; `threaded.rs:647-659,673-688` waits then allows another `600 ms` for sampling (`browse.rs:43-45,801-814`).
- **Smallest fix:** Start provisional sampling immediately on cold large requests with one shared wall-clock budget.
- **Regression test:** Request uncached sender groups and video branches during ingest; assert provisional output `< 200 ms` and exact eventual totals.

---

### 12. Crawl job details lose original totals and lack per-job waiting reasons (`Score: 4.0 = 3 × 4 / 3`)
- **What the user sees:** After a TLS drop at `6,000/100,000`, Job details/API report **`94,000/94,000`**. After `job 4` (`2,000/250,000`) waited behind auto-queued `job 7`, follow-up observation showed **`1/1`** (completed bars are hidden on the main row per `JobList.tsx:117-126,139-144`). Separately, a crawl queued during a stale-port outage (`task-312` `job 10`) stayed `queued`, `attempts: 0` for `>3.5 min` with no per-job reason (though `AppShell.tsx:465-467` shows a global outage banner for detected outages).
- **Steps:** Trigger TLS drop (`task-403`), pause/resume overlap (`results/empirical-summary.md:27,89`), and stale-port enqueue (`task-312`, `empirical-summary.md:95`).
- **Measurement:** `task-403`: `6,000/100,000 → 94,000/94,000` (group coverage remained exact `100,000/100,000`); `job 4` follow-up: `2,000/250,000 → 1/1`; `task-312` `job 10`: `>3.5 min queued, attempts=0`.
- **Cause:** `crates/engine/src/jobs/crawl.rs:1304-1378,1885-1907,2111-2119` resets `done=0` per run and shrinks `total` to remaining work; `crates/server/src/worker.rs:1403-1410` falls back to `1/1` when `total == 0`; `crates/server/src/api.rs:1998-2030` returns durable job rows without live provider-hold reasons (`connections.rs:101-128`). *(Whether `job 10` was pre-claim held or refunded on transient requeue is listed in Suspicions #6.)*
- **Smallest fix:** Persist the original target range, report `"This run"` separately from cumulative coverage, replace the `1/1` fallback on header crawls with `"Already covered by another crawl"`, and attach live `waiting_reason` / next-probe timestamp to job API rows while hiding raw retry-budget `attempts` during provider waits (`JobList.tsx:123,139-149`).
- **Regression test:** Repeat TLS-drop-at-6k, overlapping auto-crawl, and outage-before-claim cases; assert monotonic `100,000/100,000`, zero fictitious `1/1`, and visible per-job waiting reason with automatic claim after recovery.

---

### 13. Category sender hide-policy and delete **plan** endpoints fail at the 30 s deadline on 100M (`Score: 3.3 = 2 × 5 / 3`)
- **What the user sees:** The sender hide-policy planning API request (`action: "hide"`) and the photo delete planning API request hang past `30 s` on 100M; even on 1M, planning an 8-file photo delete took `2.4 s`, while `CategoryDialogs.tsx:34-51,75-89` tells users *"You can delete them without waiting for this."* *(Note: ordinary **Hide** directly calls `applyCategoryPolicy` at `CategoryFacetsPanel.tsx:105-108` without calling `/policy/plan`, whereas **Block** is a code-confirmed consumer of `/policy/plan` at `CategoryDialogs.tsx:122-124` whose own latency was not measured. Actual delete execution was also not timed.)*
- **Steps:** `POST /api/v1/categories/policy/plan` (`sender="user0100@test.invalid"`) and `POST /api/v1/categories/delete/plan` (`sender="user0101@test.invalid"`) on `root-100m` (`harness/drive_journeys.mjs:1210-1232`).
- **Measurement:** `category_hide_plan`: **`30,009.9 ms` (`status: 0`)** vs `67.7 ms` in `smoke-1m-v5.json`; `category_delete_plan`: **`30,001.6 ms` (`status: 0`)** vs **`2,423.3 ms`** for `8` files in `smoke-1m-v5.json`. *(Distinct from `REVIEW.md` F-013 rule semantics.)*
- **Cause:** `policies/mod.rs:742-753` → `query/expr.rs:212-216,251-260` builds `identified UNION ALL unidentified`; `migrations/0014_scale_catalog.sql:106-112` excluded `unidentified` files from the sender index (confirmed SQL path; its exact share of the 30 s elapsed time was not separately profiled). `group_removal.rs:969-977` takes the shared writer even for read-only delete preview and forces `Drive::Files` (`878-904`).
- **Smallest fix:** Add a partial sender index covering `unidentified` files in a new migration; move delete preview onto the dedicated TEMP-capable reader (`group_removal.rs:596-603`) driving simple sender rules from indexed IDs.
- **Regression test:** Run `EXPLAIN QUERY PLAN` for `user0100` policy plan on 100M (both branches index-searched) and time `user0101` delete plan (`< 2 s`) alongside concurrent writes with identical affected counts.

---

### 14. Tier B 100M backup holds HTTP open past 5 minutes (`Score: 2.7 = 2 × 4 / 3`)
- **What the user sees:** Triggering a full Tier B catalog backup (`32.2 GB`) keeps the HTTP request open for minutes with no async job handle; in our run the client failed after `5 min 06 s`.
- **Steps:** `POST /api/v1/backups { "tier": "tier_b" }` on `root-100m` with a `600 s` client deadline (`harness/deep_probes_100m.mjs:375-418`, `results/deep-probes-100m.json:292-304`).
- **Measurement:** Returned `TypeError: fetch failed` at **`306,106.7 ms`** (underlying cause unresolved); the harness subsequently killed `bindiggity-app.exe` during teardown. Afterward, a **`12,810.5 MB` `.tierb-*.tmp`** file was observed on disk (cannot prove client disconnect alone orphaned it; restart cleanup already exists at `backup_upkeep.rs:314-326`). Combined Tier A + Tier B probe WAL growth: **`465.5 → 504.5 MB`** (max concurrent browse sample `472.5 MB`). Copy-rate extrapolation *excluding verification* (~`42 MB/s`): ~`13 min` for `32 GB`, ~`24 min` *est.* for `60 GB`.
- **Cause:** `crates/server/src/backups_api.rs:225-235,274-288` keeps the HTTP request open across the entire backup copy and verification lifecycle.
- **Smallest fix:** Return `HTTP 202` with a durable job ID, copied-bytes progress, and cancellation; release the source snapshot before verification (`lifecycle.rs:448-456`).
- **Regression test:** Start a Tier B backup, disconnect the HTTP client mid-copy, reconnect to poll status, and verify clean completion (or cancellation + temp cleanup on restart) with valid checksum.

---

### 15. Storage diagnostics failed under a 30 s client deadline on 100M (`Score: 2.5 = 1 × 5 / 2`)
- **What the user sees:** Opening storage diagnostics after heavy activity on 100M failed under a configured 30-second deadline and was reported as a timeout in the empirical notes (`Frequency: 1` = rare end-of-run diagnostic check; `Pain: 5` = timeout per rubric).
- **Steps:** `GET /api/v1/storage/diagnostics` at end of `root-100m` run (`results/journeys-1-6-100m.json:8856-8858`).
- **Measurement:** Request failed with **`error: 0`** under the harness's configured `30 s` deadline (`harness/drive_journeys.mjs:142-180,1252-1254`; reported as a timeout in `results/empirical-summary.md:86`). Exact elapsed time and error string were not retained.
- **Cause:** Potential synchronous contributors: `crates/server/src/api.rs:3398-3404` waits synchronously for `crates/engine/src/storage/lifecycle.rs:210-262` (1,000 spaced 200-ID range counts per large table) and `281-287` (6 recursive directory tree walks). Exact phase split was not profiled.
- **Smallest fix:** Return cheap file sizes and SQLite page stats immediately; compute sampled row estimates and tree walks asynchronously.
- **Regression test:** Call diagnostics cold right after heavy writes; require initial response `< 200 ms` with async estimates arriving cleanly.

---

### 16. Playback API says `"cannot play the converted video"` when `codecs` is omitted (`Score: 2.0 = 1 × 2 / 1`)
- **What the user sees:** Calling `/api/v1/playback/{65,66}` (WebM VP9 and AVI MJPEG) without `?codecs=...` returns `mode: "direct", status: "unsupported", transcode_available: false, transcode_enabled: false, reason: "This browser cannot play the converted video."`.
- **Steps:** `GET /api/v1/playback/65` and `/66` omitting `codecs` (`results/deep-probes-100m.json:68-107`). *(Frequency `1`: omitted `codecs` is not established as a normal frontend interaction; real player supplies `canPlayType` results.)*
- **Measurement:** `playback_webm_65`: `68.9 ms`, `playback_avi_66`: `158.4 ms`, both returning the converted-video string despite `transcode_enabled: false`.
- **Cause:** `crates/server/src/playback_api.rs:201-208` defaults missing `codecs` to empty string. `crates/engine/src/media/playback.rs:298,373-377` checks `plays("vp9") == false` and returns the converted-video string before conversion policy is checked (`playback_api.rs:319-327`).
- **Smallest fix:** Distinguish unreported capabilities (`"Browser playback support was not reported."`) from explicit lack of VP9 (`"This browser does not report VP9 support, required for conversion."`).
- **Regression test:** Hit both fixtures with omitted `codecs`, explicit VP9, explicit non-VP9, and conversion on/off; verify coherent `mode`, `availability`, and `reason`.

---

### 17. One-time `rejoin` migration holds the global writer for up to 38.0 seconds (`Score: 1.7 = 1 × 5 / 3`)
- **What the user sees:** While the one-time legacy split-file rejoin runs on an upgraded/seeded catalog, five observed background batches held the global writer for `9.8–38.0 s` each. *(Frequency `1`: `crates/server/src/rejoin.rs:1,26-34` runs once per catalog and exits when complete.)*
- **Steps:** Run `root-100m` under calibrated slow I/O and inspect `WARN a write kept all others waiting` (`results/deep-probes-100m.json:385`).
- **Measurement:** Verbatim holds at `crates/engine/src/catalog/rejoin.rs:203:31`: **`38,032 ms`, `37,246 ms`, `27,789 ms`, `9,892 ms`, `9,773 ms`**.
- **Cause:** `crates/engine/src/catalog/rejoin.rs:29-34,63-96,202-241` holds the writer and an immediate transaction while scanning `50,000` file IDs, joining segments/articles/locations, reparsing subjects, relocating up to `5,000` parts, and pruning originals; `crates/server/src/rejoin.rs:49-65` sleeps only *after* committing.
- **Smallest fix:** Discover candidates on a dedicated reader; revalidate and apply small adaptive batches under `lock_after_others`.
- **Regression test:** Run legacy rejoin on the stressed 100M fixture while issuing queue moves every `100 ms`; verify bounded holds and equivalent final memberships after kill/restart.

---

## Separate Short Suspicions List (Not Yet Reproduced)

1. **Multi-thousand-row continuous scrolling blink/jump:** Chrome scroll tested 100 rows (default page size) with 0 empty-scroller samples/reversals; `Continuous scrolling` (`Unlimited`, 400-row batches) across 4,000+ rows with live thumbnail arrivals and crawl inserts still needs a live run.
2. **Real WebView2 playback of VP9 WebM & converted AVI:** API probe omitted `codecs`, so native WebView2 VP9 playback and end-to-end `transcode_enabled` remain untested.
3. **True encrypted exFAT hot-unplug & `ENOSPC`:** Verified `subst W:` removal and `slow_io.py` contention; real USB/BitLocker/VeraCrypt tail latencies and live `ENOSPC` mid-crawl/download remain untested without Admin elevation.
4. **Search supersession under real frontend `AbortController`:** Harness used `Promise.all` (3.1 s wall), so aborted-request SQLite reader burn was not tested.
5. **100M-scale `catalog.db-wal` checkpoint debt:** WAL reached `504.5 MB` (above `64 MiB` target and `256 MiB` backpressure threshold), but physical size alone does not confirm uncheckpointed frames from pinned readers vs reuse.
6. **Cause of `task-312` `job 10` `queued` / `attempts=0` state:** Whether `job 10` was skipped pre-claim by a provider hold (`worker.rs:868-880`) or transiently requeued with its retry counter refunded (`jobs/mod.rs:604-608`) was not distinguished in retained logs.

---

## UX & Product Assessment

### A. Steps That Take Too Many Clicks or Need Explaining
1. **Adding a group by name:** `Groups → Find groups → Add a group by name → Follow → Start` requires waiting `6.8 s` for Follow before clicking a separate Start, whereas directory results offer **`Follow and start`** (`GroupDirectory.tsx:111-113,132-151`).
2. **Running a custom/range crawl:** `Groups → Your groups → Settings → Crawl more → What to crawl → Crawl now → Show this crawl` buries range controls under Settings, with overlapping labels (`GroupPanel.tsx:56-82`, `GroupCrawl.tsx:108-142`).
3. **Pause vs Stop scope:** Group rows say **Stop/Start** while job rows say **Pause/Resume**; pausing one job lets auto-crawl take over the group (`NewsgroupsView.tsx:127-133,269-273`). Rename to **Pause group** vs **Pause this crawl**.
4. **Finding continuous scrolling:** `Photos → 100 per page → Unlimited` sounds like loading 4M rows into RAM; it actually enables virtualized 400-row batches (`pageSize.ts:4-10`). Rename to **Continuous scrolling**.
5. **Opposite filter buttons labeled identically:** `Photos → Filters → Text → Contains / Does not contain` both render **`Add`** (`frontend/src/components/TextFilters.tsx:70-93`; observed in `results/deep-probes-100m.json` `deep_ui_scroll.sampleButtons: ["Add", "Add"]`). Rename to **`Include`** and **`Exclude`**.
6. **Silent slow queue reorder:** `Queue → Select download → To the top` leaves the old order visible for up to `25.4 s` with no pending indicator (`DownloadQueue.tsx:258,293,335-336`).

### B. Top 5 Ideas from Download Managers & Media Browsers (Max 5)
1. **SABnzbd / NZBGet-style queue bar:** Show pending commands, active blocker (e.g., *"Waiting for background grouping, 12 s"*), speed, and next runnable item together in one glance.
2. **Everything-style foreground search:** Give the latest typed query absolute priority over background counts, stream first matching rows immediately, and count totals separately.
3. **Immich-style continuous media browsing:** Default Photos and Videos to incremental `Continuous scrolling`, keep viewport/scroll position when returning from the viewer, and keep explicit paging optional.
4. **qBittorrent-style manual precedence:** Let an owner's explicit **Start / Resume** displace overlapping automatic crawls/grouping at the next safe batch boundary instead of queueing behind them.
5. **Compact-layout pinned filter chips:** `BrowseQueryControls.tsx:282,364-399,431` already implements removable search/filter chips, Clear all, and Save search — keep those existing chips pinned when scrolling down long lists or on narrow windows so active filters stay visible.

### C. What to Remove or Simplify
1. Trim the page-size dropdown from 9 choices to **`Continuous scrolling`**, **`100`**, **`500`**, and an advanced input (honoring existing saved values).
2. Consolidate group `Start`, `Stop`, `Crawl more`, and `Recrawl` into one group-level **Crawl** menu (`New`, `Older`, `Custom range`, `Check missing`), keeping per-job controls under troubleshooting.
3. Hide raw retry-budget `Attempts X of Y` counters during provider outages; show technical classes only under troubleshooting details.
4. Remove catalog-wide upper bounds (`"up to 4,109,871"`) from active search/filter headers; show loaded rows + `"Counting…"` until exact counts arrive.
5. Replace the two identical `Add` buttons in `TextFilters.tsx` with `Include` and `Exclude`.
6. **Keep** the virtualized list, skeleton placeholders, provider-recovery notice, and durable job/intent machinery — fix their scheduling and labels rather than replacing them.
