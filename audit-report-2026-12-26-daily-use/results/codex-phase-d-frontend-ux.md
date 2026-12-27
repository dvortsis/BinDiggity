{
  "task_id": "daily-use-frontend-ux-playback-truthfulness",
  "status": "ready_for_review",
  "requirements": [
    "Read-only analysis of reproduced daily-use findings",
    "Playback capability and error-message truthfulness",
    "Search, pending counts, scrolling and pagination",
    "Crawl progress, scheduling and retry truthfulness",
    "Owner assessment questions A, B and C"
  ],
  "commit_sha": "d87f8ed",
  "files_changed": [],
  "tests_passed": 0,
  "tests_failed": 0,
  "tests_skipped": 0,
  "contract_changed": false,
  "security_impact": "None. Read-only inspection.",
  "performance_impact": "No runtime changes. Recommendations target the measured delays at 100M posts and anticipated daily use at 166M posts.",
  "blockers": [],
  "evidence_paths": [
    "audit-report-2026-12-26-daily-use/results/empirical-summary.md",
    "audit-report-2026-12-26/REVIEW.md",
    "audit-report-2026-12-26-daily-use/results/deep-probes-100m.json",
    "audit-report-2026-12-26-daily-use/results/journeys-1-6-100m.json",
    "audit-report-2026-12-26-daily-use/harness/deep_probes_100m.mjs",
    "audit-report-2026-12-26-daily-use/harness/drive_journeys.mjs"
  ],
  "assessment": {
    "highest_priority": [
      "Make pending search and count states visibly truthful.",
      "Explain why resumed crawls are waiting and preserve meaningful progress across retries.",
      "Acknowledge slow write operations immediately, with explicit pending and confirmed states.",
      "Make continuous scrolling easier to discover and use."
    ],
    "important_evidence_corrections": [
      "The playback probes omitted browser codec capabilities. They establish a misleading API reason, but do not establish that WebView2 cannot play either sample.",
      "The deep FTS probe repeatedly requested page one without following next_cursor. The frontend follows continuation cursors. The 15.1-second observation does not independently establish a 15.1-second UI freeze.",
      "The search supersession probe awaited all five independent requests. It did not exercise frontend cancellation.",
      "The 240.2-second resume measurement includes polling for completion. It establishes scheduling starvation, not a 240-second resume HTTP response.",
      "The 11.2-second pause measurement includes the request and confirmation polling.",
      "The application already has skeletons, provider outage notices, some pending labels and a long-write explanation. Their coverage and timing leave gaps during the reproduced waits."
    ],
    "scoring": "Each score is [frequency, pain, effort] on a 1–5 scale. Higher effort means more implementation work. Frequency is an owner-use estimate, not measured telemetry."
  },
  "findings": [
    {
      "id": "UX-01",
      "title": "Playback reports a converted video failure when no conversion occurred",
      "score": [3, 4, 1],
      "locations": [
        "crates/engine/src/media/playback.rs:260-265,298-319,373-377",
        "crates/server/src/playback_api.rs:202-208,253-262,304-328",
        "frontend/src/viewer/playback.ts:58-66",
        "frontend/src/viewer/MediaPlayer.tsx:181-190,298,373-375",
        "audit-report-2026-12-26-daily-use/harness/deep_probes_100m.mjs:252-253"
      ],
      "user_sees": "This browser cannot play the converted video. The response simultaneously says direct, unsupported, original_plays=false, transcode_available=false and transcode_enabled=false.",
      "root_cause": "The exact producer is crates/engine/src/media/playback.rs:377. The chooser reaches its VP9 output capability check and returns that string when plays(\"vp9\") is false. Missing codecs default to an empty string in PlanQuery. Both probes omitted codecs, so even the VP9 WebM original fails capability matching. The server initializes mode to direct and availability to false. Only the Generated branch changes those fields or evaluates conversion policy. The real player supplies canPlayType results and displays the returned reason.",
      "smallest_safe_fix": "Distinguish missing capability information from explicitly unsupported formats. For omitted codecs say “Browser playback support was not reported.” For an explicit capability list lacking VP9 say “This browser does not report VP9 support, which is required for video conversion.” Preserve the existing policy-disabled message and conversion action for genuinely available recipes.",
      "regression_test": "Exercise both media samples with omitted codecs, explicit VP9 support, explicit lack of VP9, and conversion enabled and disabled. Assert coherent reason, mode, availability and action visibility. Verify a VP9-capable browser can receive a direct WebM plan."
    },
    {
      "id": "UX-02",
      "title": "Search exposes a catalog-wide upper bound as the apparent result population",
      "score": [5, 5, 2],
      "locations": [
        "crates/engine/src/catalog/browse.rs:1255-1265,1307-1329",
        "crates/server/src/api.rs:814-825,841-865",
        "frontend/src/components/browseCatalog.ts:45-46,251-263,355-357",
        "frontend/src/components/BrowseView.tsx:687-693,705-707"
      ],
      "user_sees": "A populated pending page can say “1–100 of up to 4,109,871 photos” beside “Counting…”. The status announcement can similarly describe an enormous provisional result population. The measured landscape search actually matched 375,000 files.",
      "root_cause": "quick_total returns size.files as an upper bound. Until the aggregate arrives, summary_with returns that bound with pending=true. The UI does qualify it with “up to”, but presents it in the normal matching-total position. The summary API waits up to two seconds. Subsequent pending summaries are deliberately withheld from the displayed page until one completes.",
      "smallest_safe_fix": "For a filtered or searched list with pending=true and total_is_exact=false, show “100 matching photos shown · Counting all matches…” and omit the upper bound. Keep approximate wording for completed inexact counts. Update both the visible count and live announcement when the count settles.",
      "regression_test": "Mock 100 returned rows, pending=true and total_distinct=4109871, followed by an exact summary of 375000. Assert no catalog-wide number appears as the match count while pending and that the final count changes without replacing rows or moving the viewport."
    },
    {
      "id": "UX-03",
      "title": "Long searches leave sighted users watching anonymous placeholders",
      "score": [5, 5, 2],
      "locations": [
        "crates/engine/src/catalog/browse.rs:39,913-918,968-972,1151-1155",
        "frontend/src/components/browseCatalog.ts:210-220,230-237",
        "frontend/src/components/BrowseView.tsx:243-244,665-679,752-755",
        "frontend/src/components/Skeleton.tsx:7-22",
        "frontend/src/App.tsx:371,638",
        "frontend/src/components/AppShell.tsx:502",
        "audit-report-2026-12-26-daily-use/harness/deep_probes_100m.mjs:190-217"
      ],
      "user_sees": "Previous rows can remain briefly, then 12 skeleton rows or eight card placeholders appear. “Still searching…” is delivered through a visually hidden live region. There is no prominent elapsed-time explanation or local stop-search control during a long continuation.",
      "root_cause": "The engine can return an empty page with a continuation after its 1.5-second walk budget. The initial frontend load correctly advances that cursor while retaining loading state. The probe restarts with no cursor. The evidence records the presence of the next_cursor field but not its value. An empty response without a continuation reaches the normal empty-result branch, even while aggregate counts remain pending. Aggregate pending alone does not prove that more rows exist.",
      "smallest_safe_fix": "Show a visible “Searching for landscape…” message with the skeletons. After two seconds add elapsed time and “Clear search”. Preserve cursor advancement. Use row exhaustion, independently of aggregate completion, to determine when “No matching results” is definitive.",
      "regression_test": "Simulate three empty continuation pages followed by matches. Assert advancing cursor values, visible searching text, no premature empty-state illustration, and cancellation on a replacement query. Separately verify a genuinely exhausted empty page with pending counts can finish correctly. Rerun the deep probe following cursors."
    },
    {
      "id": "UX-04",
      "title": "Facet pending states are handled inconsistently across the panel and navigation",
      "score": [4, 4, 2],
      "locations": [
        "crates/engine/src/catalog/facets.rs:316-345,505-524",
        "frontend/src/components/CategoryFacetsPanel.tsx:179-202,239-255",
        "frontend/src/components/format.ts:6-10",
        "frontend/src/App.tsx:139-153",
        "frontend/src/components/AppShell.tsx:370-379",
        "frontend/src/components/ThreadedBrowseView.tsx:530-534"
      ],
      "user_sees": "The Counts panel initially shows six skeleton rows. Available partial buckets correctly use + and explain that the newest files were counted. A pending response with a dimension but no usable buckets can display “Nothing to count here.” Navigation badges display ordinary unqualified numbers. The threaded view already explains partial branch counts.",
      "root_cause": "The server deliberately returns total_matching=0 as a pending placeholder and can return partial facet groups. The panel does not directly display that zero, which is correct. Its waiting loop tests facets.length, while the empty presentation tests the selected dimension's buckets. Separately, App.tsx drops the pending flag when copying content-type buckets into navigation counts and initializes missing types to zero. The deep sample contained two facet groups, so an actual false-empty panel was not demonstrated.",
      "smallest_safe_fix": "Retain pending state alongside navigation counts, mark provisional badges as approximate or suppress them, and show “Still counting…” whenever the requested dimension has no buckets and remains pending. Keep the existing partial-count explanation.",
      "regression_test": "Cover pending with no facets, pending with an empty requested dimension, pending with populated partial buckets, and an exact empty response. Verify navigation never converts an unknown count into a definitive zero."
    },
    {
      "id": "UX-05",
      "title": "Resumed manual crawls can wait behind automatic work without identifying the blocker",
      "score": [4, 5, 3],
      "locations": [
        "crates/server/src/scheduler.rs:532-558,572-585",
        "crates/server/src/worker.rs:868-892",
        "crates/engine/src/jobs/group_crawl.rs:197-200,222-239",
        "frontend/src/components/groupCrawlState.ts:99-102,119-125",
        "frontend/src/components/crawlProgress.ts:127-143",
        "frontend/src/components/JobList.tsx:103-126",
        "frontend/src/components/NewsgroupsView.tsx:127-133"
      ],
      "user_sees": "Job 4 remains Queued with 2,000 of 250,000 headers while job 7 progresses. The job row rounds 0.8% to 1%. The group can say “Crawling” and “1 crawl waiting”, without telling the owner which job is blocking the requested resume.",
      "root_cause": "The automatic scheduler excludes paused scans from its occupied-group set. A paused manual scan therefore leaves room for automatic work. The claim logic permits only one running crawl per group and reserves running jobs before ranking waiting jobs. Resuming the original job does not displace an already running crawl. Group-level progress also aggregates sized queued and paused jobs with running work.",
      "smallest_safe_fix": "Show “Queued behind automatic crawl #7 for this group” when the blocker is known. Distinguish group Stop from individual Pause in their help text. Prevent automatic work from taking over a manually paused overlapping range, or yield overlapping automatic work at a durable batch boundary when the owner explicitly resumes. Preserve single-writer and one-crawl-per-group constraints.",
      "regression_test": "Pause a 250k manual crawl at 2k, trigger the automatic scheduler, resume the manual job and assert a truthful blocking reason or prompt manual continuation. Verify no duplicated range coverage, concurrent same-group claims or lost progress."
    },
    {
      "id": "UX-06",
      "title": "Crawl progress changes units and loses the original request across retries",
      "score": [4, 5, 3],
      "locations": [
        "crates/engine/src/jobs/crawl.rs:1878-1912,2111-2120",
        "crates/server/src/worker.rs:1244-1272,1397-1411",
        "frontend/src/components/JobList.tsx:117-127,139-147",
        "frontend/src/components/GroupRow.tsx:47-55",
        "frontend/src/components/crawlProgress.ts:117-143",
        "frontend/src/components/CrawlStatus.tsx:32-41",
        "frontend/src/components/GroupCrawl.tsx:149-184"
      ],
      "user_sees": "Job details can say “Headers read 1 of 1” after the original 250k request, or 94,000 of 94,000 after retaining the first 6,000 of 100,000. Completed rows hide their progress bar, so the misleading finished numbers are most directly exposed through Job details. Group coverage can still be correct.",
      "root_cause": "Each crawl plan starts done at zero using the current remaining range. The reporter overwrites stored progress with that invocation's counters. A completed job with no positive total receives the generic 1/1 fallback at worker.rs:1410. The job details component labels these values as headers read. CrawlStatus.tsx renders finds and speed. GroupCrawl.tsx handles scope and estimates. Neither owns the durable completion arithmetic.",
      "smallest_safe_fix": "Exclude header crawls from the generic 1/1 completion fallback. Show “Already covered by another crawl” when no work remains. Label invocation-only counters “This run” and present durable group coverage separately. For cumulative job progress, persist the original requested scope and derive completed coverage from committed ranges, avoiding double-counting overlapping work. Use consistent percentage formatting below 1%.",
      "regression_test": "Repeat both reproduced cases. After the TLS drop, verify 6k retained plus 94k completed yields 100k covered. After overlapping automatic completion, verify no fictitious one-header result. Assert completed details, group progress and the top-bar summary agree on their respective scopes."
    },
    {
      "id": "UX-07",
      "title": "Attempts is a retry-budget counter, which can look like no connection was ever tried",
      "score": [3, 4, 2],
      "locations": [
        "crates/engine/src/jobs/mod.rs:413,583-608",
        "crates/server/src/worker.rs:843-873,1268-1272,1431-1445",
        "crates/server/src/failure_text.rs:11",
        "frontend/src/components/JobList.tsx:57-61,123,138-149",
        "frontend/src/components/crawlProgress.ts:139",
        "frontend/src/components/AppShell.tsx:244,253-257,465-467",
        "frontend/src/components/groupCrawlState.ts:119-123"
      ],
      "user_sees": "A queued job can report “Attempts 0 of …” in Job details for minutes. Where transient_remote is present, the UI already displays the provider explanation. A detected outage also produces a global notice with “Try now”. A job held before its first claim can lack that per-job explanation.",
      "root_cause": "A claim increments attempts. Transient requeue decrements it again, and durable progress resets earlier failures to one. Provider holds can also exclude a job before a claim. Consequently attempts=0 cannot distinguish an unclaimed job from a connection failure whose retry was refunded. The stale-port observation alone cannot establish which path job 10 followed.",
      "smallest_safe_fix": "Rename the detail to “Attempts counted toward retry limit” or hide it for provider waits. Show the held provider, last connection check and next automatic retry when the server knows them. Reuse the existing Try now action.",
      "regression_test": "Test both an outage before the first claim and a transient failure after claim. Assert an intelligible waiting reason in both cases, automatic recovery and unchanged retry-budget semantics."
    },
    {
      "id": "UX-08",
      "title": "Slow pause and reorder operations have insufficient immediate feedback",
      "score": [5, 5, 2],
      "locations": [
        "crates/server/src/worker.rs:497-502",
        "crates/engine/src/jobs/mod.rs:465-475",
        "crates/server/src/download_queue.rs:407",
        "crates/engine/src/jobs/queue.rs:92-103",
        "crates/engine/src/catalog/repository.rs:1303-1315",
        "crates/server/src/api.rs:2014",
        "frontend/src/components/FileDetails.tsx:152-165",
        "frontend/src/components/JobList.tsx:103-110,129-133",
        "frontend/src/components/DownloadQueue.tsx:244-258,293,332-337",
        "frontend/src/components/AppShell.tsx:197,240,469-473"
      ],
      "user_sees": "Pause can leave the job looking active for 11.2 seconds. Moving an item can leave the old order visible for 25.4 seconds. Controls become disabled, but the intended action and reason for the delay are unclear.",
      "root_cause": "Pause persists the state before signalling cancellation. Reordering takes the same catalog writer and an immediate transaction. Both can queue behind the measured long writes. The React operation helper exposes only busy and error. Reorder refreshes after the server returns. The existing long-write banner requires three minutes of crawl silence and rounds writer duration down to minutes, so it does not explain the reproduced 10–45-second delays. The logs establish writer contention, although they do not correlate every individual HTTP request to a specific lock holder.",
      "smallest_safe_fix": "Within 200 ms show “Pausing…” or “Moving to the top…”. Show the proposed queue position immediately with a pending marker and reconcile or roll back on response. After two seconds explain the delay using writing_secs when available. Never report a durable pause or completed move before confirmation.",
      "regression_test": "Hold the writer for 30 seconds. Assert pending feedback within 200 ms, a meaningful delayed-write notice, continued browsing, suppression of duplicate mutations, and correct success and failure reconciliation."
    },
    {
      "id": "UX-09",
      "title": "Rapid search replacement needs a latest-result measurement and stronger visible feedback",
      "score": [5, 4, 2],
      "locations": [
        "audit-report-2026-12-26-daily-use/harness/drive_journeys.mjs:623-639",
        "frontend/src/components/browseCatalog.ts:180-186,229-230,267-269",
        "frontend/src/api.ts:200-213,225-226,256-267",
        "frontend/src/turns.ts:15-27,35-43",
        "frontend/src/components/AppShell.tsx:333-336"
      ],
      "user_sees": "The latest submitted search can spend seconds waiting for useful content. The measured five-search workload took about 3.1 seconds overall.",
      "root_cause": "The harness fires independent HTTP requests at 150 ms intervals and awaits Promise.all. The actual frontend already aborts superseded list reads, guards stale results and limits concurrent list operations to two. The observed workload does not demonstrate a missing frontend AbortController or stale-result overwrite.",
      "smallest_safe_fix": "Make the current search phrase and pending state visible immediately. Give the newest foreground query priority over count refreshes. Measure submission-to-first-useful-row for the final query before changing cancellation or adding debounce.",
      "regression_test": "Drive five real UI submissions 150 ms apart with deliberately reversed response order. Verify abandoned requests are cancelled, only the latest query renders, old counts cannot overwrite it and final-result latency is recorded separately from aggregate request wall time."
    },
    {
      "id": "UX-10",
      "title": "Default pagination interrupts otherwise smooth media browsing",
      "score": [5, 3, 1],
      "locations": [
        "frontend/src/components/pageSize.ts:4-12,25-28,53-63",
        "frontend/src/components/BrowseQueryControls.tsx:262-264,281-283",
        "frontend/src/components/browseCatalog.ts:299-311,339-346",
        "frontend/src/components/BrowseView.tsx:700-711"
      ],
      "user_sees": "Photos defaults to 100 rows, followed by Previous page and Next page. Continuous scrolling is hidden behind a nine-choice page-size dropdown whose final option is “Unlimited”. The measured scroll itself was smooth with zero blank frames or unexpected jumps.",
      "root_cause": "The default is explicitly 100. Unlimited is implemented as 400-row batches with automatic loading and virtualized rendering. The feature already exists.",
      "smallest_safe_fix": "Rename Unlimited to “Continuous scrolling” and make it the default for new Photos and Videos preferences after validating longer sessions. Preserve explicitly saved page sizes. Keep paged browsing available.",
      "regression_test": "Scroll through at least ten 400-row batches on the large fixture. Verify bounded rendered DOM, stable selection and scroll anchor, no duplicate IDs or blank frames, and preservation of existing saved preferences."
    },
    {
      "id": "UX-11",
      "title": "Two identical Add labels perform opposite filtering operations",
      "score": [4, 2, 1],
      "locations": [
        "frontend/src/components/TextFilters.tsx:6-7,70-93",
        "frontend/src/components/BrowseQueryControls.tsx:409-414",
        "audit-report-2026-12-26-daily-use/harness/deep_probes_100m.mjs:354"
      ],
      "user_sees": "Photos → Filters → Text contains separate “Contains” and “Does not contain” forms. Both submit buttons visibly say “Add”.",
      "root_cause": "The shared form renderer uses the same visible button text for inclusion and exclusion. Its accessible names distinguish Add from Add exclusion. The probe collected all DOM button text, including closed popovers, so it does not establish two permanently visible toolbar buttons.",
      "smallest_safe_fix": "Change the visible labels to “Include” and “Exclude”, retaining distinct edit labels and the current filter behavior.",
      "regression_test": "Open Filters in Photos, assert distinct visible and accessible actions, apply both to the same filename fragment and verify opposite predicates and successful editing."
    },
    {
      "id": "UX-12",
      "title": "Adding a group by name requires an avoidable second action after a slow write",
      "score": [3, 4, 1],
      "locations": [
        "frontend/src/components/NewsgroupsView.tsx:50,217-225",
        "frontend/src/components/GroupDirectory.tsx:107-113,132-151",
        "frontend/src/components/GroupCrawl.tsx:90-98,135-142"
      ],
      "user_sees": "Groups → Find groups → Add a group by name → Follow → Start. The measured group creation took 6.8 seconds. The form disables while waiting and exposes Start only after following succeeds. The directory results already offer “Follow and start”.",
      "root_cause": "The by-name form awaits createGroup and then renders a separate startGroup action. The existing directory row implements both choices. Custom crawl submission similarly awaits creation and queueing before showing “Added” and “Show this crawl”.",
      "smallest_safe_fix": "Reuse “Follow and start” as the primary by-name action, keep Follow as a secondary option and display “Following…” then “Starting crawl…”. Preserve a successful follow if starting fails and offer retry for that step alone.",
      "regression_test": "Delay group creation by seven seconds. Assert immediate pending feedback, one creation request, one start request, clear partial-success handling and no duplicate group or crawl on retry."
    },
    {
      "id": "UX-13",
      "title": "Large destructive-operation estimates encourage proceeding without the information requested",
      "score": [3, 5, 2],
      "locations": [
        "frontend/src/components/CategoryDialogs.tsx:34-51,75-89,122-136",
        "frontend/src/components/CategoryFacetsPanel.tsx:106-115,154",
        "frontend/src/components/GroupRemoval.tsx:24-40"
      ],
      "user_sees": "Delete says “Counting the files… You can delete them without waiting for this.” Group removal says “Counting what would be removed… You don't have to wait for it.” The sender delete plan exceeded 30 seconds and the group removal plan took 9.78 seconds.",
      "root_cause": "The UI explicitly allows confirmation while impact counts are unresolved. It has counting and retry states but no elapsed-time explanation. The reproduced hide policy-plan request also exceeded 30 seconds, although the ordinary Hide control calls applyCategoryPolicy directly, so that timing cannot be assigned to a normal Hide click.",
      "smallest_safe_fix": "Display elapsed time and “Impact still unknown”. Make waiting or returning later the normal path for deletion. Keep an explicit, clearly worded override if proceeding without counts is intentional. Distinguish reversible Hide from catalog deletion and disk deletion.",
      "regression_test": "Delay a sender delete plan by 35 seconds and a group removal plan by ten seconds. Verify unknown impact never appears as zero, no automatic destructive action occurs, and late results cannot populate a different selection."
    },
    {
      "id": "UX-14",
      "title": "Backup requests can lose client acknowledgement while work continues",
      "score": [2, 5, 3],
      "locations": [
        "crates/server/src/backups_api.rs:86-105,251-261,274-288",
        "crates/engine/src/storage/lifecycle.rs:1063-1077",
        "frontend/src/components/BackupsPanel.tsx:86-100,123-149"
      ],
      "user_sees": "Back up settings now can remain disabled without progress before a client timeout. Full backup already shows its start time when running state is available. The reproduced full-backup connection failed after five minutes with a 12.8 GB temporary file present.",
      "root_cause": "The create endpoint awaits backup completion and receipt creation. The frontend similarly awaits createBackup before displaying success. Full backup has a separate running-state mechanism. Settings backup lacks equivalent visible progress. A failed connection cannot establish whether the operation ultimately succeeded or failed.",
      "smallest_safe_fix": "Show a pending status for both backup types immediately. After a connection error, refresh running state and receipts before offering another attempt. For full backups expose copied bytes and expected size through the existing status path. Report an unknown outcome honestly until reconciled.",
      "regression_test": "Disconnect the client during each backup tier. Verify the UI identifies continued work or a completed receipt on reconnection, avoids duplicate starts and never represents a temporary file as a successful backup."
    }
  ],
  "owner_questions": {
    "A_steps_that_take_too_many_clicks_or_need_explaining": [
      {
        "path": "Groups → Find groups → Add a group by name → Follow → Start",
        "problem": "The owner waits for a separate Start action although directory results offer Follow and start.",
        "recommendation": "Offer the same combined action everywhere.",
        "evidence": "frontend/src/components/GroupDirectory.tsx:111-113,132-151"
      },
      {
        "path": "Groups → Your groups → Settings → Crawl more → What to crawl → Crawl now → Show this crawl",
        "problem": "Starting a specific range is buried beneath Settings. “Crawls”, “Crawl more”, “Crawl a part of it” and recrawling require explanation.",
        "recommendation": "Expose a Crawl menu directly on the group row with New, Older, Custom range and Check for missing posts. Open the submitted job automatically.",
        "evidence": "frontend/src/components/NewsgroupsView.tsx:267-275; frontend/src/components/GroupPanel.tsx:56-82; frontend/src/components/GroupCrawl.tsx:108-142"
      },
      {
        "path": "Groups → All crawls → Pause → Resume → Job details",
        "problem": "The group row uses Stop and Start while individual jobs use Pause and Resume. Stopping the group suppresses work more broadly. Pausing one job can allow another automatic crawl to take its place.",
        "recommendation": "Name the scope explicitly with Pause group and Pause this crawl. Show the blocker beside Resume.",
        "evidence": "frontend/src/components/NewsgroupsView.tsx:127-133,269-273; frontend/src/components/JobList.tsx:129-147"
      },
      {
        "path": "Photos → 100 per page → Unlimited",
        "problem": "Unlimited sounds like loading millions of rows into memory. It actually enables incremental scrolling.",
        "recommendation": "Call it Continuous scrolling and expose it as the normal media-browsing choice.",
        "evidence": "frontend/src/components/pageSize.ts:4-10; frontend/src/components/BrowseQueryControls.tsx:262-264"
      },
      {
        "path": "Photos → Filters → Look in → Contains or Does not contain → Add",
        "problem": "Both opposite actions say Add. The owner must inspect the surrounding form before submitting.",
        "recommendation": "Use Include and Exclude.",
        "evidence": "frontend/src/components/TextFilters.tsx:70-93"
      },
      {
        "path": "Queue → Select download → To the top",
        "problem": "The requested order can take 25.4 seconds to appear, providing little assurance that the command registered.",
        "recommendation": "Show the proposed position immediately with a pending marker. Keep Download now distinct from changing queue order.",
        "evidence": "frontend/src/components/DownloadQueue.tsx:159-160,258,293,335-336"
      }
    ],
    "B_top_five_practical_ideas": [
      "SABnzbd/NZBGet-style queue feedback. Show pending commands, the current blocker, throughput and the next runnable item together. Reuse the existing queue and writer telemetry.",
      "Everything-style foreground search. Prioritize the latest query, show the first matching rows as soon as available and count the remainder independently.",
      "Immich-style continuous media browsing. Default Photos and Videos to incremental scrolling, preserve the viewport when returning from the viewer and retain explicit page controls as an option.",
      "qBittorrent-style queue control. Let the owner's explicit start or resume request take precedence over overlapping automatic work at safe batch boundaries.",
      "Eagle-style filtering. Keep active include/exclude filters visible as removable chips, with one clear-all action and a nearby saved-search action."
    ],
    "C_remove_or_simplify": [
      {
        "change": "Reduce the normal page-size menu to Continuous scrolling, 100, 500 and an advanced choice. Continue honoring existing saved values.",
        "evidence": "frontend/src/components/pageSize.ts:8-10"
      },
      {
        "change": "Consolidate group Start, Stop, Crawl more and Recrawl into a group-level action menu. Retain the individual job controls for troubleshooting.",
        "evidence": "frontend/src/components/GroupPanel.tsx:56-82; frontend/src/components/NewsgroupsView.tsx:269-275"
      },
      {
        "change": "Remove raw retry-budget counters from the normal job story during provider outages. Put technical failure classes and counters under troubleshooting details.",
        "evidence": "frontend/src/components/JobList.tsx:123,139-149"
      },
      {
        "change": "Remove catalog-wide numeric upper bounds from the matching-results display. Keep the visible row count and a simple counting indicator until trustworthy totals arrive.",
        "evidence": "frontend/src/components/browseCatalog.ts:355-357; frontend/src/components/BrowseView.tsx:692-693"
      },
      {
        "change": "Replace the two Add buttons and repeated filter-field decisions with explicit Include and Exclude actions. Preserve advanced syntax for users who need it.",
        "evidence": "frontend/src/components/TextFilters.tsx:70-93"
      },
      {
        "change": "Keep the existing virtualized list, skeleton implementation, provider recovery notice and durable job machinery. The reproduced evidence supports improving their presentation and scheduling rather than replacing them.",
        "evidence": "frontend/src/components/BrowseView.tsx:694-707; frontend/src/components/AppShell.tsx:465-473"
      }
    ]
  },
  "remaining_work": [
    "Implementation and regression tests are outside this read-only assignment.",
    "Repeat playback probes with actual WebView2 codec capabilities.",
    "Repeat FTS measurements using continuation cursors and latest-query UI timing.",
    "Capture the specific scheduler hold and provider state during the attempts=0 reproduction.",
    "AgentMemory MCP was unavailable in this session, so recall and action tracking could not be performed."
  ],
  "verification_notes": "HEAD verified as d87f8ed. Both requested reports were read in order. Findings were checked against the recorded evidence, harness and source. No files were modified, no tests were executed and no nested workers were spawned. Recommendations for 166M posts are extrapolations from the reproduced 100M-post fixture."
}