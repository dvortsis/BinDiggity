# Specialist A: Targeted Deep-Dive, Blind Spots

**Baseline:** `3e36ea4`. `HEAD` (`2fa2329`) differs only by files under `audit-report-2026-12-26/`.

**Method:** this was a read-only source review. I ran no builds or tests and changed no files, so every finding is evidence class **E2** (code path traced). None was reproduced live. Audit IDs are inferred from how the existing register uses them.

**Result:** 10 new findings: 2 at P2, 6 at P3 and 2 at P4. I found no XSS or message-injection defect.

| ID | Sev. | Title |
|---|---|---|
| A-F-013 | P2 | Ordinary downloads discard the name and extension when a name has one character Windows refuses |
| A-F-014 | P2 | Rule exceptions are accepted and displayed but have no effect for most rule and exception pairs |
| A-F-015 | P3 | Detached viewer never learns of session expiry once its event stream closes |
| A-F-016 | P3 | An abandoned seek still takes over playback |
| A-F-017 | P3 | Recovery from a cut-off stream leaves the video paused |
| A-F-018 | P3 | Inline preview keeps playing under the viewer, and converted streams evict each other |
| A-F-019 | P3 | Watches on a set or set tag miss files that join later |
| A-F-020 | P3 | Watch evaluation can starve later watches and hold up upkeep and shutdown |
| A-F-021 | P4 | Prune leaves post-level rules behind although post IDs can be reused |
| A-F-022 | P4 | Prefetch scope outlives its viewer and ignores its generation number |

---

## Findings

### A-F-013: Ordinary downloads discard the name and extension when a name has one character Windows refuses
1. **Audit IDs:** 24; related 23, 56, 58
2. **Type:** defect
3. **Severity:** P2
4. **Confidence / evidence class:** high / E2
5. **Affected:** `crates/server/src/worker.rs`, `automatic_destinations` (85-112) and `valid_filename` (114-138). Contrast `crates/engine/src/presets.rs`, `safe_name` (101-121) and `file_info` (229-232). All platforms. Related requirement: CFW-017.
6. **Observed:** A stored name that fails `valid_filename` is replaced whole by `file_{id}.bin`. One `:`, `?`, `*` or `|`, a reserved stem or a trailing dot is enough. Preset downloads clean the same name instead.
7. **Expected:** The name is made safe and its extension kept, as presets do and as `FileDetails.tsx:204` does when the user enters a folder.
8. **Evidence / reproduction:** A-E-059, A-E-060. Crawl a post with subject `"What now?.mkv" yEnc (1/9)` and press Download with no folder. The planned path ends in `file_<id>.bin`. With a preset it ends in `What now_.mkv`.
9. **Impact / likelihood / preconditions:** The saved file loses its type association. Archive volumes and PAR2 members lose the names that external tools match on. This affects the Download button without a folder, the context menu and batch downloads. Such names are plausible from posters not using Windows.
10. **Root cause:** Two naming policies exist. The automatic path validates and discards, while the preset path cleans.
11. **Simplest remedy:** In `automatic_destinations`, call `safe_name(&name)` before falling back to `file_{id}.bin`. Also make `safe_name` keep the extension when it shortens. It now cuts at 254 bytes from the end, so a Cyrillic name of about 130 characters loses its extension.
12. **Alternatives / tradeoffs:** Cleaning at ingest would alter source evidence, so it is worse.
13. **Dependencies / risk / effort:** `already_downloaded` checks the new name, so older `file_N.bin` copies may not be recognised at that path. Low risk, effort S.
14. **Acceptance criteria:** Automatic, preset and folder downloads give the same safe name for `a:b?.mkv`, `nul.jpg` and `x.jpg.`. A 300-byte name keeps its extension. Two names that clean to the same path do not overwrite each other.
15. **Disposition:** `before_release`
16. **Disproof check / limitations:** I looked for cleaning at ingest. `parse_binary_subject` (`crawl.rs:326-337`) stores the quoted name unchanged. No document I searched records the fallback as intended. I did not measure how common such names are.

### A-F-014: Rule exceptions are accepted and displayed but have no effect for most rule and exception pairs
1. **Audit IDs:** 16; related 13, 56, 58
2. **Type:** defect
3. **Severity:** P2
4. **Confidence / evidence class:** high / E2
5. **Affected:** `crates/engine/src/policies/mod.rs`, `add_exception` (901-945), `STRUCTURAL_MATCH` (185-202), `evaluate_permissions` (250-257) and the blocked-file evaluation (1136-1160). `frontend/src/components/RulesReviewView.tsx` (30, 232-239). FIC-024, FIC-025, FIC-026.
6. **Observed:** The rules screen offers four exception kinds on every rule: file, set, set entry and post. Predicate rules honour only file exceptions. A set-entry rule ignores set and post exceptions, and a one-file rule ignores everything except file exceptions. `add_exception` checks neither the pairing nor that the target exists. It returns success, and the card shows "Except set 5".
7. **Expected:** FIC-025: a rule-scoped exception suppresses that rule for its declared target. A pair that cannot work should be refused.
8. **Evidence / reproduction:** A-E-061, A-E-062. Block a sender, then add the exception "One set, by ID" for a set from that sender. The exception is listed and the set's files stay blocked.
9. **Impact / likelihood / preconditions:** Users believe files are exempt when they are not. If `optional_automation` and `auto_delete_on_block` are both on, this can destroy data. Create the rule off, add the set exception, then turn the rule on. Unprotected downloaded copies in the "excepted" set are still treated as blocked and deleted.
10. **Root cause:** Exception kinds are validated against one global list, not against the rule's target kind.
11. **Simplest remedy:** Validate the pair and the target in `add_exception` (`target_exists` is already there), and offer only the working kinds per rule in the UI.
12. **Alternatives / tradeoffs:** Supporting set and set-entry exceptions on predicate rules is more useful, but touches several evaluators (`policies`, `query/mod.rs`, `hybrid_policy.rs`).
13. **Dependencies / risk / effort:** Decide how to show existing ineffective exceptions, and check that restore still accepts them. Low risk, effort S (validation) or M (full support).
14. **Acceptance criteria:** A table test covers every rule and exception kind. Each pair either changes `evaluate_permissions` or is refused with a reason. Unknown targets are refused.
15. **Disposition:** `before_release`
16. **Disproof check / limitations:** Set and set-entry exceptions do work on set rules, and file exceptions work everywhere. This differs from F-013, where one reader ignores valid exceptions. The deletion sequence was traced (`automation.rs:216-271`), not run.

### A-F-015: Detached viewer never learns of session expiry once its event stream closes
1. **Audit IDs:** 07; related 11, 20, 58
2. **Type:** security_privacy_risk
3. **Severity:** P3
4. **Confidence / evidence class:** high / E2
5. **Affected:** `frontend/src/viewer/DetachedViewer.tsx`, event effect (37-45) and no-op `onUnavailable` (55). Browser and WebView2. FIC-019, FIC-028, and the viewer section's "Logout/lock applies to all windows".
6. **Observed:** The detached window listens only for `revoked` and `connection_updated`. It does not handle `error`, a closed stream or `resync_required`.
7. **Expected:** The main window handles this case (`App.tsx:464-471`). Its comment says an expired session can return HTTP 401 without a `revoked` event, and that the browser does not retry after such an answer.
8. **Evidence / reproduction:** A-E-063. Open a photo in a separate window. Interrupt the connection, end the session, then restore the connection. The stream gets 401 and closes, and the photo stays on screen.
9. **Impact / likelihood / preconditions:** Private media stays visible after sign-out or expiry. After a proxy 502 or 503, even a later explicit sign-out is missed. It needs an interruption, so likelihood is low to moderate.
10. **Root cause:** Stream recovery was written inside `Workspace` and not shared.
11. **Simplest remedy:** Extract the main window's error, restart and session-check logic into a hook and use it in both windows.
12. **Alternatives / tradeoffs:** Polling the session is simpler, but slower to react.
13. **Dependencies / risk / effort:** F-034 covers block events in the workspace. The shared hook is a good place to handle them here too. Low risk, effort S.
14. **Acceptance criteria:** With a fake `EventSource` in state `CLOSED` and an unauthenticated status, the window shows the sign-in gate. With an authenticated status it reconnects, and a later `revoked` event still works.
15. **Disposition:** `before_release`
16. **Disproof check / limitations:** Video is less exposed, because converted streams are cut on revocation and a media error triggers `checkSession`. A photo has no such trigger. A sign-out while the stream is connected works.

### A-F-016: An abandoned seek still takes over playback
1. **Audit IDs:** 20; related 11, 58
2. **Type:** defect
3. **Severity:** P3
4. **Confidence / evidence class:** high / E2
5. **Affected:** `frontend/src/viewer/MediaPlayer.tsx`, `seekGenerated` (272-286) and `openGenerated` (161-174). Repackaged and converted video. MRC-020.
6. **Observed:** Seeking into the buffered part clears the timer and moves the video, but does not increment `seekGeneration`. A `planSeek` request already in flight still passes its generation check and opens its old target.
7. **Expected:** MRC-020: prefer the last requested target and handle stale seek completion.
8. **Evidence / reproduction:** A-E-064. Drag far ahead, wait more than 250 ms while the plan is pending, then drag back into the buffered part. When the reply arrives, playback jumps to the abandoned position.
9. **Impact / likelihood / preconditions:** Playback jumps unexpectedly and a worker starts needlessly. If the abandoned plan fails, a working player is replaced by "failed". Slow sources make this more likely.
10. **Root cause:** The buffered branch returns without invalidating earlier work.
11. **Simplest remedy:** Add `seekGeneration.current++` to the buffered branch.
12. **Alternatives / tradeoffs:** Aborting the request also saves server work, but the counter is still needed.
13. **Dependencies / risk / effort:** The counter is shared with `choosePlan`, so check that a buffered seek during a quality change does not cancel that change. Effort XS.
14. **Acceptance criteria:** Extend `playback.test.tsx:94-102`: a pending far seek, then a buffered seek, then the late reply. The source and position stay unchanged, for both success and failure replies.
15. **Disposition:** `before_release`
16. **Disproof check / limitations:** The existing test covers only a seek overtaken by another generated seek. Direct playback is unaffected.

### A-F-017: Recovery from a cut-off stream leaves the video paused
1. **Audit IDs:** 20; related 56, 58
2. **Type:** defect
3. **Severity:** P3
4. **Confidence / evidence class:** medium-high / E2
5. **Affected:** `frontend/src/viewer/MediaPlayer.tsx`, `onPause` (347), `onEnded` (350-355), `reopen` (289-296) and `onLoadedMetadata` (340). Source of the early end: `crates/server/src/playback_api.rs`, `pump` (660). MRC-022, MRC-023.
6. **Observed:** When playback reaches the end of its data, browsers fire `pause` before `ended`. `onPause` sets `wanted.playing = false`. `onEnded` then reopens the stream, but the new element plays only if `wanted.playing` is true.
7. **Expected:** The code's own intent: `reopen` "continues a generated stream that stopped".
8. **Evidence / reproduction:** A-E-065. End the FFmpeg worker mid-stream. Its pipe closes, `Ok(0) => return` ends the response normally, and the player reloads at the right position but stays paused.
9. **Impact / likelihood / preconditions:** The video stops without explanation until the user presses Play. It needs a worker that ends early, which should be uncommon.
10. **Root cause:** A pause caused by the end of data is treated as the user's pause.
11. **Simplest remedy:** In `onPause`, leave `wanted.playing` unchanged when `video.ended` is true.
12. **Alternatives / tradeoffs:** Reporting a failed worker as a stream error would use the error path, which does resume. That is worth doing too, but is larger.
13. **Dependencies / risk / effort:** A natural end must not restart playback. Effort XS.
14. **Acceptance criteria:** Dispatch `pause` then `ended` on an early end, and the new element calls `play()`. Pausing by hand and then reloading stays paused.
15. **Disposition:** `before_release`
16. **Disproof check / limitations:** The event order comes from the HTML standard and was not observed here. The current test (`playback.test.tsx:108-117`) fires `ended` without `pause` and does not check playback.

### A-F-018: Inline preview keeps playing under the viewer, and converted streams evict each other
1. **Audit IDs:** 11; related 20, 12, 58
2. **Type:** defect
3. **Severity:** P3
4. **Confidence / evidence class:** high for simultaneous playback, medium for the eviction sequence / E2
5. **Affected:** `frontend/src/components/PanePreview.tsx`, `FileStage` (82-94). `InspectorDrawer.tsx` (82-88, 289-297). `App.tsx`, `openViewer` (539) and drawer (647). `crates/server/src/playback_api.rs`, `admit` (89-121). FIC-019, MRC-023.
6. **Observed:** Opening the viewer does not stop a video playing in the preview pane. Both players run, and the viewer starts from the beginning. For converted video the server allows one stream per session and file, so each new stream cuts the other with an error. Each player then reopens once.
7. **Expected:** MRC-023: keep continuity across inline and expanded views, start no duplicate retrieval, and transfer playback state.
8. **Evidence / reproduction:** A-E-066. Play a video in the pane, then press "Open viewer". Both soundtracks play. Under the full viewer the pane is inert, so its video cannot be paused there.
9. **Impact / likelihood / preconditions:** Double audio and a lost position on a common path. With converted video, the preview is expected to end as "failed", and the viewer uses up its one automatic recovery for 30 seconds.
10. **Root cause:** Inline and viewer playback have no shared owner, and `position` in `FileStage` is never passed on.
11. **Simplest remedy:** When the viewer opens, unmount the inline player. When it is the same file, pass its position through the existing `resume` state.
12. **Alternatives / tradeoffs:** Pausing only is smaller, but still loses the position and holds a stream slot.
13. **Dependencies / risk / effort:** Uses `PlaybackPosition` from `handoff.ts`. Low risk, effort S.
14. **Acceptance criteria:** After opening the viewer from a playing preview, one video element is active and starts at the preview's position. Test direct and converted video, and the docked, full and detached viewers.
15. **Disposition:** `before_release`
16. **Disproof check / limitations:** The only `pause()` calls in production code are in `MediaPlayer` and the viewer's own `detach()`. The recorded MRC-023 gap covers only moves to another window. The exact error timing depends on browser buffering.

### A-F-019: Watches on a set or set tag miss files that join later
1. **Audit IDs:** 14; related 13, 42, 56, 58
2. **Type:** defect
3. **Severity:** P3
4. **Confidence / evidence class:** high / E2
5. **Affected:** `crates/engine/src/watches.rs`, `validated` (169-193) and `evaluate_batch` (497-593). Triggers in `migrations/0013_accounts_watches_presets.sql` and `0014_scale_catalog.sql` (315-321). `frontend/src/components/WatchesPanel.tsx`, `watchInput` (13-17). CFW-010.
6. **Observed:** A watch may use a set as its scope, or a set tag as a filter. Files are checked again only when file columns, media facts or newsgroups change. Nothing marks a file when its set membership or the set's tag changes.
7. **Expected:** CFW-010: handle late arrival and new qualifying evidence. The module header says triggers list files whose searchable evidence changed.
8. **Evidence / reproduction:** A-E-067. Open a set, choose "Show as files" and save a watch. Let a new file arrive and be checked, then add it to the set. No inbox item appears, and the panel says "Up to date."
9. **Impact / likelihood / preconditions:** Silent missed results with a reassuring status. Manual additions to existing files are always missed. Automatic grouping is a race between two background loops, so some files are reported and some are not.
10. **Root cause:** Membership and set tags became searchable without being added to the change tracking.
11. **Simplest remedy:** Add triggers in a new migration for inserts into `set_members` and updates of `sets.set_tag`, with the same `EXISTS` guard as the current ones.
12. **Alternatives / tradeoffs:** Refusing set scopes and tag filters for watches is smaller and honest, but removes a useful feature.
13. **Dependencies / risk / effort:** Bulk grouping writes many memberships, so limit the trigger to catalogs with a watch that uses sets, and measure it. Medium risk, effort M.
14. **Acceptance criteria:** A checked file added by hand, by automatic grouping, by merge or through a new tag is reported once as `new_evidence`. A repeated regroup reports nothing. Crawl throughput stays within its budget.
15. **Disposition:** `planned`; refuse or label such watches before release
16. **Disproof check / limitations:** I listed every writer of `watch_dirty_files`: the two migrations and `crawl_ingest.rs:540-548`. None covers membership. The recorded CFW-010 gap mentions only pruned ranges.

### A-F-020: Watch evaluation can starve later watches and hold up upkeep and shutdown
1. **Audit IDs:** 19; related 21, 37, 42, 58
2. **Type:** design_risk
3. **Severity:** P3
4. **Confidence / evidence class:** high for the control flow, medium for real-world effect / E2
5. **Affected:** `crates/engine/src/watches.rs`, `evaluate` (383-414), `catch_up` (416-439), `seed` (441-495) and `SEED_TIME_LIMIT` (21). `crates/server/src/automation.rs`, `tick` (81-102). CFW-010, CFW-002.
6. **Observed:** Watches run in name order. The first one with a backlog may use the whole 2-second budget, and the next tick starts with it again. A first read (`seed`) may run for 120 seconds inside the same sequential tick that saves provider usage, applies resets and changes the timed bandwidth cap. `seed` does not look at the stop flag.
7. **Expected:** CFW-010: bound per-watch work and show lag. The constant's comment says one tick looks for matches for about 2 seconds.
8. **Evidence / reproduction:** A-E-068. Create watches `a` and `z` during a crawl that adds files faster than `a` can check them. `z` never runs until the crawl slows down.
9. **Impact / likelihood / preconditions:** Late alerts during long crawls. A crash during a seed can lose up to about 2 minutes of usage counts instead of about 5 seconds. A bandwidth cap can start late. Needs a large catalog or many watches.
10. **Root cause:** One shared budget without rotation, and a long query on the upkeep thread.
11. **Simplest remedy:** Order by `evaluated_at_utc`, oldest first, run one batch per watch in turn, and move seeding to its own task that stops at shutdown.
12. **Alternatives / tradeoffs:** Only moving `evaluate_watches` to its own loop fixes upkeep, but not fairness.
13. **Dependencies / risk / effort:** Shutdown interacts with F-041's 20-second container grace. Low risk, effort S-M.
14. **Acceptance criteria:** With a constant backlog, every watch advances within a fixed number of ticks. Usage is saved on schedule during a slow seed. Shutdown during a seed ends within the normal limit.
15. **Disposition:** `planned`
16. **Disproof check / limitations:** The backlog display does show the lag, and nothing is lost permanently. I did not measure the speed. Shutdown logs "exiting anyway" after 5 seconds. However, Tokio's documented behaviour is that dropping its runtime waits for blocking tasks, so exit may still take the rest of the seed.

### A-F-021: Prune leaves post-level rules behind although post IDs can be reused
1. **Audit IDs:** 16; related 42, 43, 58
2. **Type:** defect
3. **Severity:** P4
4. **Confidence / evidence class:** medium-high / E2
5. **Affected:** `crates/engine/src/catalog/maintenance.rs`, `execute_prune` (about 695-745). `migrations/0001_init.sql`, `article_locations` (65-72). Contrast `group_removal.rs` (327-328). SRL-024.
6. **Observed:** Prune deletes `logical_file` rules and the pruned `article_locations`, but not `source_observation` rules or exceptions that name those posts. `location_id` has no `AUTOINCREMENT` and no saved floor, so SQLite can give the highest deleted IDs to new posts.
7. **Expected:** `purge_file_metadata` states the rule: drop such rules "so they never silently apply to an unrelated future file". Group removal follows it.
8. **Evidence / reproduction:** A-E-069. Create a `block` rule on the newest post through the API, prune that newsgroup, then crawl another. The first new post can receive the old ID and be blocked.
9. **Impact / likelihood / preconditions:** An unrelated file is hidden or blocked. The likelihood is low, because the screen cannot create post rules and the pruned posts must hold the highest IDs.
10. **Root cause:** Prune cleans up one of the target kinds whose rows it deletes.
11. **Simplest remedy:** In the same transaction, delete rules and exceptions for the pruned locations before deleting the locations.
12. **Alternatives / tradeoffs:** A saved ID floor prevents reuse everywhere, but leaves dead rules listed.
13. **Dependencies / risk / effort:** `policy_generation` must also change when only these rules are removed. Effort XS-S.
14. **Acceptance criteria:** After a prune, no rule or exception names a missing post, and a post that reuses the ID is visible.
15. **Disposition:** `planned`
16. **Disproof check / limitations:** File, set and membership IDs use floors, so their leftover rules cannot hit new rows. Posts under a `protect` rule are not pruned.

### A-F-022: Prefetch scope outlives its viewer and ignores its generation number
1. **Audit IDs:** 20; related 11, 19, 58
2. **Type:** unexpected_gap
3. **Severity:** P4
4. **Confidence / evidence class:** high / E2
5. **Affected:** `crates/engine/src/media/prefetch.rs`, `PrefetchScope` (38-44) and `set_prefetch_scope` (176-188). `frontend/src/components/MediaViewerDialog.tsx` (140-147, 237). `frontend/src/api.ts` (573-575). MRC-003, FIC-049.
6. **Observed:** The server keeps one scope for all windows and never reads `generation`. Closing a viewer sends nothing, so its scope stays until another viewer replaces it, the session is locked or the server stops. The client type allows `current: null`, but the server type does not.
7. **Expected:** FIC-049: closing the viewer releases its own consumers. The field's comment says it "increases with every change in one viewer", which implies that older values are refused.
8. **Evidence / reproduction:** A-E-070. Open a file with neighbours and close the viewer after the 400 ms scope delay. The neighbours can still be fetched. With two windows, each declaration cancels the other's work.
9. **Impact / likelihood / preconditions:** Up to three unwanted files use provider allowance, and results count as "rarely used". This happens only with `optional_automation` and `auto_prefetch` on, and within the byte budget.
10. **Root cause:** Scope has no owner or end.
11. **Simplest remedy:** Send a clearing request when the viewer unmounts and accept it on the server. Add a viewer ID, and refuse older generations per viewer.
12. **Alternatives / tradeoffs:** Expiring the scope after a fixed time needs no client change, but is less exact.
13. **Dependencies / risk / effort:** A plain global generation check would be wrong, because each window counts from 0. Effort S.
14. **Acceptance criteria:** Closing the viewer stops new speculative fetches. A late, older declaration is ignored. Two windows keep separate scopes within one shared budget.
15. **Disposition:** `planned`
16. **Disproof check / limitations:** A fetch that somebody waits for is correctly kept. `clear_prefetch` is called only from `api.rs:659` and at shutdown (`lib.rs:263`).

---

## Observations

**Evidence for the findings**

| ID | Observation |
|---|---|
| A-E-059 | `automatic_destinations` filters names through `valid_filename` and otherwise uses `file_{id}.bin`. `safe_name` is not called on this path. |
| A-E-060 | `enqueueDownload` gets no path from the item menu, or from the Download button when no folder is entered. Batch manifests also set `dest_rel_path: None` (`api.rs:1388-1395`). |
| A-E-061 | `STRUCTURAL_MATCH` checks each exception kind only inside the matching rule kind, apart from `logical_file`. |
| A-E-062 | `add_exception` checks the exception kind and that the rule exists, but not the target or the pairing. |
| A-E-063 | `App.tsx:454-471` handles `resync_required`, `open` and `error`. `DetachedViewer.tsx` handles none of them. |
| A-E-064 | The buffered branch at `MediaPlayer.tsx:279-281` returns without touching `seekGeneration`. |
| A-E-065 | `pump` turns a read of 0 bytes into a normal end. `RunningStream` does not carry the worker's exit status. |
| A-E-066 | The drawer stays mounted while the viewer is open, and `admit` is keyed by session token and file. |
| A-E-067 | No writer of `watch_dirty_files` reacts to `set_members` or `sets`. |
| A-E-068 | `automation::tick` runs six tasks in sequence on one blocking thread. |
| A-E-069 | `group_removal.rs:327` removes `source_observation` rules, and `execute_prune` does not. |
| A-E-070 | `generation` appears in `prefetch.rs` only as a field and in tests. |

**Smaller points, not raised as findings**

| ID | Observation |
|---|---|
| A-E-071 | `apply_due_resets` (`accounts.rs:316-335`) reads due dates before taking the saving lock. A new date saved in that brief gap would be cleared. |
| A-E-072 | Passwords are listed by value but removed by ID. If two stored rows with one value become visible together, removing one leaves the other. |
| A-E-073 | At "Start again", a sequence with one video sets the same index, so the video does not restart. |
| A-E-074 | A separate window closed without its own Close button may never send `closed`. The main window then keeps that file list in memory until it reloads. |
| A-E-075 | `trim_items` counts dropped reviewed items as "older results were dropped", which overstates missed results. |

---

## Examined and clean / no new issue

**Frontend viewer**
- **Injection:** I found no `dangerouslySetInnerHTML` or production `innerHTML`. Names, subjects and track labels are rendered as text.
- **Subtitles:** They pass through the FFmpeg worker to WebVTT, are served as `text/vtt`, and sidecar files are checked again for access.
- **Handoff:** `BroadcastChannel` is same-origin. Window IDs are random 128-bit values, unknown IDs are ignored, and the URL carries only the ID.
- **WebView2:** Only `/viewer#` addresses on the app's own origin open as windows, and those windows cannot open more.
- **Cleanup:** Object URLs, timers, event streams and old video elements are released on unmount.
- **Stored settings:** Picture size, end behaviour and language are checked against allowed values.

**Backend**
- **Streams:** Converted streams stop on revocation, block, replacement, idle time, size and duration limits. Range polling itself is covered by F-029.
- **Passwords:** Values are redacted in debug output and I found none in URLs or logs. Each route checks retrieval permission.
- **Usage accounting:** Allowance sums saturate, reservations are released on drop, and a failed save restores its counts. Shared logins counted separately is an already recorded gap.
- **Time zones:** Quiet hours follow the local clock across DST changes, and an unreadable zone holds work. Usage resets are one-time dates, so no month arithmetic is involved.
- **Policies:** Unreadable predicates still hide, block and protect, but never authorise deletion. Purge refuses protected, copied, bookmarked and manifest files.
- **Folders and presets:** Reserved names, trailing dots and spaces, control characters, traversal and case collisions are handled. I did not test total path length (`MAX_PATH`) or Unicode normalisation collisions.
- **ID reuse:** File, set and membership IDs have saved floors. Only post IDs lack one (A-F-021).
- **Subject parsing:** `read_outside_name` could loop forever on a filename that is only `U+0001`. The crawl parser requires a known extension, so I found no way to reach it from a crawl.