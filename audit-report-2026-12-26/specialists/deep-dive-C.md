# Specialist C: blind-spot audit addendum (concurrency, crashes, Win32/exFAT, resource stability)

**Baseline:** `3e36ea4`. HEAD `2fa2329` adds only the audit report, so the crates are identical.

**Method:** static reading only. I built and ran nothing, so every finding is class **E2** and no timing or frequency was measured. All my commands were read-only. `git status` shows two untracked files, `debug.log` and `frontend/debug.log`, which my commands did not create.

**Result:** 9 new findings: 0 P0, 0 P1, 3 P2, 5 P3 and 1 P4. None duplicates F-001 to F-049; where one is close, the finding says how it differs.

| ID | Sev. | Conf. | Title |
|---|---|---|---|
| C-F-016 | P2 | high | Deleting downloaded copies hashes them all while holding the global locks |
| C-F-017 | P2 | high (path) / medium (frequency) | A job whose end state cannot be written stays `running` until restart |
| C-F-018 | P2 | high (path) / medium (frequency) | A catalog error after publication turns the finished file into a false "different file" conflict |
| C-F-019 | P3 | high (logic) / medium (trigger) | A crawl can delete its own expired leases and fail permanently |
| C-F-020 | P3 | high | Any failed publication discards the resume record of a fully verified download |
| C-F-021 | P3 | high (structure) / low (trigger) | Long-lived background loops are neither restarted nor reported when they die |
| C-F-022 | P3 | high | Console/Docker shutdown has unbounded waits before and after its timeouts |
| C-F-023 | P3 | high (logic) / low (frequency) | The compaction hold can miss a claim in progress or a just-claimed grouping job |
| C-F-024 | P4 | medium | An aggregate waiter can decrement another run's counter and wrap it |

---

## 1. Evidence observations

**Locks, jobs and shutdown**

- **C-E-048.** `remove_group_batch` takes the catalog writer at `crates/engine/src/catalog/group_removal.rs:752` and keeps it through `remove_paths(&copies)` at line 477. The comment at 467 confirms this is deliberate. `unlink_verified_copies` (`policies/mod.rs:538-560`) opens and BLAKE3-hashes every copy before it unlinks the first. On Unix, `remove` hashes each one again (lines 497-501).
- **C-E-049.** `run_job` (`crates/server/src/worker.rs:905-920`) retries a failed end-state write once, immediately, then only logs. Only `reconcile_interrupted_jobs` (`jobs/mod.rs:280-308`) repairs orphaned `running` rows, and only `AppState::new` calls it (`api.rs:91`).
- **C-E-050.** `running` rows drive other decisions:
  - `crawls_without_a_place` counts them against `groups_at_once` (`group_crawl.rs:222-238`).
  - `record_finished` skips them (`scheduler.rs:392`).
  - `jobs_running` blocks maintenance (`automation.rs:128-151`).
- **C-E-051.** `serve` calls `requeue_for_shutdown()` synchronously with no time limit (`lib.rs:259`). The `#[tokio::main]` runtime is dropped only after "shutdown complete" is logged (297). Comments at `compact_api.rs:134` and `backups_api.rs:224` state that the runtime waits for blocking threads without a limit.
- **C-E-052.** `claim()` reads `held` at `worker.rs:822`, before its blocking closure takes the claim lock. Inside the lock it rechecks only `stopping` (837). `active` is filled at 876, after the await.

**Storage and crawl**

- **C-E-053.** `publish_stage` calls `forget_partial` after every outcome (`storage/intents/staged.rs:608-612`).
- **C-E-054.** `check_destination` returns `ExternalFileConflict` for any file without a finalized `local_copies` row (`downloads/mod.rs:118-123`). It does not look for a `publishing` intent.
- **C-E-055.** `claim_crawl_lease` deletes all expired leases of the epoch, including the caller's own (`repository.rs:2184-2188`). Leases are renewed only at commit (`crawl.rs:1075-1104`).

**Observations that are not findings**

- **C-E-056 (watchdog masking).** While one write lasts over 5 s, `restart_stuck_jobs` sets `moved = now` for every job (`stuck_jobs.rs:156-162`).
  - Detection of a truly hung crawl is therefore postponed for as long as long writes recur within its patience.
  - The reset also makes a job that never reported look as if it had, so its first mark can count as `advanced`.
  - The maximum patience is 10 min × 16 = 160 min, or 640 min for a finishing job. I found no restart loop: each restart doubles the time.
- **C-E-057 (drive watcher).** The watcher is `watch_drive` (`desktop/src/app.rs:172-199`): polls every 2 s, three failures in a row, so about 6 s plus I/O time.
  - The "about ten seconds" promise in `DEPLOYMENT.md:128` is for `bindiggity-app.exe`, which does call `process::exit(1)`.
  - The window app first shows a modal box (`shell/mod.rs:388-397`). Its server keeps running until someone dismisses it.
  - `DriveWatch::is_gone` is synchronous Win32 I/O with no timeout. A device that hangs instead of failing would stall the watcher. I did not reproduce this.
- **C-E-058 (probe bookkeeping).** If a provider probe panics, `connections.rs:164` removes `ProviderEndpointId(0)` instead of the real ID. That provider is then not probed again until restart. No panic source was found in `probe`.
- **C-E-059 (Docker thread budget).** Compose sets `pids_limit: 256`, which also counts threads. Tokio's default blocking pool allows 512, and `HANDLERS` is sized against that figure (`api.rs:304-306`). A load test should confirm the headroom.
- **C-E-060 (`shell.json`).** `ShellState::save` renames without `sync_all` (`shell_state.rs:69-78`). A power loss can reset the window settings, and `load` handles that. No action needed.

---

## 2. Findings

### C-F-016: Deleting downloaded copies hashes them all while holding the global locks

- **Primary audit ID / related IDs:** 20 / 19, 23, 24, 25.
- **Type / severity / confidence / evidence class:** defect / **P2** / high / **E2**.
- **Affected components and locations:**
  - `crates/engine/src/policies/mod.rs`: `ManagedDownloadRemoval::prepare`/`remove` 473-512, `unlink_verified_copies` 538-560, `delete_local_copy` 1255-1276, `delete_selection_local_copies` 1321-1347
  - `crates/engine/src/catalog/group_removal.rs`: `remove_batch` 467-477, `remove_group_batch` 752-770
  - `crates/server/src/worker.rs`: `remove_group` 593-619, `cancel_jobs_for_files` 622-634
  - `crates/server/src/group_removal.rs`: `remove` 117-125
  - `crates/server/src/api.rs`: `category_delete_execute` 2872-2888
- **Observed condition:** Every byte of every copy is read and hashed while the catalog writer is held. Newsgroup and category deletion also hold the claim lock and the exclusive download-transition lock.
- **Expected condition and source:** `remove_group_in_steps` says a step "holds up everything that is written, so it is kept to a fraction of a second" (`worker.rs:549`). The final step ignores that rule.
- **Evidence and reproduction:** C-E-048. Download 100 GB in a group, start a crawl of another group, then remove the first group with "delete files". At an assumed 150 MB/s the locks are held for about 11 minutes, and about twice that on Linux.
- **Impact, likelihood and preconditions:**
  - All catalog writes stop. No job can be claimed, and running downloads block when next polled.
  - The stuck-job watchdog is suspended (C-E-056).
  - Shutdown waits on the claim lock before any timeout starts (C-F-022), and crawl leases can expire (C-F-019).
  - All files are opened before the first unlink, so a large batch can also exhaust a low Linux descriptor limit.
  - Likelihood is ordinary for users who delete large downloads.
- **Root cause:** Content verification is part of the critical section, although only the unlink and row changes need ordering.
- **Simplest remedy:** Journal the pending deletions, release the locks, then verify and unlink one copy at a time. Take the writer briefly per copy to recheck its row and record the result.
- **Alternatives and tradeoffs:** Hash before locking and recheck identity, size and modification time under the lock. That is a smaller change, but on Unix it weakens the check made just before the unlink.
- **Dependencies, risks, effort:** Must keep the `pending_local_deletions` crash protocol and the policy recheck. Coordinate with F-015 and F-032. Effort M.
- **Acceptance criteria:**
  - With a slow reader and 10 large copies, an unrelated write completes within 1 s throughout.
  - A crash at each step still recovers correctly.
  - The number of open handles stays constant as the batch grows.
- **Recommended disposition:** before_release.
- **Counterexample / disproof check:** I looked for a lock release before the callback. The transaction commits at 472, but writer guard `h` lives until the function returns. The stepped removal leaves files with local copies to this final step.
- **Limitations:** Durations are arithmetic, not measurements.

### C-F-017: A job whose end state cannot be written stays `running` until restart

- **Primary audit ID / related IDs:** 24 / 18, 20, 25.
- **Type / severity / confidence / evidence class:** defect / **P2** / high for the path, medium for frequency / **E2**.
- **Affected components and locations:**
  - `crates/server/src/worker.rs`: `run_job` 905-920, `execute_pool_job` 1389-1408, `execute_grouping_refresh` 1479-1494
  - `crates/engine/src/jobs/mod.rs`: `fail` 613-665, `reconcile_interrupted_jobs` 280-308
- **Observed condition:** If `complete`, `requeue` or `fail` cannot write, `run_job` tries `fail` once more at once. If that also fails, the task ends and the row stays `running` with no task behind it.
- **Expected condition and source:** A durable `running` state should mean that work is running. Start-up already enforces this rule.
- **Evidence and reproduction:** C-E-049, C-E-050. Make catalog writes return `SQLITE_FULL` as a crawl ends, then restore space. The row stays `running`.
- **Impact, likelihood and preconditions:**
  - The orphan permanently takes one of the `groups_at_once` places. With a value of 1, all crawls stop.
  - Its newsgroup is not scanned automatically, and daily maintenance never runs.
  - The UI shows endless work. A manual cancel or a restart clears it.
  - It needs a catalog write failure spanning both attempts: a full disk, an I/O error, or compaction through C-F-023.
- **Root cause:** The end state is held only in the finished task. Nothing compares durable `running` rows with `active` during operation.
- **Simplest remedy:** Keep unwritten outcomes in memory and retry them from the existing 500 ms `watch_connections` tick until stored.
- **Alternatives and tradeoffs:** Periodically requeue `running` rows that are not in `active`. This is more general, but it must hold the claim lock and allow for the gap in C-E-052.
- **Dependencies, risks, effort:** Runner only, no schema change. Effort S.
- **Acceptance criteria:** With writes failing for 30 s around a job's end, the row reaches its correct state within 5 s of recovery, without a restart. Cover success, transient failure and permanent failure.
- **Recommended disposition:** before_release.
- **Counterexample / disproof check:** The watchdog cannot help, because `end_pulse` has already removed the job. The scheduler skips running rows. Crawl ingest does check the disk reserve first, which makes `SQLITE_FULL` less likely but does not prevent it.
- **Limitations:** Not fault-injected.

### C-F-018: A catalog error after publication turns the finished file into a false "different file" conflict

- **Primary audit ID / related IDs:** 25 / 22, 23, 24.
- **Type / severity / confidence / evidence class:** defect / **P2** / high for the path, medium for frequency / **E2**.
- **Affected components and locations:**
  - `crates/engine/src/storage/intents/staged.rs`: `publish_stage` 597-612
  - `crates/engine/src/storage/intents.rs`: `finish` 299-353, `record_error` 373-384
  - `crates/engine/src/downloads/mod.rs`: `check_destination` 111-123
  - `crates/server/src/failure_text.rs`: 212-214
- **Observed condition:** The file gets its final name before `finish` records it. If `finish` fails, the intent correctly stays `publishing`, but only start-up reconciliation reads it. A retry in the same session finds a file with no record and reports a conflict.
- **Expected condition and source:** The comment at `intents.rs:235-238` says a `publishing` intent can still be finalized. A retry should do that.
- **Evidence and reproduction:** C-E-053, C-E-054. Fail the transaction in `finish`, restore writes, and select Retry. The message is "A different file with this name is already in the destination folder. Move or rename it, then try again."
- **Impact, likelihood and preconditions:** The complete, verified file is on disk, yet the user is told it is foreign. Following the advice downloads everything again. It needs a catalog failure in a short window, which is most plausible when a large download has filled the disk.
- **Root cause:** Recovery of `publishing` intents exists only at start-up.
- **Simplest remedy:** In `check_destination`, when no copy is recorded, look for a `publishing` intent with the same file and destination and pass it to the existing `recover`.
- **Alternatives and tradeoffs:** Retry `finish` a few times inside `publish_stage`. Simpler, but it does not cover a longer outage.
- **Dependencies, risks, effort:** Reuse the identity and digest checks so that a truly foreign file still conflicts. Related to F-026, which concerns only the start-up loop. Effort S.
- **Acceptance criteria:** After an injected `finish` failure, a retry finalizes the existing file without network traffic, with and without hard links. A foreign file at that path still conflicts and is left untouched.
- **Recommended disposition:** before_release.
- **Counterexample / disproof check:** `reconcile_intents` has one production caller, `attach_storage_and_pools` (`api.rs:144`). An explicit destination is reused, and an automatic one resolves to the same name, so a retry does not avoid the path.
- **Limitations:** Not fault-injected. A restart repairs the state if the user has not acted on the message.

### C-F-019: A crawl can delete its own expired leases and fail permanently

- **Primary audit ID / related IDs:** 20 / 18, 24, 25.
- **Type / severity / confidence / evidence class:** defect / **P3** / high for the logic, medium for the trigger / **E2**.
- **Affected components and locations:**
  - `crates/engine/src/catalog/repository.rs`: `claim_crawl_lease` 2167-2195
  - `crates/engine/src/jobs/crawl.rs`: `LEASE_TTL_SECS` 36, `Writer::claim` 1031-1045, `renew_for_commit` 1075-1104
  - `crates/server/src/failure_text.rs`: `classify` 108
- **Observed condition:** Planning and committing overlap. If more than 600 s pass without a commit and the next writer command is a claim, it deletes the crawl's own in-flight leases. The next commit reports "lost crawl lease". That is classed as `InternalPersistence`, so the job becomes `Failed` and is not queued again.
- **Expected condition and source:** The comment at `crawl.rs:1122` recognises that a fetch can outlive its lease, and renewal exists for that case. A lease should be lost only to another owner.
- **Evidence and reproduction:** C-E-055. Claim (1,5) and (6,10) with one `Writer`, set both expiries to 0, claim (11,15) with the same writer, then commit (1,5).
- **Impact, likelihood and preconditions:** A long crawl stops until someone retries it. Stored headers are kept, and no range is skipped. Triggers are a write longer than 10 minutes with a claim queued (C-F-016 can cause one), or system sleep.
- **Root cause:** Expiry cleanup does not exclude the caller's owner token.
- **Simplest remedy:** Add `AND owner_token<>?` to the `DELETE`.
- **Alternatives and tradeoffs:** Also requeue on a lost lease instead of failing. Worthwhile as a second layer, since the ranges are simply planned again.
- **Dependencies, risks, effort:** The overlap check still prevents double claims. Existing lease tests use different owners and should still pass. Effort XS.
- **Acceptance criteria:** The reproduction commits successfully. An expired lease of another owner is still reclaimed, and `reclaimed_chunk_prevents_batch_commit_and_preserves_new_owner` still passes.
- **Recommended disposition:** planned (a one-line change, suitable for the next fix batch).
- **Counterexample / disproof check:** If the commit runs first, it renews every lease and no harm follows. After sleep on Windows, the watchdog's 10-minute limit may requeue the job first. The failure therefore depends on command order.
- **Limitations:** The ordering after a real sleep was not tested.

### C-F-020: Any failed publication discards the resume record of a fully verified download

- **Primary audit ID / related IDs:** 22 / 23, 24, 25.
- **Type / severity / confidence / evidence class:** defect / **P3** / high / **E2**.
- **Affected components and locations:**
  - `crates/engine/src/storage/intents/staged.rs`: `publish_stage` 587-612, `resumable` 362-377
  - `crates/engine/src/storage/intents.rs`: `destination` 161-185, `record_error` 373-384
  - Callers: `downloads/mod.rs:225`, `repair/mod.rs:743`
- **Observed condition:** `forget_partial` runs after success and after every error. If the error comes before the file is moved, the bytes are complete on disk but can no longer be resumed.
- **Expected condition and source:** `downloads/mod.rs:200-201`: "verified parts stay on disk and the next attempt continues from them."
- **Evidence and reproduction:** C-E-053. Start a large download into a subfolder and rename that folder before it ends. `destination` returns `UnsafePathRedirection`, the intent changes state and the partial row is deleted. Retry recreates the folder and downloads everything again.
- **Impact, likelihood and preconditions:** The whole transfer is repeated and uses provider allowance. The old stage remains until the next start, so the retry needs the space twice. Any failure to open the destination folder maps to this error.
- **Root cause:** Cleanup is unconditional instead of depending on whether publication succeeded.
- **Simplest remedy:** Call `forget_partial` only on success or when the intent has reached a state that cannot continue. For an unavailable destination folder, leave the intent in `staging`.
- **Alternatives and tradeoffs:** Recreate the missing folder and retry once. This handles the common case only.
- **Dependencies, risks, effort:** Combine with C-F-018. `reopen` already accepts a new destination. Effort S.
- **Acceptance criteria:** After the folder is renamed, a retry publishes without fetching any article. A real conflict still releases its staged bytes. No stage remains without a record.
- **Recommended disposition:** planned.
- **Counterexample / disproof check:** `ensure_parents` holds its folder handles only until it returns, so the folder can be renamed during the transfer. `resumable` needs both `state='staging'` and the partial row, and both are gone.
- **Limitations:** Not executed on NTFS or exFAT.

### C-F-021: Long-lived background loops are neither restarted nor reported when they die

- **Primary audit ID / related IDs:** 24 / 18, 20, 35.
- **Type / severity / confidence / evidence class:** design_risk / **P3** / high for the structure, low for a trigger / **E2**.
- **Affected components and locations:**
  - `crates/server/src/lib.rs`: `serve` 224-232, 268-280
  - `crates/server/src/scheduler.rs`: `tick`/`pass` 143-164, 376
  - `crates/server/src/worker.rs`: `spawn_until` 764-765
  - `crates/server/src/backups_api.rs`: `spawn` 207-220
  - `crates/engine/src/media/prefetch.rs`: `lock` 129-131
- **Observed condition:**
  - The scheduler and optional prefetch share one task through `tokio::join!`. A panic in prefetch also ends automatic scans, tuning and timed pauses.
  - The scheduler holds a standard mutex for the whole pass and locks it with `.expect`. One panic makes every later tick panic too.
  - `watch_connections`, which hosts the stuck-job watchdog and provider reconnection, sits in a `JoinSet` that nobody polls.
  - A panic in the full-backup thread ends automatic full backups.
  - `serve` looks at these handles only at shutdown and ignores the join error.
- **Expected condition and source:** The job runner, retention, rejoin, grouping and automation loops already survive a panicking step. Other shared locks tolerate poison.
- **Evidence and reproduction:** C-E-058 and the locations above. Inject one panic into each loop. The application keeps serving, but the function is gone until restart.
- **Impact, likelihood and preconditions:** Silent loss of scans, reconnection, hang detection or backups. It needs a panic, and I found no concrete one in these loops.
- **Root cause:** No common supervision, and inconsistent handling of poisoned locks.
- **Simplest remedy:** Spawn the scheduler, prefetch and connection watcher through one small helper that logs an unexpected end and restarts after a delay. Use `unwrap_or_else(|e| e.into_inner())` for the scheduler, scan-hold and prefetch locks. Wrap the backup check in `catch_unwind`.
- **Alternatives and tradeoffs:** End the process when a critical loop dies. Clear, but harsh for a desktop application.
- **Dependencies, risks, effort:** Restart with fresh state, or make sure half-updated scheduler state is harmless. Effort S.
- **Acceptance criteria:** For each loop, one injected panic is logged and the loop works again within 60 s. A prefetch panic does not affect the scheduler.
- **Recommended disposition:** planned.
- **Counterexample / disproof check:** The scheduler does handle a tick's `JoinError`, but the poisoned lock defeats it. Desktop logs record panics through a hook, so the first panic leaves a trace. Nothing reports the lost function.
- **Limitations:** Latent; no triggering input is known.

### C-F-022: Console/Docker shutdown has unbounded waits before and after its timeouts

- **Primary audit ID / related IDs:** 18 / 20, 24, 37.
- **Type / severity / confidence / evidence class:** defect / **P3** / high / **E2**.
- **Affected components and locations:**
  - `crates/server/src/lib.rs`: `serve_application` 142-154, `serve` 253-298
  - `crates/server/src/worker.rs`: `requeue_for_shutdown` 667-675
  - Blocking work without a stop signal: `downloads/mod.rs:126-134`, `server/src/group_removal.rs:51,117-125,138`, `worker.rs:1012`
- **Observed condition:** `requeue_for_shutdown` waits for the claim, transition and writer locks with no limit. After "shutdown complete", dropping the runtime waits for every blocking task that has started. Rehashing an existing copy and the final group-removal step cannot be cancelled.
- **Expected condition and source:** The log messages promise "exiting anyway" after each timeout. Backups and compaction were moved to plain threads for this reason.
- **Evidence and reproduction:** C-E-051. Start a download whose finished copy is very large and has a newer modification time, then press Ctrl+C during the hash. The process logs completion and stays.
- **Impact, likelihood and preconditions:** The console seems to hang, or Docker kills the process. The log gives the wrong reason. Data stays recoverable, because the operations are journaled.
- **Root cause:** Time limits cover the waiting tasks, not the blocking threads or the initial lock.
- **Simplest remedy:** Build the runtime explicitly and end it with `shutdown_timeout`. Run `requeue_for_shutdown` on a plain thread with a deadline; start-up reconciliation covers what it misses.
- **Alternatives and tradeoffs:** Pass a stop flag into every long operation. Cleaner, but more work and easy to miss in new code.
- **Dependencies, risks, effort:** A process that ends with threads running must rely on crash safety, which already applies to SIGKILL. Check with F-041, whose subject is only the configured grace period. Effort S.
- **Acceptance criteria:** With a blocking task and a held claim lock injected, the process ends within the documented limit, the log names what was abandoned, and the next start recovers.
- **Recommended disposition:** planned.
- **Counterexample / disproof check:** The window app is protected by `GiveUp` and `TerminateProcess` (`shell/limit.rs:79-94`); the console app has no equivalent. Media workers end when their async task is dropped, so they do not cause this wait. My earlier report noted the gap (C-E-012, C-E-023) but did not raise a finding.
- **Limitations:** Not timed. The unlimited wait is documented Tokio behaviour, also stated in the repository's own comments.

### C-F-023: The compaction hold can miss a claim in progress or a just-claimed grouping job

- **Primary audit ID / related IDs:** 20 / 06, 18, 24.
- **Type / severity / confidence / evidence class:** defect / **P3** / high for the logic, low for frequency / **E2**.
- **Affected components and locations:** `crates/server/src/worker.rs`: `hold` 705-724, `claim` 818-879, `execute_grouping_refresh` 1421-1458. Caller: `compact_api.rs:182-190`.
- **Observed condition:** There are two gaps.
  1. A claim that passed the `held` check can take the claim lock after `hold` has requeued everything. `hold` can see `active` empty before the claim registers, so compaction starts with a job running.
  2. A grouping job can be requeued before it registers its cancel flag. It never checks that its row is still `running`, so it does all its work anyway.
- **Expected condition and source:** The `hold` comment says it "waits until none of them works any more".
- **Evidence and reproduction:** C-E-052. Pause `claim` between lines 824 and 836, run `hold`, then resume the claim.
- **Impact, likelihood and preconditions:** In case 1 the job's writes fail with `CatalogBusy`, including both end-state writes, which orphans it as described in C-F-017. In case 2 the hold may give up after 120 s. The window is short.
- **Root cause:** The flag is checked outside the lock that orders claims against holds, and `active` is registered after that lock is released.
- **Simplest remedy:** Recheck `held` inside the closure next to `stopping`, and insert into `active` before releasing the claim lock. Give grouping jobs the same state check that `execute_pool_job` has at 1324-1330.
- **Alternatives and tradeoffs:** Let `hold` keep the claim lock throughout compaction. That would block API handlers that need the lock.
- **Dependencies, risks, effort:** `held` and `active` must be shareable with the blocking closure. Effort S.
- **Acceptance criteria:** With a barrier at each gap, `hold` never returns while a job is active or can become active. A requeued grouping job does no work.
- **Recommended disposition:** planned.
- **Counterexample / disproof check:** `CatalogWriter::lock` checks for compaction before and after waiting, so the late job cannot write into the file being replaced. I found no path to catalog corruption.
- **Limitations:** The interleaving was derived by reading, not forced.

### C-F-024: An aggregate waiter can decrement another run's counter and wrap it

- **Primary audit ID / related IDs:** 21 / 19, 20.
- **Type / severity / confidence / evidence class:** defect / **P4** / medium / **E2**.
- **Affected components and locations:** `crates/engine/src/catalog/aggregate.rs`: `Aggregates::get` 385-454.
- **Observed condition:** A waiter is counted on the run it joined. If that run ends and another starts under the same key before the waiter wakes, the waiter stays in the loop. On timeout it runs `job.waiters -= 1` on the new run, which never counted it.
- **Expected condition and source:** The count should equal the callers waiting for that run, because it decides when abandoned work is cancelled.
- **Evidence and reproduction:** Caller A waits on run 1. Run 1 ends. Caller C gets a stale result and starts run 2, which has 0 waiters. A wakes and times out, so the count goes from 0 to −1.
- **Impact, likelihood and preconditions:** Release builds wrap to the maximum, so abandoned work on that run is not cancelled. With another waiter present, the count can instead reach 0 too early and cancel a run that is still wanted. Debug builds panic. The timing is narrow and the effect ends with the run.
- **Root cause:** Waiters are matched by key, not by run.
- **Simplest remedy:** Remember the run's `started` value when joining. Decrement only if it still matches; otherwise join the new run properly.
- **Alternatives and tradeoffs:** `saturating_sub` removes the wrap but can still cancel wanted work.
- **Dependencies, risks, effort:** Do this together with the admission rework in F-005. Effort XS.
- **Acceptance criteria:** A deterministic test of the sequence above leaves the count at 0, and run 2 is still cancelled when its real waiters leave.
- **Recommended disposition:** planned, with F-005.
- **Counterexample / disproof check:** No `[profile]` or `overflow-checks` setting exists, so the release default applies. The state lock is released during `wait_timeout`, which allows the interleaving. This differs from F-005, which concerns thread admission.
- **Limitations:** Not reproduced.

---

## 3. Recommended order

1. **C-F-016** first, because it also triggers C-F-019 and C-F-022.
2. **C-F-019**, a one-line change.
3. **C-F-017 with C-F-023**, since the second can cause the first.
4. **C-F-018 with C-F-020**, which share the publication code.
5. **C-F-022**, then **C-F-021**.
6. **C-F-024** with F-005.

---

## 4. Examined and clean / no new issue

**Locks and async**
- `blocking.rs`: `block_in_place` is used only on a multi-thread runtime, and poisoned locks are tolerated.
- `block_in_place` in `crawl.rs:2183-2189` has its own runtime check.
- I found no standard lock held across an `.await` in the files read. Download polling takes its lock again for each poll.
- The claim, then transition, then writer order was consistent in every path I read. I found no lock-order deadlock.
- `nntp/governor.rs` and `reach.rs`: permits and waiting entries are released on cancellation. Viewers can pass queued background work.
- `repository.rs`: a poisoned writer rolls back its open transaction and clears the poison.
- `compact.rs`: the switch and crash-recovery steps are sound. The compaction thread catches panics and always reports an end.
- Crawl planning cannot skip a range after a lost lease.
- `sse.rs`, `range.rs` and `playback_api.rs`: nothing beyond F-029 and F-031. Stream slots are released on every exit path.

**Processes, pipes and handles**
- `worker_broker.rs`: the worker is killed before the pipe thread is joined, so a blocked write cannot deadlock.
- `worker_windows.rs`: handles are owned, inheritance is serialised, and confinement is checked before the process resumes. The worker's error pipe is closed at our end, so it cannot fill up.
- `worker_linux.rs`: children are killed and reaped on drop. One long-lived thread spawns them, as the parent-death signal requires.
- `video_tools_windows.rs`: the four scratch slots do not leak. Entries go when their source is dropped, the count is capped, files are deleted on close, and leftovers are removed at start-up.
- `video_tools_linux.rs`: the in-memory files are sealed and owned.

**Storage**
- `intents.rs` and `staged.rs`: bytes are flushed before their extents are recorded, and stages are flushed before publication. Unix directories are synced.
- `ntfs_hardlink.rs`: never overwrites. The exFAT move flushes the renamed file. Buffer size and alignment are handled.
- `directory.rs`: `sync` does nothing on Windows. I found no resulting data-loss path in the publication code, since the exFAT move flushes explicitly.
- `pio.rs` handles short reads and writes. `windows_acl.rs` frees its allocations and rejects unknown entry types.
- `RootLocator::save` syncs and uses a write-through replace. The bootstrap nonce is synced and valid for one run only.
- `root.json` stores canonical paths, so long `\\?\` paths are kept.
- `container_fs.rs` uses a strict file-system allowlist.

**Panics**
- Production `unwrap`/`expect` calls in the listed modules are mostly lock poisoning or guarded invariants. I found no input-driven panic beyond F-004.
- The media single-flight cache recovers when its leading request is cancelled.

**Not fully covered**
- I read only parts of `storage/lifecycle.rs`, `private_root.rs`, `backup_upkeep.rs`, `media/thumb_store.rs`, `media/probe.rs` and `retrieval/reader.rs`, or only searched them for panics. They should not be counted as audited clean here.
- Real behaviour on drive removal, system sleep, a full disk and container stop needs runtime tests.