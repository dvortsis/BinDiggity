{
  "task_id": "daily-use-audit-backend-rca",
  "status": "ready_for_review",
  "requirements": ["Read-only analysis of reproduced daily-use findings"],
  "commit_sha": "d87f8ed26142bb685e1bc0f99478d4088d972966",
  "files_changed": [],
  "tests_passed": 0,
  "tests_failed": 0,
  "tests_skipped": 0,
  "contract_changed": false,
  "security_impact": "None. No changes made.",
  "performance_impact": "The principal actionable causes are oversized writer transactions, synchronous aggregate waits, and query paths that discard selective indexes.",
  "blockers": ["AgentMemory MCP was unavailable. No tracking action could be recorded."],
  "evidence_paths": [
    "audit-report-2026-12-26-daily-use/results/empirical-summary.md",
    "audit-report-2026-12-26-daily-use/results/journeys-1-6-100m.json",
    "audit-report-2026-12-26-daily-use/results/deep-probes-100m.json",
    "audit-report-2026-12-26-daily-use/harness/drive_journeys.mjs",
    "audit-report-2026-12-26-daily-use/harness/deep_probes_100m.mjs",
    "audit-report-2026-12-26/REVIEW.md"
  ],
  "remaining_work": ["Implement and independently execute the proposed regressions."],
  "analysis_notes": {
    "scope": "Verified HEAD and crate sources against d87f8ed. No files edited or benchmarks rerun.",
    "paths": "C = crates/engine/src/catalog, J = crates/engine/src/jobs, E = crates/engine/src, S = crates/server/src, D = crates/desktop/src, H = audit-report-2026-12-26-daily-use/harness.",
    "score": "Each score is [frequency, pain, effort, frequency*pain/effort]. Scores are prioritization estimates.",
    "writer_evidence": "C/repository.rs:250-258,1303-1331,1368-1376 measures elapsed time after acquiring the shared writer. The logged holds are genuine. The supplied long-write log belongs to deep probes, so individual earlier journey requests cannot be attributed to specific logged holds with certainty."
  },
  "findings": [
    {
      "title": "Background rejoin monopolizes the writer for 38 seconds",
      "confidence": "Confirmed",
      "cause": "C/rejoin.rs:29-34,63-96,202-241 holds the writer and an immediate transaction while examining 50,000 file IDs, joining segments, articles and locations, parsing subjects, potentially relocating 5,000 parts and pruning originals. S/rejoin.rs:49-65 sleeps only after the transaction finishes.",
      "review_overlap": "None",
      "fix": "Discover candidates on a dedicated reader. Revalidate and apply small resumable batches under lock_after_others. Adapt batch size to measured lock duration.",
      "regression": "Run legacy rejoin on the stressed 100M fixture while issuing queue moves every 100 ms. Require bounded writer holds, responsive moves and equivalent final memberships after interruption and restart.",
      "score": [4, 5, 3, 6.67]
    },
    {
      "title": "Automatic grouping holds the writer for 14.1 seconds",
      "confidence": "Confirmed",
      "cause": "S/grouping.rs:18,50-73 submits 5,000 files per transaction. C/auto_grouping.rs:599-681 performs evidence reads, per-file membership lookups, key insertion and regrouping under the ordinary writer. Lines 294-297 and 430-469 expand the work across affected keys and existing members. A rules-version mismatch also resets the cursor to zero at 600-608.",
      "review_overlap": "None",
      "fix": "Use lock_after_others and smaller adaptive batches. Bound regrouping work as well as input-file count. Persist each completed cursor atomically.",
      "regression": "Start a full regroup on 10.5M files with overlapping keys. Measure foreground write latency and compare final sets, locked memberships and rejections against the existing implementation.",
      "score": [5, 5, 3, 8.33]
    },
    {
      "title": "Crawl batch aggregation amplifies slow-drive stalls",
      "confidence": "Confirmed",
      "cause": "J/crawl.rs:1997-2012 combines accumulated chunks while the writer is busy, up to 25,000 observations defined at C/ingest.rs:9. C/crawl_ingest.rs:642-714 holds the writer through disk checks, Message-ID lookups, per-candidate storage, grouping projections, identification, coverage and commit. The observed hold was 6.062 seconds. C/repository.rs:1338-1363 gives foreground writers priority only before acquisition.",
      "review_overlap": "None",
      "fix": "Adapt the commit limit downward when measured holds exceed the latency budget or foreground writers wait. Preserve atomic coverage and article publication for each committed prefix.",
      "regression": "Crawl 250k articles under calibrated contention. Issue pause and reorder requests during every batch. Assert bounded holds, complete coverage and duplicate-free recovery after process termination.",
      "score": [5, 5, 3, 8.33]
    },
    {
      "title": "Tier A read-only export takes the global writer for 45.8 seconds",
      "confidence": "Confirmed",
      "cause": "E/storage/lifecycle.rs:1076-1086 acquires catalog.lock() for a deferred read transaction. Lines 1030-1045 query sets and memberships using broad OR/subquery predicates. Publication subsequently reacquires the writer for the receipt at 325-347,1104. The log records a 45.765-second export immediately followed by a 27.789-second rejoin hold, consistent with a published file and a timed-out response.",
      "review_overlap": "None. Distinct from F-001 and F-002 restore concerns.",
      "fix": "Use open_dedicated_read_connection() for the consistent export snapshot. Retain the short receipt write. Optimize confirmed-set selection separately.",
      "regression": "Export Tier A on 250k sets while continuously committing foreground writes. Verify snapshot consistency, a discoverable receipt, no long export writer hold and successful restore.",
      "score": [3, 5, 2, 7.5]
    },
    {
      "title": "Queue move, add group and pause inherit background writer stalls",
      "confidence": "Shared blocking mechanism confirmed. Individual delay attribution inferred.",
      "cause": "S/download_queue.rs:406-412 and J/queue.rs:92-155 acquire the global writer before ranking just six active downloads. S/api.rs:1798-1809 and C/repository.rs:1905-1924 do likewise for group creation. S/worker.rs:497-502 and J/mod.rs:465-476 persist pause before signalling cancellation. These paths explain sensitivity to long writer holds. H/drive_journeys.mjs:1038-1042 measures pause POST plus state polling.",
      "review_overlap": "None",
      "fix": "Bound the background transactions above. Instrument writer acquisition wait separately from hold time. Preserve durable pause-before-cancel ordering.",
      "regression": "Repeat the six-job move, group creation and running-crawl pause during simultaneous rejoin, grouping and ingest. Require p95 below 200 ms and no multi-second stalls. Check persisted ordering and pause state after restart.",
      "score": [5, 5, 2, 12.5]
    },
    {
      "title": "Automatic crawl can take over a manually paused group",
      "confidence": "Confirmed scheduling mechanism",
      "cause": "S/scheduler.rs:537-558 explicitly excludes paused scans from the occupied group set. Lines 575-625 may consequently enqueue an automatic scan. J/mod.rs:479-490 resumes by changing state to queued. J/group_crawl.rs:222-239 excludes queued jobs whose group is already running. S/worker.rs:875-892 enforces that exclusion. This explains job 4 waiting behind job 7. H/drive_journeys.mjs:1052-1062 measures completion polling, not a 240-second resume POST.",
      "review_overlap": "None",
      "fix": "Suppress automatic scans overlapping an unfinished manually paused crawl of the same group and epoch. On resume, expose any existing conflicting job explicitly. Keep one running crawl per group.",
      "regression": "Pause an explicit 1–250000 crawl at 2,000, run scheduler ticks, then resume. Assert no competing automatic scan, prompt progress and uninterrupted original job identity.",
      "score": [4, 5, 2, 10]
    },
    {
      "title": "Crawl completion loses the original denominator and retry history",
      "confidence": "Confirmed",
      "cause": "J/crawl.rs:1304-1306,1363-1378 recalculates uncovered work. Lines 1885-1907 reset done to zero for each execution, and 2111-2119 can shrink total to the work performed. S/worker.rs:1225-1237 accumulates outcome headers but 1259-1271 persists execution-local progress. Lines 1403-1410 substitute 1/1 when total is zero. J/mod.rs:585-590,599-608 deliberately resets or decrements attempts to preserve the retry budget.",
      "review_overlap": "None",
      "fix": "Persist the original target and report cumulative covered work separately from current-run work. Replace the crawl-specific 1/1 fallback with verified coverage. Separate lifetime attempts from consecutive-failure budgeting.",
      "regression": "Disconnect at 6,000/100,000 and recover. Require monotonic displayed progress ending at 100,000/100,000. Also resume a fully covered 250k target and verify it never reports 1/1. Preserve automatic retry behavior.",
      "score": [4, 4, 3, 5.33]
    },
    {
      "title": "Downloads repeatedly depend on the contested writer",
      "confidence": "Confirmed blocking paths. Exact time split unproven.",
      "cause": "J/mod.rs:374-426 locks for every claim. S/worker.rs:1018-1023,1107-1111 synchronously persists progress. E/storage/intents/staged.rs:363,389,466,515-516 uses the writer for staging lookups, creation and checkpoints. E/retrieval/assemble.rs:229-245,479-526 invokes those checkpoints. Crawl already releases contended connections and reserves capacity at J/crawl.rs:1951-1979. NNTP starvation is unproven.",
      "measurement_correction": "H/drive_journeys.mjs:1120-1129 raises concurrency to two and polls jobs sequentially. The 90,112, 90,234 and 86,740 ms values are successive observation windows. The 272.2-second queue wall time is valid. The 309–314 ms samples do not establish complete transfer durations.",
      "review_overlap": "None. F-010 concerns disk reserve.",
      "fix": "Bound competing background writes, move read-only partial lookups to readers where consistency permits, and coalesce progress reporting without weakening durable stage checkpoints.",
      "regression": "Record enqueue, claim, first byte, checkpoint wait and publication timestamps for all six jobs concurrently during crawl. Assert bounded time to first byte and continued progress. Verify all four hashes and crash recovery.",
      "score": [5, 5, 3, 8.33]
    },
    {
      "title": "The 108 ms browse step is a deliberate 100 ms aggregate wait",
      "confidence": "Confirmed",
      "cause": "S/api.rs:828-835 passes AggregateWait::default(). C/browse.rs:68-73 sets large=100 ms. Lines 1151-1155 fetch rows first, then wait for the summary. Lines 1255-1265,1294-1313 require aggregation for multi-partition or filtered scopes. C/aggregate.rs:344-370,440-458 waits on a condition variable until the deadline. Single-group exact counts bypass it. The remaining approximately 8 ms is request, query and scheduling overhead.",
      "review_overlap": "Related subsystem to F-005, distinct reproduced latency cause.",
      "fix": "Use AggregateWait::NONE for large foreground file pages. Return ready rows immediately with pending summary metadata and reuse the existing background computation.",
      "regression": "Hold an aggregate deliberately unfinished. Query date, size and filename pages during ingest and policy changes. Require 100 correct rows without the 100 ms plateau and eventual exact counts.",
      "score": [5, 3, 1, 15]
    },
    {
      "title": "Common FTS search repeatedly walks the newest nonmatching files",
      "confidence": "Confirmed",
      "cause": "C/browse.rs:27,626-638 rejects search-led collection above 20,000 matches. Lines 911-918 choose the sorted walk instead. Lines 934-974 test growing candidate batches and check the 1,500 ms budget only after each batch. E/query/mod.rs:473-482 generates a correlated FTS MATCH probe per candidate. The simulator dates newer nonmatching crawl photos in 2026 while the bulk seed uses 2025 dates at H/nntp_sim.py:357,367,418-429 and H/seeder/src/main.rs:38,504-520. H/deep_probes_100m.mjs:198-204 repeatedly submits the initial page without its continuation cursor.",
      "count_evidence": "C/browse.rs:528-543,1262-1265,1325-1330 returns the scope upper bound while pending. The recorded final_is_exact is false. The 375,000 raw FTS hits span content types. H/seeder/src/main.rs:473-480,519-546 generates eight matching photo files per 20 cycles, approximately 200,000 seeded photo matches before visibility filters.",
      "review_overlap": "None. F-006 concerns high-cardinality aggregation, F-007 concerns page revisions.",
      "fix": "Use an FTS-led filtered candidate plan or resumable cached search for common terms with poor date-order selectivity. Preserve continuation across pending requests. Represent the scope bound separately from the matching count.",
      "regression": "Seed 375k cross-type landscape hits behind a large newer nonmatching prefix. Require useful photo results within two seconds, no repeated empty first-page loop, and an eventual exact count equal to an independently filtered SQL oracle.",
      "score": [5, 5, 4, 6.25]
    },
    {
      "title": "Summary and facet endpoints deliberately wait two seconds",
      "confidence": "Confirmed",
      "cause": "S/api.rs:843,858-860,2746-2750 sets a two-second wait. C/facets.rs:484-524 waits before generating a provisional result and explicitly emits total_matching=0 while pending. C/aggregate.rs:152-187 serializes expensive beside-list counts. Lines 320-324 shorten later waits to 50 ms once a provisional result exists. This explains the approximately 2,010 ms summaries and cold 2,113 ms facets followed by approximately 63 ms responses.",
      "review_overlap": "Related to F-005/F-006 only by subsystem. Neither reviewed mechanism explains these deadlines.",
      "fix": "Return cached or provisional results promptly. Distinguish unknown counts from zero and let one background calculation finish per key.",
      "regression": "Block exact counts for five seconds. Require an initial pending response within 200 ms, no authoritative zero, one shared computation, and eventual correct totals.",
      "score": [5, 4, 2, 10]
    },
    {
      "title": "Sender equality misses the indexed sender shortcut",
      "confidence": "Confirmed query-path mismatch",
      "cause": "H/drive_journeys.mjs:507-510 supplies member_selector. C/browse.rs:686-704 only recognizes sender equality inside the grouping path. Lines 1231-1249 store the ordinary selector with an empty path. Consequently lines 904-918 can walk date-ordered candidates instead of using the indexed few_of_sender implementation at 706-741.",
      "review_overlap": "None",
      "fix": "Recognize simple sender equality in the ordinary selector and reuse the bounded sender-index candidate path, retaining all visibility and scope checks.",
      "regression": "Cold-query poster001@test.invalid across 5,000 senders. Verify the candidate index is used, compare ordered IDs against the full predicate, and require first-page latency below 200 ms under contention.",
      "score": [4, 4, 2, 8]
    },
    {
      "title": "Grouped and threaded first responses wait before sampling",
      "confidence": "Confirmed",
      "cause": "C/grouped_list.rs:35-37,784-816 waits up to 700 ms before building a provisional list. C/threaded.rs:647-659,673-688 uses the aggregate wait followed by sample generation. C/browse.rs:43-45,801-814 permits another 600 ms for sampling. These paths explain the 787 ms grouped and 649 ms threaded cold responses.",
      "review_overlap": "Distinct from F-005, F-006 and F-007.",
      "fix": "Start the provisional sample immediately on a cold large-list request and share one wall-clock budget across waiting and sampling.",
      "regression": "Request uncached sender groups and video branches during ingest. Require provisional rows or branches within 200 ms and eventual exact results matching the existing oracle.",
      "score": [4, 3, 2, 6]
    },
    {
      "title": "Sender policy planning scans the unidentified population",
      "confidence": "Confirmed SQL path. Exact elapsed contribution unprofiled.",
      "cause": "E/policies/mod.rs:742-753 calls E/query/mod.rs:182-198,218-226. E/query/expr.rs:212-216,251-260 constructs an indexed identified-file query UNION ALL an unidentified-file query. migrations/0014_scale_catalog.sql:106-112 excludes unidentified files from the sender index and drops the general sender index. H/seeder/src/main.rs:473-480 creates roughly three million unidentified files.",
      "review_overlap": "None. F-013 concerns rule semantics.",
      "fix": "Add a targeted partial sender index for unidentified files through a new migration. Verify both UNION branches use covering indexes. Retain unidentified-file matches.",
      "regression": "Plan the user0100 sender rule on the 100M fixture. Check EXPLAIN QUERY PLAN for both branches and compare affected-file and copy counts to the unoptimized oracle.",
      "score": [4, 5, 2, 10]
    },
    {
      "title": "Category delete preview performs broad staging under the writer",
      "confidence": "Confirmed",
      "cause": "C/group_removal.rs:969-977 acquires the shared writer even for preview. Lines 878-904 force Drive::Files and stage the selection. E/query/mod.rs:559-565 applies the compiled selector after scope construction. C/group_removal.rs:914-940 evaluates global protection sources and joins memberships and segments to temporary candidates. Work therefore scales beyond the eight matching files. The supersession handler only observes another category request.",
      "review_overlap": "None",
      "fix": "Use the dedicated TEMP-capable reader pattern already present at C/group_removal.rs:596-603. Drive simple sender selections from indexed IDs and constrain protection and segment checks to those candidates. Revalidate at execution.",
      "regression": "Repeat the eight-match 1M case and user0101 photo case at 100M. Verify identical protected, eligible, copy, set and orphan counts while concurrent writer operations continue. Abort the request and verify planning stops.",
      "score": [4, 5, 3, 6.67]
    },
    {
      "title": "Group removal preview builds the entire deletion workspace",
      "confidence": "Confirmed",
      "cause": "C/group_removal.rs:61-66,101-159 materializes distinct files, locations, articles and sets, evaluates sharing and protection, then performs exclusion counts. Lines 596-603 already use a dedicated reader. S/api.rs:1933-1944 waits for the entire calculation before responding.",
      "review_overlap": "None",
      "fix": "Return an asynchronous planning handle for large groups with progress and cancellation. Reuse candidate relations and defer exact counts until needed for confirmation.",
      "regression": "Plan removal of the 250k-file group with cross-posted, bookmarked and protected controls. Require acknowledgement below 200 ms, responsive concurrent browsing and exact final counts.",
      "score": [3, 4, 3, 4]
    },
    {
      "title": "Storage diagnostics performs synchronous sampled reads and directory walks",
      "confidence": "Expensive paths confirmed. Timeout cause unresolved.",
      "cause": "S/api.rs:3398-3404 waits for cache statistics and the complete diagnostic result. E/storage/lifecycle.rs:210-237,249-262 performs 1,000 spaced 200-ID range counts for each large table. Lines 281-287 recursively measure six directory trees. C/repository.rs:1200-1224 can also wait for reader capacity. H/drive_journeys.mjs:1253-1254 retains only error status 0, discarding elapsed time and exception details.",
      "review_overlap": "None",
      "fix": "Instrument reader acquisition, both estimates and each directory walk. Return cheap file sizes and page statistics immediately with asynchronously refreshed estimates.",
      "regression": "Run cold diagnostics immediately after category and group previews under contention. Require an immediate usable response, eventual estimates and no writer acquisition by the counting path.",
      "score": [3, 4, 2, 6]
    },
    {
      "title": "Long snapshots permit WAL growth beyond the checkpoint threshold",
      "confidence": "Confirmed mechanism. Physical WAL length alone cannot establish checkpoint debt.",
      "cause": "C/containment.rs:628-633 configures 64 MiB. C/checkpoints.rs:19-23,52-64,98-125,142-180 installs a WAL hook, runs PASSIVE checkpoints and retries stalled copying after two seconds. At 256 MiB, ingest can wait up to 15 seconds via C/repository.rs:1398-1400, but only while copying is active. E/storage/lifecycle.rs:448-456 pins a snapshot throughout Tier B copying and destination verification.",
      "review_overlap": "None. F-001 concerns restore-side WAL folding.",
      "fix": "Report live and checkpointed frame counts alongside WAL file size. Release the backup source snapshot immediately after copying, before destination verification. Apply measured ingest backpressure when pinned-reader debt grows.",
      "regression": "Hold a backup snapshot while ingesting past 256 MiB. Observe frame debt, release the snapshot and require checkpoint catch-up and WAL reuse without blocking interactive writes.",
      "score": [4, 4, 3, 5.33]
    },
    {
      "title": "Tier B backup outlives the HTTP request",
      "confidence": "Confirmed lifecycle mismatch. Exact fetch failure cause unresolved.",
      "cause": "S/backups_api.rs:225-235,274-288 spawns a thread but awaits final completion before returning a receipt. E/storage/lifecycle.rs:32,472-485 copies 256 pages per step, approximately 1 MiB. Successful steps have no sleep. The 5 ms delay applies only to busy or locked retries. Lines 492-503 perform quick_check after copying, followed by hashing and publication at 559-565. H/deep_probes_100m.mjs:378 specifies 600 seconds, but fetch failed at 306 seconds and line 417 kills the application.",
      "cleanup": "Restart cleanup already exists at S/backups_api.rs:198-205 and E/storage/backup_upkeep.rs:314-326. Ordinary error cleanup exists at E/storage/lifecycle.rs:561-564. The 12.8 GB temporary file does not establish a persistent cleanup defect.",
      "review_overlap": "None. Distinct from F-001 and F-002.",
      "fix": "Return HTTP 202 promptly with a backup identifier. Expose copied pages, verification phase, cancellation and final receipt independently of the initiating connection. Preserve FULL durability and verification.",
      "regression": "Throttle a 32 GB backup to approximately 42 MB/s. Disconnect the initiating client after five minutes and verify successful independent completion. Separately kill the process mid-copy, restart and verify abandoned temporary files are removed.",
      "score": [3, 5, 3, 5]
    },
    {
      "title": "Network failures are formatted as persistence failures",
      "confidence": "Confirmed",
      "cause": "J/crawl.rs:528-529 constructs ContractError::Persistence for NNTP errors. crates/contracts/src/error.rs:34 adds the misleading prefix. S/worker.rs:1427-1430 logs the formatted error even though S/failure_text.rs:74-104 recognizes its remote or configuration classification.",
      "review_overlap": "None",
      "fix": "At the worker logging boundary, emit the classified NNTP detail without the persistence wrapper. Preserve existing frozen contracts and retry classification.",
      "regression": "Capture logs for a TLS drop, NNTP 480 and a genuine SQLite failure. Require remote/configuration wording for the first two and persistence wording only for the last.",
      "score": [4, 3, 1, 12]
    },
    {
      "title": "Unreachable-provider holds are invisible on newly queued jobs",
      "confidence": "Confirmed mechanism. Original job 10 trace insufficient to prove its precise hold.",
      "cause": "S/connections.rs:101-128 derives held providers from reachability. S/worker.rs:868-880 excludes their scans before claiming. J/mod.rs:411-415 increments attempts only at claim, and 604-608 decrements on transient requeue. S/api.rs:1998-2030 returns durable jobs without the scheduler's live hold reason. S/connections.rs:187-230 already probes and wakes recovered providers. E/nntp/reach.rs:11 caps the probe backoff at 30 seconds.",
      "review_overlap": "None",
      "fix": "Expose a computed waiting reason, provider identity, outage start and next probe time with job state. Keep automatic recovery and retry-budget semantics.",
      "regression": "Mark the provider unreachable before enqueue, keep it unavailable for four minutes, verify visible waiting status and probes, then restore it and require automatic claim without manual retry.",
      "score": [4, 4, 2, 8]
    },
    {
      "title": "Playback reports a failed conversion when codec capabilities were omitted",
      "confidence": "Confirmed",
      "cause": "H/deep_probes_100m.mjs:252-253 sends no codecs. S/playback_api.rs:201-208 defaults codecs to an empty string. Lines 304-312 call choose and forward its unsupported reason. E/media/playback.rs:298,373-377 returns the converted-video message when VP9 capability is absent, before the conversion policy is evaluated at S/playback_api.rs:319-327.",
      "review_overlap": "None",
      "fix": "Distinguish unreported capabilities from an explicitly unsupported codec. Describe the required VP9 capability without implying conversion occurred.",
      "regression": "Request the AVI and VP9 fixtures with missing codecs, explicit VP9 support and conversion disabled. Validate mode, availability and reason consistently.",
      "score": [3, 3, 1, 9]
    },
    {
      "title": "Window-check duration is unsuitable as a first-content benchmark",
      "confidence": "Confirmed measurement defect",
      "cause": "D/shell/check.rs:31-54 tests four stages including opening and closing a viewer. Lines 64-70 poll every 300 ms. Lines 82-89 deliberately schedule a further two-second maximize check. D/shell/mod.rs:358-380 exits after that check. D/app.rs:280-349 measures server initialization separately. The reported 2,507 ms cannot establish a 507 ms first-content breach. Its exact timing boundary needs verification.",
      "review_overlap": "None",
      "fix": "Record separate timestamps for process launch, server ready, WebView creation, authenticated shell, first visible file row and complete window-check. Keep the existing functional checks.",
      "regression": "On the 34.5 GB root, measure process launch to a rendered file row independently of viewer and maximize tests. Apply the two-second target only to useful content.",
      "score": [5, 2, 1, 10]
    }
  ],
  "additional_evidence_limits": [
    "Query supersession at H/drive_journeys.mjs:623-634 launches five distinct requests and awaits all five without aborting earlier requests. It establishes concurrent search latency, not a failure of cancellation or a recurrence of F-005.",
    "The 50-file hide probe at H/drive_journeys.mjs:1190-1205 uses Promise.all. C/grouping_ops.rs:1003-1029 performs one writer transaction and policy-generation increment per file. A bulk transaction would reduce contention and aggregate invalidation. Regression should compare one 50-file bulk operation with 50 individual operations and verify identical visibility. Suggested score [4,3,2,6].",
    "The rapid-photo probe at H/drive_journeys.mjs:739-744 includes 900 ms of intentional staggering and records no individual latency. E/media/mod.rs:708-721,777-800,827-905 confirms access checks, cache lookup and uncached decoding, but the packet cannot isolate the remaining delay. No specific backend defect is established by the successful thumbnail samples.",
    "The supplied artifacts establish neither a permanent WAL leak nor an abandoned-backup cleanup failure after restart."
  ]
}