# Experimental Probe Checklist

**Baseline:** `main` at `d87f8ed`. Run each applicable probe idle and during sustained dual-provider crawling on the largest feasible catalog, with encrypted exFAT I/O contention.

**Instrument every run:** input-to-paint, first useful content, maximum animation-frame gap, HTTP latency, SQLite writer wait/hold time, WAL growth, job transitions and simulator ground truth. Flag responses over **200 ms**, useful content over **2 s**, freezes over **500 ms**, and any unexplained discrepancy.

Paths below use `E/` = `crates/engine/src/`, `S/` = `crates/server/src/`, `D/` = `crates/desktop/src/`, `F/` = `frontend/src/`.

## Journey 1 — Start and reach a usable list

- **Cold launch:** Start after clearing the filesystem cache with a large outstanding WAL. Measure process start → window → authenticated workspace → first selectable row. Separate catalog, state and ready timings. `D/app.rs:278–349`
- **Interrupted-work startup:** Seed hundreds of interrupted downloads, pending deletions and crawl leases. Restart and measure recovery time before the first usable list, plus remaining orphaned work. `S/api.rs:91,144–155`
- **Encrypted drive remount:** Relaunch after remounting the same encrypted volume with a changed GUID, then with the drive absent. Verify correct catalog selection, actionable error and no accidental empty catalog. `D/bootstrap.rs:115–119,184–227`
- **First expensive browse:** Immediately open the largest group and search for a rare filename while startup jobs resume. Measure time to actual matching rows separately from skeletons and pending counts. `F/components/browseCatalog.ts:210–262`

## Journey 2 — Crawl, finish, stop and resume

- **Out-of-order tail:** Delay the earliest of the last ten OVER requests by 45 seconds while later requests finish. Measure frozen progress, buffered results and time from delayed response to committed completion. `E/jobs/crawl.rs:1939–1944,1993–2012`
- **False 100%:** Finish a large crawl with heavily fragmented coverage and slow disk writes. Measure last reported 100% → terminal job state, coalescing/optimization duration and concurrent UI latency. `E/jobs/crawl.rs:2086–2122`
- **Sparse provider:** Advertise 1M article numbers with 30% holes and overlapping Message-IDs on provider B. Compare displayed headers, scanned rows, inserted rows and unique files independently. `E/jobs/crawl.rs:1131–1135,1172–1175`; `F/components/crawlProgress.ts:140–143`
- **One silent crawl:** Stall one provider for several minutes while another group progresses normally. Measure per-job silence, aggregate warning visibility, restart attempts and eventual explanation. `F/components/crawlProgress.ts:127–143`; `S/stuck_jobs.rs:153–170`
- **Stop under writer pressure:** Stop during a large ingest commit with later chunks already fetched, then immediately resume. Verify stop acknowledgement, released leases, contiguous coverage and no skipped backfill. `E/jobs/crawl.rs:1119–1187,1950–1955`
- **Catch-up into older history:** Exhaust the newest range, transition into older headers, and cross the configured retention date mid-batch. Verify the reported stopping reason and remaining coverage against simulator truth. `E/jobs/crawl.rs:1474–1483,2031–2043,2096–2108`

## Journey 3 — Scroll, filter, search, sort and thread

- **Virtualization stress:** Load 20,000+ rows, fling through multiple screens, reverse direction and resize the pane while thumbnails arrive. Record blank frames, unexpected anchor displacement and maximum frame gap. `F/components/LongList.tsx:92–155`
- **Live-list displacement:** Park at rows 4,950 and 5,050 while a crawl inserts 6,000 newer matches. Verify stable visible IDs and pixel offsets, truthful waiting indicator and complete results after refresh. `F/components/browseCatalog.ts:62–97`
- **Query supersession:** Enter five distinct searches 150 ms apart, change sort, then clear the filter before responses finish. Measure last-input latency, stale-result paints and obsolete requests still consuming resources. `F/components/browseCatalog.ts:175–247`
- **Grouped refresh:** Collapse several large groups mid-list, then ingest records belonging above and inside them. Compare heading counts, expanded members, retained folds and scroll position before and after explicit refresh. `F/components/browseCatalog.ts:70–76,324–336`
- **Threaded deep paging:** Expand three levels, load over 5,000 leaves, change policy during paging, then continue scrolling. Measure recovery from rejected cursors, duplicated/missing leaves, lost expansion and repeated reloads. `F/components/ThreadedBrowseView.tsx:214–249,268–329`; `E/catalog/threaded.rs:452–471`

## Journey 4 — Preview images and video

- **Photo dwell boundary:** Step through 100 large photos at 100 ms, 340 ms and 400 ms intervals with a preview larger than 512 physical pixels. Count full-image requests, stale paints and final-selection latency. `F/components/PanePreview.tsx:13–36`
- **Late thumbnail responses:** Alternate cached and uncached videos while delaying earlier still requests. Verify thumbnail and duration always belong to the selected file, and abandoned requests release resources. `F/components/VideoStill.tsx:17–33`
- **Playback switching:** Start a converted video, seek repeatedly, then immediately open another video and a photo. Measure old audio lifetime, obsolete streams, worker occupancy and incorrect seek completion. `F/viewer/MediaPlayer.tsx:134–207,285`
- **Connection starvation:** Limit each provider to two connections, saturate crawling and downloads, then open an uncached preview. Measure time to first image/frame, connection allocation and crawl recovery after closing. `E/jobs/crawl.rs:1971–1983`

## Journey 5 — Download queue, resume and NZB export

- **Queue preemption:** Queue 30 multipart files, run four concurrently, move waiting jobs to the front, reduce concurrency to one and select Start Now. Compare displayed order, actual BODY requests and active-job count. `S/download_queue.rs:211–264`; `E/jobs/queue.rs:92–146`
- **Pause at the checkpoint boundary:** Pause just before 10 seconds or 256 MiB of unsaved work, with parts still landing. Resume immediately and after restart. Compare reported bytes, saved extents, repeated BODY requests and final hash. `E/retrieval/assemble.rs:22–31,471–488`
- **Timed pause:** Pause for one minute, restart halfway through, and let the deadline pass while offline or under global pause. Verify correct hold reason and automatic continuation when the final restriction clears. `S/download_queue.rs:293–317,357–374`
- **Finalization stall:** Throttle disk flushes as the final multipart segment lands. Measure 100% → published file, job terminal state and whether finishing work remains indefinitely unexplained. `S/worker.rs:1100–1122,1398–1418`
- **Large NZB export:** Export 10,000 files containing incomplete multipart sets while browsing. Cancel once, retry, accept incomplete export and parse saved XML. Measure UI stalls, memory, cancellation latency and exact file/segment counts. `E/nzb/mod.rs:1227–1235`; `F/components/nzbExport.tsx:26–50`

## Journey 6 — Hide, block and delete while browsing

- **Sequential selection actions:** Select the maximum supported individual-file selection, hide and undo it, then block another selection. Interrupt halfway through. Measure request count, total wall time, partial completion and truthful feedback. `F/components/selectionMenu.ts:31–49`
- **Category planning contention:** Plan deletion of a category matching 1M files, change the category twice during planning, and issue a bookmark write. Measure superseded-plan cancellation, writer hold time and bookmark latency. `E/catalog/group_removal.rs:956–981`
- **Large category execution:** Confirm deletion of 100,000 files containing protected, shared and locally downloaded entries. Compare plan versus actual removals, writer monopolization and unrelated browse responsiveness. `E/catalog/group_removal.rs:983–1032`
- **Large group removal:** Remove a multi-million-article group containing cross-posts while crawling another group. Track progress per 2,000-article step, intervening user-write latency and survival of shared articles. `E/catalog/group_removal.rs:57,648–724`
- **Blocked-copy cleanup:** Block a broad category with local-copy deletion enabled, including locked files and cached previews. Compare deleted/kept counts, physical files and post-operation preview availability. `S/api.rs:2824–2835`; `S/automation.rs:245`

## Journey 7 — Failures and crash recovery

- **Provider outage:** Drop both TLS connections mid-OVER and mid-BODY, restore B first and A later. Measure retry/backoff, job recovery, duplicate delivery and accuracy of waiting messages. `S/worker.rs:1420–1448`; `S/connections.rs:169`
- **Writer-induced apparent hang:** Impose a sustained long catalog write while a network job also stops advancing. Release the writer and measure whether watchdog detection resumes and the job recovers or explains itself. `S/stuck_jobs.rs:153–170`; `E/catalog/repository.rs:1297–1358`
- **Drive disappearance:** Dismount the encrypted volume during simultaneous ingest and download, then remount within one second and repeat with a ten-second absence. Measure detection, shell exit, warning visibility and next-launch integrity. `D/app.rs:169–192`; `E/storage/volume.rs:51–54`
- **Disk exhaustion:** Run multiple downloads plus crawling until available space approaches the reserve. Measure actual minimum free space, which jobs stop, actionable diagnostics and recovery after freeing space. `E/retrieval/assemble.rs:23–26`; `E/jobs/crawl.rs:1139–1143`
- **Hard kill during crawl/download:** Kill after an OVER response but before commit, then separately after writing a segment but before checkpoint. Reopen repeatedly through the retry limit. Verify lease removal, durable coverage, file hashes and explicit exhausted-attempt errors. `E/jobs/mod.rs:311–338`; `E/retrieval/assemble.rs:229–245`
- **Hard kill during deletion/publication:** Kill between filesystem changes and catalog reconciliation. Verify every managed path against database ownership after two restarts, including pending deletion and publication records. `S/api.rs:144–155`

## Journey 8 — Backup, restore and upgrade

- **Full backup under sustained crawl:** Start a manual full backup of the largest catalog while ingest continues. Measure WAL growth, free-space consumption, backup throughput, checkpoint recovery and browse latency throughout snapshot validation. `E/storage/lifecycle.rs:443–504`; `S/backups_api.rs:75–110`
- **exFAT restore space amplification:** Restore with enough space for one additional catalog copy but insufficient space for two, then repeat with ample space. Measure peak storage, failure cleanup and preservation of the original catalog. `E/storage/lifecycle.rs:587–615,729–756`
- **Settings restore during activity:** Restore a bundle containing offline mode, rules, watches and bookmarks while downloads and previews are active. Verify immediate enforcement, restored counts, cache invalidation and queue state. `S/backups_api.rs:328–345`
- **v18 → v20 upgrade interruption:** Seed realistic job history with queued, paused, finished and interrupted downloads. Kill during migration, reopen twice and verify schema version, job IDs, queue ordering and startup time. `E/catalog/repository.rs:845–869,967–1008`; `migrations/0019_download_queue.sql:4–8`
- **Post-upgrade watch amplification:** Enable set-scoped watches, ingest late set members and retag a very large set. Measure transaction duration, dirty-file growth, duplicate notifications and missed matches. `migrations/0020_watches_follow_sets.sql:3–26`

**Highest-priority instrumentation:** correlate writer acquisition and release, job progress persistence, SSE delivery and WebView2 frame timestamps on one timeline. This distinguishes a genuinely stalled crawl from a progressing crawl whose UI cannot report progress.

Read-only design completed against `d87f8ed`. No files changed or live tests executed. AgentMemory MCP was unavailable.