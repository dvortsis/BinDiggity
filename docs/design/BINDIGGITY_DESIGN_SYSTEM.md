# BinDiggity Phase 1 design specification

**Gate status — ready for independent review.** This specification covers all 70 public methods of `ApiClient`, its constructor, its two private helpers and the workflows in `App.tsx` and all five component files. It assigns exactly one interaction class to each of the 45 public methods that changes application, session or client-local state. The 40 palettes passed all 280 required text-contrast checks and 80 additional success/warning checks.

**Source baseline** — `c3b0e994d8eb037f5f78c35ad4587178e2b159db`. Phase 1 is a read-only design deliverable. The asset derivatives, MIME additions, binary rename and UI behavior specified for Phase 2 are implementation requirements. Independent sign-off and rendered accessibility testing remain pending.

## 1. Information architecture

### 1.1 Workspace navigation

**Revision (December 2026).** The owner's reference screenshot supersedes the earlier six-destination rail. The shell is a full-width navy header above a navigation rail and a rounded content canvas. Skin and theme choices stay in Settings → Appearance and the session menu, never in the rail.

The rail groups its entries as shown below. Entries with a key keep `Alt+1`…`Alt+8` in rail order. Photos, Videos, Archives and NZB are library shortcuts into the same browse surface, preset to one content type. Each entry keeps its accessible name when collapsed and uses `aria-current="page"` when active.

| Key | Rail entry | Page title | Primary task and contents |
|---|---|---|---|
| `Alt+1` | **Home** | Home | Overview: provider, group, crawl and download status cards, the next setup step, recent jobs, saved-view counts and quick links. |
| `Alt+2` | **Discover** | Discover | Find, inspect and act on media. Photos, Videos, Archives, NZB and Unidentified tabs. Sets/Files projection. Group by Sender, Subject up to number, Subject first two words, File pattern, Sequence or Date. Grid, Gallery, Details and Threaded view toggles with thumbnail size. Filter pills, sort, applied chips, hierarchy, pagination, bulk selection, File Details, Set Inspector, Media Viewer, slideshow and archive members. |
| `Alt+3` | **Groups** | Groups | Your groups: one row per newsgroup with its state, progress, problems and files by type, plus Start or Stop and Settings; filters by state, search, sort, crawl order, how much each group shows (Compact, Standard or Detailed) and how many groups are crawled at once. A row opens to Settings, Crawls and Crawl a part. All crawls: every crawl and set rebuild with progress, pause/resume/cancel, retry and errors. Find groups: Add a group by name, and the list of the providers. |
| — | **Photos**, **Videos**, **Archives**, **NZB** | Photos / Videos / Archives / NZB | The Discover surface preset to one content type, without the content tabs. |
| `Alt+4` | **Saved views** | Saved views | Saved searches, Bookmarks and Virtual scopes. |
| `Alt+5` | **Queue** | Queue | Downloads only; crawls are on Groups. Speed, time left, what is left, and the controls of the whole queue. Below it Downloading, Up next in its order, Paused, Failed and Finished, with controls for one or many and Job Details with supplemental NZB. |
| `Alt+6` | **Downloads** | Downloads | Local copies, NZB import/export and archive lookup, Cache. |
| `Alt+7` | **Rules** | Rules & review | Rules and Rule Preview, per-rule exceptions, Hidden files and Decision history. |
| `Alt+8` | **Settings** | Settings | Appearance (skins, palettes, density, scale), Providers, Automation, Storage, Shortcuts and About. |

The header contains the BinDiggity logo, catalog search with the **Search or run a command** (`Ctrl+K`) chip, a Providers widget (enabled of configured, or Offline Mode), a Crawl widget (share, headers read, speed with a sparkline, groups and queue, which opens Groups), a session-local activity list and the session menu. The session menu holds Quick Appearance, Open Appearance Settings, Keyboard shortcuts and **Sign Out**. Each page names itself with its own heading in the canvas. The footer keeps the transfer summary without crawls, the files found by the running crawls by type, Offline Mode, Pause All and the live status region.

Header and Browse indicators show only recorded facts. Provider "online" state, crawl throughput, trust scores and user identity are not recorded, so the interface shows enabled providers, running crawl counts, structural completeness and the session mode instead.

### 1.2 Existing component ownership

| Existing component or surface | Destination and retained capability |
|---|---|
| `App.tsx` → `Session`; `AuthGate.tsx` | Pre-workspace splash, status check, desktop launch nonce, manual loopback unlock, Docker login, retry, expiration and sign-out. |
| `App.tsx` → header, query controls, hierarchy, results | Shared shell and Browse. The results skip link resolves on every section. |
| `App.tsx` → bulk selection, set editor, preview | Browse selection bar, File Details, Set Inspector and Media Viewer. File and set actions remain available across all four presentations. |
| `App.tsx` → Jobs & Providers, Downloads & Cache, Hidden Files | Queue; Downloads → Local copies, Cache; Settings → Providers; Groups; Rules → Hidden files. |
| `ProvidersPanel.tsx` | Provider and credential management in Settings → Providers. Follow/crawl in Newsgroups. Both consume one provider inventory. |
| `WorkflowViews.tsx` → `SavedScopesView` | Saved searches, Bookmarks and Virtual scopes, with contextual save/bookmark actions in Browse. |
| `WorkflowViews.tsx` → `NzbArchivesView`, `ArchiveEntriesTable`, `loadArchiveEntries` | Downloads → NZB, Job Details and Browse → Archive Details. Contextual inspection and manual ID lookup use the same loader and table. |
| `NzbIntake.tsx`, `NzbDropTarget.tsx` | The NZB file list in Downloads → NZB and the drop overlay over the canvas. `App.tsx` owns the list. |
| `ArchivePasswords.tsx` | The Password block in File Details, the Set Inspector and the archive lookup in Downloads → NZB. |
| `ThemesSettings.tsx` → appearance, profiles, switches, stats and evidence | Settings → Appearance, Automation and Providers → Contribution; Rules & review → Decision history. Retain Refresh Activity. |
| `ThemesSettings.tsx` → `PoliciesPanel` | Rules & review → Rules. File → Protect opens the same authoring preview with its target filled in. |
| `StorageBackupPanel.tsx` | Settings → Storage → Diagnostics, Maintenance, Prune and Backups. |
| `themes.ts` | All 30 curated themes, density settings, one preference resolver and document-root application shared by the gate and workspace. |

### 1.3 Splash and authentication state machine

1. **Initial HTML.** `frontend/index.html` contains visible **BinDiggity** and a real `<p role="status">Checking session.</p>` inside the initial root. The browser can render this text on parsing the document, before React starts or any image is requested, loaded or decoded. The splash art is optional decoration with reserved dimensions. No image promise, `onload`, `decode()`, font download or minimum display timer gates status or authentication.
2. **Appearance initialization.** The same-origin module entry in `main.tsx` synchronously resolves available preferences and applies root tokens **before the first React render**. The React checking view retains the live status until the check completes. `index.html` contains no inline theme script, inline event handler or bootstrap secret.
3. **Desktop launch.** Read `#bootstrap=…` once, remove the fragment via `history.replaceState` while preserving pathname/query, then submit the nonce. Guard against duplicate consumption during React Strict Mode replay. On success install the returned CSRF token and enter Browse.
4. **Ordinary launch.** Read `authenticated`, `mode` and optional `csrf_token` from `getAuthStatus()`. Restore a supplied token, or clear it on an unauthenticated response. An unknown-mode connection error shows **Retry Session Check**. Catalog, jobs, thumbnails and media stay behind the gate.
5. **Loopback.** Label the masked field **Bootstrap Nonce**. Explain the location `runtime/bootstrap.nonce` in the private data directory. Allow paste, trim nonce input and submit via **Unlock Session**. Phase 2’s `bootstrap_consumed` message is **“This single-use bootstrap nonce has already been used. Restart bindiggity-app to generate a new nonce in runtime/bootstrap.nonce.”** Update the executable and message together.
6. **Docker.** Label the masked field **Admin Password**. Submit via **Sign In**. Reject blank input while preserving significant password whitespace. Enable `current-password` autocomplete for password and `one-time-code` for nonce. Clear submitted secrets, prevent duplicate submission and associate errors with the field.
7. **Authenticated.** Focus the Browse heading or results entry point. Load query and auxiliary resources independently. A provider-statistics failure cannot erase successful Browse results.
8. **Expired/revoked.** A workspace API `401` from any panel clears the CSRF token, stops timers and polling, closes protected surfaces and discards protected in-memory data, selection and confirmations. Return to the known-mode gate, or recheck mode. Ignore late protected responses. Successful reauthentication starts a fresh read and never replays a mutation.
9. **Sign out.** Disable repeat submission. `logout()` clears the client token even on failure. Exit the workspace. If the server outcome is unknown, say **“Could not confirm sign-out. Retry the session check.”**

## 2. API parity register

Paths are relative to `/api/v1`. Braced segments represent encoded parameters. Preserve `DecimalId` strings through transport, routing, comparison, selection and confirmation. Numeric exceptions and their test boundaries are specified in §6.

### 2.1 Session, Browse and Set Inspector

| Client member | Transport | Owning surface and result |
|---|---|---|
| `constructor(config)` | Local | Session owns one stable client. Preserve optional initial token and injected-client support. |
| `request<T>` · private | Shared transport | Same-origin credentials. JSON content type when a body exists. `X-CSRF-Token` for non-GET requests when set. Preserve HTTP status, error code/message, fallback errors, 204 and empty bodies. |
| `setCsrfToken` | Local | Restore/install/clear the in-memory token at session boundaries. |
| `getAuthStatus` | `GET /auth/status` | Splash, retry and authenticated-state verification. |
| `authenticate` · private | Shared auth POST | Submit `{nonce}` or `{password}` and install `csrf_token`. `cookie_name` is transport metadata. |
| `bootstrapAuth` | `POST /auth/bootstrap` | Desktop fragment exchange and manual loopback unlock. |
| `login` | `POST /auth/login` | Docker sign-in. |
| `logout` | `POST /auth/logout` | Session menu → Sign Out. |
| `queryCatalog` | `POST /query` | Browse, paging, group/set scopes, saved searches, virtual scopes and server-evaluated matching selection. Send AST, optional `search_phrase`, `branch`, `cursor`. |
| `createSelection` | `POST /selections` | Freeze selected explicit file IDs and `action_kind`. Retain `manifest_id`, `digest_hex`, publication `meta`. |
| `refreshGrouping` | `POST /grouping/refresh` | Sets → Refresh Grouping Now, current `content_type`, `block_cap=500`. Show created, updated, removed and deferred totals. |
| `listSetMembers` | `GET /sets/{setId}/members?content_type={type}` | Inspector, eligible-member resolution, ordered set preview and Next Set playback. |
| `lockSet` | `POST /sets/{setId}/lock` | Set properties. Patch `title`, `set_tag`, `user_confirmed`, `membership_locked`, `sequence_locked`. Omit untouched fields. Explicit null clears a nullable title/tag. |
| `reorderSetMembers` | `POST /sets/{setId}/reorder` | Save Order with the ordered **file IDs**. |
| `rejectSetMember` | `POST /sets/{setId}/reject-member` | Confirm Reject Member against the named set and file. |
| `splitSet` | `POST /sets/{setId}/split` | Confirm Split Set with selected file IDs and optional title; inspect returned new set. |
| `mergeSets` | `POST /sets/merge` | Confirm Merge Sets with target, sources and optional title; inspect returned target. |
| `mediaUrl` | URL builder `/media/{fileId}` | Authenticated full image or native video source, including range seeking. |
| `thumbnailUrl` | URL builder `/media/{fileId}/thumbnail?edge={edge}` | Lazy photo thumbnails, edge 256, or 512 when tile width × pixel ratio is over 256. `.media-tile` fixes the slot, fades the picture in and carries the GIF badge. Named fallback on failure. |
| `hideFile` | `POST /files/{fileId}/hide` | File menu/Viewer → Hide; refresh Browse and personal hidden inventory, offer Undo. |
| `unhideFile` | `POST /files/{fileId}/unhide` | Hide Undo and Rules & review → Hidden files → Unhide. |
| `blockFile` | `POST /files/{fileId}/block` | Confirm Block File. Close affected media; refresh results and rules. Recovery uses the corresponding logical-file block rule. |
| `purgeFileMetadata` | `DELETE /files/{fileId}/metadata` | File Details, Media Viewer or Local copies → Confirm Remove from catalog for the **file ID**. |

### 2.2 Newsgroups, providers and transfers

| Client member | Transport | Owning surface and result |
|---|---|---|
| `listGroups` | `GET /groups` | Newsgroups, Browse scope picker, group counts and optional prune group. |
| `createGroup` | `POST /groups` | Add a group by name with `endpoint_id`, `group_name`, `followed:true`. Keep returned `group` and `epoch_id`. |
| `getWorkSchedule` | `GET /automation/schedule` | Default refresh, holds and pauses in Settings → Automation. On Groups: settings, crawl order and what was read at each provider. |
| `updateGroupRefresh` | `PUT /automation/groups/{groupId}` | Groups → Settings. A field that is null follows the default. `providers` names the accounts it is crawled from; null is every one that has it. |
| `startGroup` | `POST /automation/groups/{groupId}/start` | Groups → Start. Ends the stop of the group, resumes its paused crawls and reads until it is covered. |
| `pauseWork` | `POST /automation/pause` | Groups → Stop, and the pauses in Settings → Automation. |
| `updateCrawlOrder` | `PUT /automation/crawl-order` | Groups → Set order. An empty list lets the groups take turns. |
| `updateGroupsAtOnce` | `PUT /automation/groups-at-once` | Groups → Groups crawled at once, 1 to 20. The others wait for their turn. |
| `listProviders` | `GET /providers` | Provider settings, group provider picker and configured count. |
| `createProvider` | `POST /providers` | Add Provider. Reconcile returned provider and credential-lock state. |
| `testProviderDraft` | `POST /providers/test` | Test the entered provider settings before saving. Nothing is stored. |
| `updateProvider` | `PUT /providers/{endpointId}` | Edit Provider, replace/clear credentials, change host/port/TLS or role. Review exact changes before saving. |
| `deleteProvider` | `DELETE /providers/{endpointId}` | Confirm Remove provider. Report `deleted` or `disabled_in_use`, then refresh. |
| `listProviderStats` | `GET /providers/stats` | Providers → Contribution → Refresh Activity. While `counting` is set, the posts are counted for the first time and `location_count` is absent. |
| `listJobs` | `GET /jobs` | Queue (downloads), Groups → All crawls (everything else) and footer counts. |
| `enqueueJob` | `POST /jobs` | Groups → Settings → Crawl a part uses `header_crawl`. Sets → Queue Grouping Job uses `grouping_refresh`. |
| `pauseJob` | `POST /jobs/{jobId}/pause` | Pause queued/running job; reconcile `changed` and returned `job`. |
| `resumeJob` | `POST /jobs/{jobId}/resume` | Resume paused job. |
| `cancelJob` | `POST /jobs/{jobId}/cancel` | Confirm Cancel Job for a queued/running/paused job. |
| `getDownloadQueue` | `GET /downloads/queue` | Speed, history, connections and settings of the queue. Read every second on Queue while something downloads, and every 2.5 seconds elsewhere for the bottom bar. |
| `pauseDownloadQueue`, `resumeDownloadQueue`, `setDownloadsAtOnce` | `POST /downloads/queue/pause`, `/resume`, `/at-once` | The answer is the new state of the queue. |
| `moveDownloads`, `startDownloadNow`, `changeDownloads`, `clearDownloads` | `POST /downloads/queue/move`, `/start`, `/change`, `/clear` | For one row, the selection or a whole section. Cancel asks first when something was already fetched. Clearing takes downloads off the list and keeps every file, so it asks only when it has to stop some. |
| `clearPartialDownloads` | `POST /downloads/partials/clear` | For one, the selected or all interrupted downloads. Keeps their parts, so it does not ask. |
| `deleteDownloads` | `POST /downloads/delete` | For one row, the selection, all finished ones or the whole queue, and for several files or interrupted downloads under Downloads. Deletes the files from the disk. The question says how many and how large. |
| `listDownloads` | `GET /downloads` | Read `local_copies` for Local copies and `jobs` for Queue. Deduplicate by `job_id` in combined summaries. |
| `enqueueDownload` | `POST /downloads` | Download a file from Browse, member preview or Viewer. Optional advanced `dest_rel_path`. A file with an unchanged finished copy at its destination gets no job; the receipt lists it in `already_downloaded` and the status says so. |
| `enqueueManifestDownload` | `POST /downloads` | Queue Manifest Downloads using the frozen `manifest_id`. Show returned jobs. |
| `deleteLocalCopy` | `DELETE /downloads/{localCopyId}` | Confirm Delete Local Copy against the **copy ID** and managed relative path. |
| `getVideoStill` | Same URL, read with `fetch` | A picture from a video, with its length in `X-Media-Duration-Ms`. Asked for after 300 ms in view, two at a time, and cancelled when the tile leaves. The video tile stays as the placeholder and as the fallback. |
| `getThumbnailSettings` / `saveThumbnailSettings` | `GET`/`POST /settings/thumbnails` | "Load video thumbnails while browsing" in the Video playback panel. |
| `getCacheStats` | `GET /cache/stats` | Entries, bytes and budgets of files in memory, thumbnails in memory and thumbnails on disk. |
| `purgeCache` | `POST /cache/purge` | Confirm Purge Cache. Update both categories from returned `stats`. |
| `previewNzb` | `POST /nzb/preview` | Preview local `.nzb` or pasted XML. |
| `importNzb` | `POST /nzb/import` | Explicit import of XML with optional group. Show actual imported files/articles and refresh catalog. `newsgroup` says where most of the files are listed. |
| `exportNzb` | `POST /nzb/export` | Export explicit file IDs. Without `allow_incomplete`, missing parts give only a report. The server stops when the request is aborted. |
| `supplementalNzb` | `POST /jobs/{jobId}/supplemental-nzb` | Job Details or advanced manual ID entry in NZB. Attach XML and report `added_segments`. |
| `listArchiveEntries` | `GET /archives/{fileId}/entries` | Viewer or manual archive lookup → List Members. |
| `inspectArchive` | `POST /archives/{fileId}/inspect` | Sandboxed inspection after an empty successful list, or explicit Re-inspect. |
| `listPasswords`, `addPassword`, `removePassword` | `GET`, `POST` and `DELETE /files/{fileId}/passwords` | Password block. Removing asks first, because it removes the password from every file it came with. |
| `searchPasswords` | `POST /files/{fileId}/passwords/search` | **Look in this set’s text files**. Reads at most 3 text files of 64 KiB each, only when asked. |

### 2.3 Saved views, Rules & review and Settings

| Client member | Transport | Owning surface and result |
|---|---|---|
| `listSavedSearches` | `GET /saved-searches` | Saved views → Saved searches. |
| `createSavedSearch` | `POST /saved-searches` | Save Current Search with name, AST and presentation. |
| `deleteSavedSearch` | `DELETE /saved-searches/{searchId}` | Confirm Delete Saved Search by name and ID. |
| `listBookmarks` | `GET /bookmarks` | Saved views → Bookmarks. |
| `createBookmark` | `POST /bookmarks` | Bookmark file/set with typed target, decimal ID, label and optional note. |
| `deleteBookmark` | `DELETE /bookmarks/{bookmarkId}` | Confirm Remove Bookmark including its label/note. |
| `listVirtualScopes` | `GET /virtual-scopes` | Saved views → Virtual scopes. |
| `createVirtualScope` | `POST /virtual-scopes` | Create named scope from current AST. |
| `markVirtualScopeReviewed` | `POST /virtual-scopes/{scopeId}/mark-reviewed` | Mark Reviewed and reconcile reviewed revision and count. |
| `listPolicies` | `GET /policies` | Rules, including file-block recovery. Join exceptions by `rule_id`. |
| `createPolicy` | `POST /policies` | Rule Preview → Create Rule. Contextual Protect uses the same preview. |
| `togglePolicy` | `POST /policies/{ruleId}/toggle` | Enable/disable a supported rule; also disables a confirmed logical-file block. |
| `addPolicyException` | `POST /policies/{ruleId}/exceptions` | Add exception to one identified rule for one target kind and decimal ID. |
| `listHiddenFiles` | `GET /files/hidden` | Personal hidden-files queue. |
| `listDecisionEvidence` | `GET /decision-evidence?limit={limit}` | Decision history → Refresh Activity, default limit 50. |
| `getProfileSettings` | `GET /settings/profile` | Automation → Resource Profile and effective limits. |
| `updateProfileSettings` | `POST /settings/profile` | Apply a preset or save four custom limits. Use returned effective values. |
| `getContentChecks`, `saveContentCheckSettings` | `GET /content-checks`, `PUT /content-checks/settings` | Scrambled files in Jobs, read again every 3 seconds while the page is visible, and in Settings → Automation. |
| `identifyFiles`, `getFileContent` | `POST /content-checks/files`, `GET /files/{fileId}/content` | **Find out what this is** for up to 10,000 files, which may go on as background work, and what is known about one file in its details. |
| `listAutomationSwitches` | `GET /automation/switches` | Automation switches and footer Offline Mode/Pause All. |
| `setAutomationSwitch` | `POST /automation/switches/{switchKey}` | Send **`{enabled, reason}`**. The key is in the path. Use an accurate action source, or `null` for an omitted reason. Reconcile the returned switch. |
| `getStorageDiagnostics` | `GET /storage/diagnostics` | Storage → Diagnostics → Refresh Diagnostics. |
| `planPrune` | `POST /storage/prune/plan` | Retain exact criteria together with returned plan. |
| `executePrune` | `POST /storage/prune/execute` | Confirm Execute Prune with reviewed criteria; client supplies `confirmed:true`. |
| `runMaintenance` | `POST /storage/maintenance` | Run DB Maintenance; report `freed_bytes` and `integrity_ok`. |
| `listBackups` | `GET /backups` | Storage → Backups → Receipts. |
| `createBackup` | `POST /backups` | Create Tier A JSON or Tier B SQLite backup and report receipt. |
| `saveBackupPolicy` | `PUT /backups/policy` | How many automatic backups of each kind stay. |
| `deleteBackup` | `DELETE /backups/{receiptId}` | Confirm deleting one backup and its file. |
| `restoreBackup` | `POST /backups/{receiptId}/restore` | Confirm restoring a settings backup from the backups folder. |
| `startCompact` | `POST /storage/compact` | Confirm Compact with the time it takes. `GET` returns the plan, progress and last result. |
| `cancelCompact` | `POST /storage/compact/cancel` | Cancel until the files change places. |
| `restoreTierA` | `POST /backups/restore-tier-a` | Confirm Restore Tier A with reviewed `bundle_json`; show `restored_rows` and refresh affected state. |

## 3. Ten design standards

### 3.1 Content first

Desktop shell dimensions are a 232 px expanded rail or 72 px icon rail, a flexible center and an initially closed 340–420 px inspector (`clamp(340px, 27vw, 420px)`). The rail collapses to icons automatically between 768 and 1199 px unless the user pins it. The inspector docks at 1440 px and wider (1240 px with the rail collapsed) and overlays the canvas below that. The header is 68 px (the '90s Retro banner is 104 px, compacting to 76 px). Footer minimum height is 40 px. Both can grow with text. At 1280 px, initial Browse gives results at least 75% of viewport width. Results and long inspector lists scroll independently.

Below 960 px, Details overlays results. Below 768 px, the rail opens as a named navigation overlay. Only one narrow-screen overlay owns focus. At 320 CSS px the drawer may fill the viewport, controls wrap and footer detail moves into a disclosure. Tables may scroll inside labeled regions.

**Acceptance.** Toggle both side surfaces and open a file at 1440, 1280, 960, 768 and 320 CSS px. All rail entries and footer controls remain reachable. No permanent hierarchy, queue, hero or mascot reduces the default canvas; the rail mascot stays in the rail, hides when the rail is collapsed and shrinks in the phone navigation drawer. The footer never obscures the active row.

### 3.2 Progressive disclosure

| Upfront controls and information | Advanced surface |
|---|---|
| Browse tabs, Files/Sets, scope, literal search, Apply, sort field/direction, presentation, Filters and applied-filter summaries | Attribute builder and Hide Known Incomplete in Filters; null ordering in Sort options; hierarchy buckets and Clear Branch in a Files disclosure; singleton handling in Set query options. |
| File label, selection, Preview/Inspect, compact evidence and overflow | File Details for metadata, Bookmark, Hide, Block, Protect, destination and destructive actions. |
| Selected count and applicable primary action | Selection menu for manifest action kind, freeze, digest, export and eligible set merge. |
| Set identity, ordered members, View and Browse Set Files | Edit membership for reorder, reject, split and merge. Set properties for title, tag and lock changes. |
| Job kind, state, measurable progress and state-appropriate controls | Job Details for attempts, timestamps, failure details and **Supplemental NZB**. |
| Rule axis, basic target, live Rule Preview and Create Rule | Predicate JSON under Advanced and exceptions beneath their owning rule. |
| Resource preset and effective limits | Four editable resource limits only when Custom is selected. |
| Archive member path, format and size | Archive Details for packed size, encryption, IDs and timestamp. Manual ID lookup remains under advanced NZB tools. |
| Storage totals, Plan Prune and backup actions | Diagnostics breakdown, reviewed prune criteria, restore input and named confirmations. |

**Acceptance.** Every disclosed action has a keyboard path. Closing returns focus to its trigger. Applied constraints remain visible after closing the editor.

### 3.3 Consistent navigation and component tree

```text
Session
├─ Splash / AuthGate
└─ Workspace
   ├─ Skip link
   ├─ Header and session utilities
   ├─ Navigation rail
   ├─ Main #main-results
   │  ├─ Section heading and toolbar
   │  └─ Active sub-view / tabpanel / results
   ├─ Details drawer
   ├─ Footer and status region
   └─ Active dialog or popover, including Media Viewer
```

All five skins use this component tree, DOM order, commands, payloads and focus model. Shared components own selection, confirmation, preview, Undo and status behavior. Alternate Browse presentations can render different result structures. Skin changes only affect style and decoration.

**Acceptance.** Compare accessible trees, enabled commands and requests for identical data across all five skins. Changing skin with a set open preserves focus, selection, scroll and unsubmitted member order.

### 3.4 Native skinnable architecture

Set independent root preferences for skin, palette, scheme, density, font scale, file type icons and item counts. Skin tokens own geometry, bevels, corners, typography treatment, shadows and trim. Semantic palette tokens own colors. All 30 curated IDs work with all five skins. The two skin-relative palettes resolve against the active skin.

**Acceptance.** Change skin with a curated theme selected: its colors persist and the new geometry appears. Change skin with `skin-dark` selected: the new skin’s dedicated dark colors appear. Neither interaction causes a query or remount.

### 3.5 Keyboard first

| Context | Binding | Result |
|---|---|---|
| Authenticated workspace | `Ctrl+K` | Open Command Palette, focus input. Provide section commands and catalog search. Execute only on explicit activation. |
| Workspace outside editable controls | `/` | Open palette in catalog-search mode. Enter applies a literal Browse phrase. Escape abandons the draft. |
| Workspace | `Alt+1`…`Alt+6` | Open the corresponding rail section in §1.1, mark it current and focus its heading. |
| Focused result | `j` / `k` | Next/previous in loaded reading order. Clamp at page ends. |
| Grid/gallery | Arrow keys | Left/right one cell; up/down one visual row, preserving column where possible. In a table/threaded list, Up/Down move one row. Scroll the active result into view. |
| Focused result | `Space` / `x` | Toggle selection. Space on a native checkbox produces exactly one change. |
| Focused result | `Enter` | The same as a click, as chosen in Settings → Browsing. By default a file opens in the viewer and a set in the preview pane. A focused child control retains native activation. |
| Anywhere | Menu key, `Shift+F10` | Open the right-click menu of the element that has the focus (§3.12). |
| Browse | `i` | Toggle Details/Set Inspector. A visible **Details** button duplicates the command. Without an active item, show a selection instruction. |
| Workspace | `[` | Collapse/expand the rail, or open/close its narrow-screen overlay. |
| Workspace, except Settings and About | `r` | Refresh what the page shows, in place. |
| Workspace | `?` | Open Shortcuts dialog. Settings → Shortcuts includes the same reference and a switch to disable single-character shortcuts. |
| Horizontal tablist | `ArrowLeft`, `ArrowRight`, `Home`, `End` | Activate previous/next, first/last tab. Arrows wrap. One roving tab stop; Tab enters the panel. |
| Media Viewer | `ArrowLeft`, `ArrowRight`, `Escape` | Previous, next, close. Manual stepping stops slideshow. Native media seeking retains arrows when it owns focus. |
| Layered interaction | `Escape` | Dismiss only the topmost active layer: confirmation, dialog, popover or overlay. At bare results, clear selection, and without one leave the page of an opened part (§3.13). For **two or more items**, offer focusable **Undo clear selection**, restoring the exact typed IDs and prior active item within the same query publication. Never clear the query as a side effect. |

Match shortcuts using **`event.key`**, including the actual `?` generated by the keyboard layout. Ignore composing events, unrelated modifiers and repeats for toggles/submission. Yield to Windows **AltGr** when `getModifierState("AltGraph")` is true or `ctrlKey && altKey` is true. Single-character shortcuts yield in inputs, selects, textareas, contenteditable, comboboxes and native media controls. Modal and native widget handlers take precedence.

Some browsers or hosts reserve `Ctrl+K` or `Alt+1`…`Alt+8`. The visible **Search or run a command** button opens the palette, and each destination is reachable by rail and palette command. Call `preventDefault()` only after accepting an app shortcut. No workflow depends on intercepting a browser shortcut.

Dialogs trap focus and make background controls inert. The desktop inspector is nonmodal. Restore focus to the invoker, nearest surviving result or section heading. Invalidate selection Undo when the session, scope, projection or publication changes.

**Acceptance.** Type punctuation and shortcut letters in auth, search, predicate, destination and XML fields. Test AltGr text entry, browser-reserved shortcuts, multi-page selection clear/Undo, dialog return and pointer-free reordering.

### 3.6 Privacy and delivery

The UI represents a local or self-hosted installation. It has no fabricated account profile/avatar, cloud account, analytics beacon, remote font, CDN or runtime AI/ML dependency. Use system UI and monospace stacks by default. Provider traffic is a server responsibility. Browser UI assets, data, thumbnails and media use the installation origin.

Preserve the production CSP exactly:

```text
default-src 'self'; img-src 'self' data: blob:; media-src 'self'; style-src 'self' 'unsafe-inline'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'
```

Preserve same-origin credentials, CSRF handling, host/origin validation, `no-store`, `no-referrer`, `nosniff` and frame denial. No inline theme `<script>` is permitted. Display XML, archive paths, filenames, policy predicates and evidence as text. Keep credentials, bootstrap fragments, CSRF tokens and raw backup bundles out of preferences and logs.

**Acceptance.** Launch the production build with off-origin requests blocked. Exercise login, navigation, appearance, empty states and the viewer shell. Verify MIME types, headers and zero off-origin UI requests. Packaging criteria are in §3.10.

### 3.7 Evidence-based indicators

| Indicator | Evidence and display rule |
|---|---|
| Browse and hierarchy | Loaded count = `items.length`; total = `total_distinct`; buckets use `hierarchy[].buckets[].count`. Publication uses `meta.catalog_revision`, `policy_generation`, `semantic_version`. |
| Sets | “`matching_count` matching of `eligible_count` eligible.” Label `total_authorized_count` separately. A fraction bar may show **share of eligible members matching** for a positive denominator. |
| File identity and status | Name fallback: `display_filename`, `normalized_subject`, `file_id`. Use `normalized_sender`, `known_bytes`, `post_date_utc`, categorical `completeness` and `availability`. A numeric file-completeness bar requires a numeric source absent from this DTO. |
| Providers and groups | Count successfully loaded `providers` and `groups`. Followed count filters `followed`. `role` and `max_connections` are configuration. `credentials_locked` and `has_credentials` supply credential status. |
| Provider contribution | Use `epoch_count`, `location_count`, `unscanned_or_partial_ranges`, `unresolved_ranges`, `pruned_ranges` keyed by `endpoint_id`. |
| Jobs | State from `job.state`; counts derived from returned states. Render percentage only for a valid positive `progress_total` and consistent `progress_done`. Otherwise use meaningful returned units or indeterminate activity. Show attempts and actual failure fields. |
| Offline/Pause All | Derive `offlineMode` from `offline_mode.enabled` and Pause All from `pause_all.enabled` in the returned switch list. Distinguish a missing reading, an unreachable server and an enabled offline preference. |
| Local copies, cache and disk | Copy `byte_size`, `state`, `verified_at_utc`, `blake3_hex`; cache category usage and budget; diagnostic volume free/total. Handle unknown or zero denominators explicitly. |
| Saved review, policies and evidence | `new_since_reviewed_count`, `last_reviewed_revision`, `rule_revision`, `enabled`, actual exceptions. Evidence uses `event_id`, `recorded_at_utc`, `policy_version`, `trigger`, optional `scope_id`, `reason`. |
| Local UI observations | Selected count is the typed selection length. Viewer position is its index within the loaded sequence. A splash label names the operation underway. |

**Acceptance.** Test null, zero, unknown, partial, stale and failed reads. A failed read never becomes “0 results” or “Online.” Prohibit invented retention days, MB/s, ETAs, trust scores, provider liveness and item-level provider claims. The prune form’s age is user-entered criteria.

### 3.8 Complete mutation classification

Each public mutator appears **once** in the table. Methods grouped in one cell share a class, with their individual effects stated. Classes describe the interaction that commits the operation. A recovery path may exist after a confirmed operation.

**Two-step confirmation** means opening a target-specific review sends **zero** mutating requests. The review contains the named **Confirm…** button and **Cancel**. Cancel/Escape returns focus. Edits to target, payload, criteria or bundle invalidate prior review. Disable re-submission while pending. After an ambiguous write, reconcile before offering another attempt.

| Public mutator(s) | Class | Commit, inverse or justification |
|---|---|---|
| `deleteProvider` | Two-step confirmation | **Confirm Remove provider** names endpoint, host and effect on credentials. Display actual `deleted` or `disabled_in_use`. |
| `updateProvider` | Two-step confirmation | **Confirm Update Provider** reviews the diff for every edit. `clear_credentials:true` explicitly names credential removal. Host, port or TLS change identifies old/new endpoint and explains that the previous binding is cleared unless replacement credentials are supplied. Never echo secrets. |
| `rejectSetMember` | Two-step confirmation | **Confirm Reject Member** / **Cancel**, naming set and file. There is no restore-member endpoint. |
| `mergeSets` | Two-step confirmation | **Confirm Merge Sets** / **Cancel**, naming target, all sources and optional title. Original set identities may be lost. |
| `splitSet` | Two-step confirmation | **Confirm Split Set** / **Cancel**, naming source, selected members, count and optional new title. It creates a new set identity. |
| `deleteSavedSearch` | Two-step confirmation | **Confirm Delete Saved Search** names the saved definition. There is no restore operation for its original identity. |
| `deleteBookmark` | Two-step confirmation | **Confirm Remove Bookmark** names target, label and any note that will be lost. |
| `purgeCache` | Two-step confirmation | **Confirm Purge Cache** identifies payload and thumbnail cache. Explain possible refetch and offline availability impact. |
| `blockFile` | Two-step confirmation | **Confirm Block File** names the file and retrieval effect. To undo the block, open **Rules & review → Rules**, find the enabled `axis:"block"`, `target_kind:"logical_file"` rule for the exact file and **Disable** it via `togglePolicy(rule_id,false)`. Refetch rules because `blockFile` returns no rule ID. Other rules may still restrict the file. |
| `cancelJob` | Two-step confirmation | **Confirm Cancel Job** names job ID, kind and state. A cancelled job has no Resume transition. |
| `addPolicyException` | Two-step confirmation | **Confirm Add Exception** identifies rule, target kind and ID. The client exposes no remove-exception method. |
| `deleteLocalCopy` | Two-step confirmation | **Confirm Delete Local Copy** names managed path, bytes and copy ID. |
| `deleteDownloads` | Two-step confirmation | The question names how many saved files go, their size, what is stopped and which unfinished parts go. |
| `purgeFileMetadata` | Two-step confirmation | **Confirm Remove from catalog** names the file and catalog effect. Preserve server protection/refusal. |
| `executePrune` | Two-step confirmation | Plan and review immutable criteria/counts, then **Confirm Execute Prune** / **Cancel**. Never recompute the cutoff during confirmation. |
| `restoreTierA` | Two-step confirmation | Validate and review bundle and replaced user state, then **Confirm Restore Tier A** / **Cancel**. |
| `hideFile` | Undo toast | After acknowledgment, **Undo** calls `unhideFile` for the same ID. Persistent recovery is in Hidden files. |
| `unhideFile` | Undo toast | After an explicit Unhide, **Undo** calls `hideFile` for the same ID. The inverse invoked by a toast completes that toast without opening an endless chain. |
| `pauseJob`, `resumeJob` | Reversible toggle | Pause a queued/running job or resume a paused job back to the queue. Availability follows the current returned state. |
| `togglePolicy` | Reversible toggle | Explicit desired enabled state for editable axes. Reconcile rule ID, revision and returned enabled state. |
| `setAutomationSwitch` | Reversible toggle | Explicit `{enabled, reason}`. Footer and Settings share the acknowledged result. |
| `setCsrfToken` | Safe single-step | Local token installation/clearing is required at the session boundary and has no catalog target. |
| `bootstrapAuth`, `login`, `logout` | Safe single-step | A launch nonce or submitted credential requests session entry. Explicit Sign Out ends the session. Duplicate submission is suppressed. |
| `createSelection` | Safe single-step | Freezes reviewed file IDs and intent. Executing a download, export or deletion is separate. |
| `refreshGrouping` | Safe single-step | Explicit Refresh Grouping Now invokes the existing bounded grouping operation for the displayed content type. Report actual relationship changes and deferred blocks. |
| `lockSet` | Safe single-step | Explicit Apply sends only the reviewed metadata/lock patch. Release commands use the same API. The response acknowledges a write; it does not return a full lock snapshot. |
| `reorderSetMembers` | Safe single-step | Up/Down edits a discardable local draft; **Save Order** is the single commit of the visible sequence. Another reorder can change it again. |
| `createProvider`, `createGroup` | Safe single-step | Add Provider creates the reviewed endpoint. Follow associates the named group with the chosen provider; crawling is a separate command. |
| `enqueueDownload`, `enqueueManifestDownload`, `enqueueJob` | Safe single-step | A named command requests work for one file, one frozen manifest or a displayed crawl/grouping scope. Return the actual job and expose its available controls. |
| `createPolicy` | Safe single-step | **Create Rule** commits the continuously visible Rule Preview. The resulting supported rule can be disabled. Preview edits send no mutation. |
| `importNzb`, `supplementalNzb` | Safe single-step | Explicit Import adds catalog observations for the chosen XML/group. Explicit Attach adds supplemental segments to the displayed job. Both identify input/target, retain errors and report actual additions. |
| `inspectArchive` | Safe single-step | Requests sandboxed observation of archive members and records inventory. It does not extract or execute members. |
| `createSavedSearch`, `createBookmark`, `createVirtualScope` | Safe single-step | Explicitly create a named reference or stored query. They do not alter source files or existing memberships. |
| `markVirtualScopeReviewed` | Safe single-step | Explicit **Mark Reviewed** advances only that scope’s review watermark. Show its current new-item count before the action. |
| `runMaintenance` | Safe single-step | Explicit database maintenance invokes the existing maintenance operation. Expose freed bytes and integrity outcome; pruning has a separate confirmation. |
| `createBackup` | Safe single-step | Creates the selected tier’s backup and receipt. Restore is separately confirmed. |
| `saveBackupPolicy` | Safe single-step | Changes how many automatic backups stay. The next automatic backup applies it. |
| `deleteBackup` | Two-step confirmation | Deletes the backup’s file and receipt. |
| `restoreBackup` | Two-step confirmation | Merges the settings backup into the current settings. |
| `startCompact` | Two-step confirmation | Amber. Pauses jobs and refuses changes until it ends. The catalog’s content stays the same. |
| `cancelCompact` | Safe single-step | Deletes the unfinished copy. |
| `updateProfileSettings` | Safe single-step | Apply a named preset or validated custom limits and show the effective values. The user can reapply a prior configuration. |

`queryCatalog`, `previewNzb`, `exportNzb` and `planPrune` use POST for read/compute operations. GET methods and URL builders have no user mutation classification. The private helpers `request` and `authenticate` inherit the invoking operation’s behavior. Selection-clear Undo is UI-local and does not call `ApiClient`.

An Undo toast is focusable, pauses dismissal on focus/hover and retains an actionable error on failure. Personal Hide always has a durable recovery path in Hidden files. Set rejection and split/merge never present a fictitious Undo.

### 3.9 Accessibility

Use one active `main#main-results`, a visible-on-focus skip link, named navigation, header, complementary drawer and footer. Put tabpanels inside `main`. Each section has a heading. Tables have headers and accessible names. Include targets in repeated control names, for example **Move lake.jpg up**. Icons, color and position are never the sole carriers of meaning.

Body type starts at `1rem` with 1.45–1.6 line height; section headings at `1.375rem`; metadata at `0.875rem`. Respect browser zoom and local font scale. Minimum target size is 24 × 24 CSS px; prefer 32 px desktop controls and 44 px touch controls. Provide a visible focus outline at least 2 px thick, offset 2 px and at least 3:1 against adjacent colors. Use an opaque backing or dual outline over imagery. Keep focus clear of bevels, notches and sticky chrome.

Use polite live status for completed operations, alerts for actionable failure and `aria-busy` on the affected region. Suppress repetitive poll/progress announcements. Under `prefers-reduced-motion`, remove parallax, pulsing, shimmer and animated glass. Slideshow requires Start and provides Stop. Forced-colors mode retains system colors and outlines.

**Acceptance.** Complete the flows in §6 with keyboard and screen reader, zoom/reflow, increased text spacing, forced colors and reduced motion. Every normal text pair must reach 4.5:1. Static token results do not establish full rendered conformance. [WCAG 2.2](https://www.w3.org/TR/WCAG22/)

### 3.10 Restrained branding, packaging and byte budgets

| Placement | Approved asset and treatment |
|---|---|
| Persistent rail/header | Header: `logos/horizontal.webp` (mascot and wordmark) in Modern, Minimalistic and Futuristic; `logos/retro-horizontal.webp` in '90s Retro and Retro-Futuristic. While the rail shows the mascot, the header shows `logos/wordmark.webp`, the name alone, so that the mascot is there once. All three images are always in the DOM and the stylesheets show one, so every skin has the same image list. Collapsed rail and phones show the mascot head, `favicons/favicon-192.png`. Rail: `mascot/rail-mascot.webp`, made from `mascot/bust-transparent.png`; Modern and Futuristic show it, the other skins hide it. No skin shows a tagline in the header. |
| Home banner | `01-onboarding-welcome` from `in-app-illustrations/cutouts/`, on a background that each skin draws in `styles/home.css`. Minimalistic shows words only. |
| Every illustration in the application | A cutout with a transparent background. Never place a picture with a scene of its own on a page: it reads as a dark square. |
| Auth/onboarding | `09-authentication-security.png`, `01-onboarding-welcome.png` from `in-app-illustrations/cutouts/`; optionally a mascot asset. Instructions and controls remain live HTML. |
| Splash/loading | Optional `logos/splash-1600x900.webp` is a 1280×720 derivative of `application/splash-1600x900.png` (≤120 KB). **“Checking session” is immediately visible HTML**, independent of all artwork. |
| Empty/no-results/connection error | `06-empty-state.png`, `07-no-results.png`, `08-connection-problem.png` respectively, beside live explanation and recovery action. |
| About | Show `logos/about-logo.webp`, the product name and *“No diggity. Just binaries.”* Use `logos/retro-horizontal.webp` for the horizontal logo when '90s Retro or Retro-Futuristic is active. The other three skins use `logos/horizontal.webp`. |
| Active workspace and viewer | Actual media, small non-mascot file type icons drawn as line icons in the color of the text (`FileTypeIcon`), semantic controls and the geometric brand mark. `icons/app-*.png`, other `mascot/*` art and elaborate illustrations are reserved for the placements above. Apart from the header logo and rail mascot, they never appear in results, job rows or viewer chrome. |

The brand palette contains orange `#FF8A00`, gold `#FFC600`, deep navy `#0B1235`, charcoal `#2C2F3A`, white `#FFFFFF`, teal `#00D6C6`, purple `#B833FF` and pink `#FF19A9`. Use these for identity and decorative trim. Functional text uses §4’s verified pairs. Treat screen examples as visual references. Their headings, avatars, telemetry and sample media are illustrative.

**Phase 2 packaging contract**

- The runtime asset mapping table covers all 16 files in `frontend/public/branding/`. Each row records the source master, runtime path, dimensions, encoded byte size, byte budget, SHA-256 and approved placement. All 16 files are within their byte budgets. [Runtime asset mapping table](../assets/branding/runtime-manifest.csv)
- Commit the source masters and documentation under `docs/assets/branding/` **and** the runtime web derivatives under `frontend/public/branding/` to Git. Preserve a source-to-derivative mapping with filename, dimensions and encoded byte size. Ship only approved runtime derivatives. Reference boards, example screens and native-resolution masters stay in the design source tree.
- Vite’s standard `public/` build step copies `frontend/public/branding/` to **`frontend/dist/branding/`**, served as `/branding/…`. The installed Docker/desktop static distribution consumes this `dist` output. Runtime pages must work without the documentation directory or build-time filesystem access. [Vite public directory](https://vite.dev/guide/assets.html#the-public-directory)
- **Hard per-file budgets**, using decimal KB and the encoded file on disk: **120,000 bytes** per illustration or splash derivative; **30,000 bytes** per logo, mark, favicon or file type icon. Apply the cap to each shipped variant. Use downscaled, compact PNG or WebP exports at appropriate display sizes. Do not ship a full-size fallback that exceeds the cap.
- The source splash is **1,627,365 bytes**, `wordmark-compact.png` **66,455 bytes** and `pixel-mark.png` **2,549 bytes** at this baseline. The splash and compact wordmark therefore require smaller runtime exports if used. Byte budgets concern bundled UI art; user media travels through the authenticated media routes.
- Load only the state’s artwork. Do not preload all skins or state illustrations. Give optional artwork dimensions, a decorative empty `alt` where adjacent text carries its meaning and a usable layout on load failure. A slow splash cannot postpone a ready workspace.
- Extend `crates/server/src/static_ui.rs` in Phase 2 with `.webp` → `image/webp`, `.jpg` → `image/jpeg` and `.woff2` → `font/woff2` alongside existing `.png`, `.ico` and `.svg` support. Keep the strict CSP, static path checks and `no-store` behavior. Font MIME support does not require shipping a font.

**Acceptance.** Build from a clean checkout; compare committed runtime bytes with `dist/branding/`, enforce each size cap and GET/HEAD each newly supported extension from the installed static server. Verify headers and absence of off-origin requests. Delay the JavaScript entry, stall the splash image, then fail it: initial HTML still says “Checking session,” authentication proceeds when its module is available and focus reaches the gate/workspace. Audit all persistent-shell image sources in every skin for the approved geometric mark.

### 3.11 Shared layout patterns

`frontend/src/styles/patterns.css` holds the layout rules that every section shares. Use these classes before adding a rule for one screen.

| Pattern | Class | Rule |
|---|---|---|
| Form | `.form-grid`, `.field`, `.field-wide` | Labels sit above fields. Two columns when there is room, one on a phone. Help sits under its field. |
| Toolbar of fields | `.field-row`, `.check-row` | Controls align on their bottom edge. A checkbox stays beside its label. |
| Actions | `.form-actions`, `.row-actions` | One primary action for each area. While a confirmation is open, it replaces the other actions. |
| Confirmation | `.confirm-box` | Red when the action deletes something, amber when it only takes long or uses space. |
| List | `.member-list`, `.inventory-row` | Rows divided by one line, not a card for each item. |
| Settings, one per line | `.setting-rows`, `.setting-row` | The name and what it does on the left, its control on the right. Below 14rem of room the control moves under the text. |
| Your groups | `.group-main`, `GroupRow`, `ReachMeter` | The first line has the name, with its accounts right of it. Below it the files by type stand on the left at every width, and state, bars, numbers, time left and buttons on the right, in columns that line up from row to row. No part ever changes sides. When space gets short, all rows change together, in this order: the bars shrink, the files take two lines, the bars go and the percentages stay, and the buttons keep only their icons. A bar with nothing to show keeps its place as an empty one, and “+14” has a line of its own below the total, so nothing moves when a crawl starts or ends. The time left is measured for each account from its own crawl (`crawlLeft.ts`): “~” is an estimate, “<” says that a limit may end it sooner, and “Measuring…” stands there until 10 seconds are known. Stop is a square. Two lines stand only for a pause that goes on by itself or in the queue. A state or a time is a tag of an icon and two or three words, with the whole sentence as a tooltip and for screen readers. Two bars never stand for each other: **Newsgroup** is how much of all its headers was read, and **This crawl** is the work of this moment. Two accounts number the same posts in their own ways, so their headers are never added up: the row shows the account that has read the most, and the tooltip shows each. Files by type are an icon and a number, five on one line, or three and two where the line is short. **View** chooses Compact (one line, icon buttons, only news when narrow), Standard or Detailed. Detailed is the Standard row with exact file counts, and below it a block (`Facts`, `.fact-block`) with a line for each account (share, headers read and in all, oldest post, last crawl, speed, end) and one for the newsgroup (files in all, new files, refreshes, limits, end of this crawl), in the same columns in every row. An open row and its panel share one frame. |
| Name of a newsgroup | `GroupName`, `ValueName`, `groupNames.ts` | On one line. When space is short its first parts lose their ends, one after the other: `a.b.pictures.trains`. Names that would then look the same keep as many letters as it takes. The full name is in the tooltip, for screen readers, a search in the page and a copy. |
| Tooltip | `title` with `tip()`, `Tooltips` | Write a `title`. `Tooltips` draws every one of them in the style of the skin, for the pointer and for the keyboard. The first line says what it is, then come labels with their values. A tooltip that only repeats what can be read in full is not shown. Nothing that a reader must know stands only in a tooltip. |
| Progress | `ProgressBar`, `progressOf` | One bar for all work. Only `active` moves, by a light that is a transform, and only while it is on the screen. Waiting is paler, paused has stripes, stopped has an end mark, stalled is dotted, failed is red. With reduced motion nothing moves. |
| Jobs | `JobList`, `.job-row` | Crawls and set rebuilds in Groups. |
| Download queue | `DownloadQueue`, `.download-row` | The figures and controls of the queue, and its rows in the order in which they are downloaded. |
| Jobs screen | `JobsView`, `.work-list` | Long lists that are being made, wait or have ended, and the other long work of the app, in rows like those of the downloads. **Open** shows the list on its page as it was asked for. Downloads stay in Queue and crawls in Groups. |
| Scrambled files | `ContentChecksPanel`, `ContentChecksSettings` in `ContentChecks.tsx` | On Jobs: one line that says what the checks do or what they wait for, a bar of checked files, what was found, today's share of the daily limit, how long the rest takes at that limit, and the last finds with the name they were posted with. The switch, the limit and larger files are in Settings → Automation. **Find out what this is** in the menu of a file or a selection checks it at once. File details show the posted name and where the new one comes from. |
| How far a list is | `ListJobNote`, `JobProgress` in `listJobs.tsx` | Above a list that is still being made: percent, files read and the time left, or the name of the list that it waits for, with **Make this one now** and **Cancel**. A percentage shows only when the number of files is known before they are read, which is the case without a filter. Otherwise the files read so far stand alone. The time left comes from the speed so far, after two seconds. It never reaches 100% before the list is there. |
| Values | `.fact-table`, `.stat-grid` | Label and value in aligned columns with tabular numerals. |
| Menu bar | `.page-bar`, `.query-controls` | Title, tabs and filters of a results page stay while `main` scrolls. `--page-bar-height` on `main` is their height, for anything that sticks below them. |
| Icon menus | `IconMenu`, `MenuChoices` | The same controls in the bar at the very top, while the menu bar is collapsed. A new control is written once in `QueryControls` and placed in both. |
| Adjustable size | `ResizeHandle`, `useStored` | A bar that is dragged or moved with the arrow keys. A double click restores the automatic size. The size is remembered in the browser. |
| Heading of a group | `.group-heading` | A button that opens and closes the group, its name, the count of the whole group, and a menu. A group inside another one is indented. The count never means only the files on the page. |
| Drop-down on a pill | `PillSelect` | A `<select>` that looks like a filter pill. The real `<select>` lies invisibly over the whole button, so each point of it opens the list. Never wrap a `<select>` in a `<label>` that also holds an icon or text: in some browser versions only the arrow then opens it. |
| Order of the groups | `GroupSort` | “Sort groups” orders the groups, for all levels or one by one. “Sort files” orders the files inside them. The two never share a control, and “Sort groups” shows only when the list has groups. Both menus set the name, the attribute and the direction in columns that line up from row to row. |
| Hide, block or delete a group | `CategoryActions`, `CategoryDialogs.tsx` | The same three buttons on each branch of the threaded view and each row of Counts. Block and Delete share one dialog. Boxes that delete from disk start unticked, and the button works before the files are counted: the question then says so. **Count in the background** closes the dialog and goes on counting; it opens again from the row above the footer. App hosts the dialogs (`CategoryQuestionProvider`), so they work on every page. |
| Long work beside the page | `Tray`, `TrayRow`, `useBackgroundWork` in `backgroundWork.tsx` | Rows between the page and the footer, on every page. Each names the work and shows its progress, with **Stop** where stopping is safe and **Dismiss** at the end. Work that takes longer than two seconds moves there by itself, and the page stays usable. A stop keeps what is already done. |
| Selecting a group | `MarkBox`, `groupSelection.tsx` | A checkbox on the heading of a group and on each branch of the threaded view. It is full, partly full or empty, and it acts on every file of the group, also those not loaded yet. |
| Pictures in the list | `listThumbnails.tsx`, `.row-picture` | View options offers None, Small, Medium and Large for photos and videos. None is the default, and the browser remembers the choice. The picture sets the height of the row, so a long name wraps beside it. |
| Text filter | `TextFilters.tsx`, `.chip-pair` | A text box that grows with its text, with the syntax in a tip beside it. A mistake is explained under the box and nothing is sent. The words of a chip open the filter for a change, its cross removes it. |
| Speed | `SpeedLine`, `useCrawlSpeed` | A small line of the last two minutes beside the speed in words, which is always the last point of the line. It starts at zero, and its color is `--crawl-color`. A point comes every 2 seconds and is smoothed over 8, because headers are stored in large pieces. The top of the scale is a round number that rises at once and falls late. A real pause shows as zero. |
| Counts that take long | `NEWEST_ONLY`, `filesInGroup` | A grouped list, the threaded view and Counts show the newest files at once while the rest is counted. Such a count has a plus, as in “1,204+ files”, and one muted line above the list says why. A complete count is never replaced by one with a plus. |
| Crawls on the home screen | `CrawlPanel` | While crawls run: headers read, speed, time left, new files by type, and a row for each of up to five newsgroups. Always: what the crawls that ended in the last 24 hours brought. The speed comes from `CrawlSpeedContext`, which the top bar measures, so it does not start again when the page opens. |
| Counts with icons | `FindCounts`, `CrawlFinds` | An icon, the number, its words in a tooltip and for screen readers. The icons are those of the file types. |
| Lists of any length | `LongList`, `threadRows.ts` | Only the rows near the screen are drawn, and empty space stands for the others. The threaded view is one flat list of rows that name their level, not elements inside each other. With an unlimited page the rows that are not read yet already have their place, and they are read when they come within four screens. A smaller page has a “Load more” button. |
| Something is being read | `Skeleton`, `.skeleton-row` | Grey lines in the place of the rows, They appear after 150 ms, so that quick answers do not blink. Their label is for screen readers. |
| Something is still being read or counted | `Working`, `WorkingBar`, `useSince` | A ring, a few words and, after 3 seconds, the time so far, plus a line that moves along the top edge of the results. It stays until every row and count is final, in every view. The words say what happens: “Searching for “x”…”, “Grouping the files…”, “Still grouping all files. …”, “Counting all matches…”. |
| Sender filter | `SenderFilter` | Finds any part of a name or address and names the senders that fit while it is typed. Enter finds all of them, a click on a name finds only that sender. |
| Rule builder | `RuleBuilder`, `RuleFlow.tsx`, `ruleModel.ts` | A rule is three numbered steps on a line: **When** a file fits, **Then**, **Except**. The first holds parts, such as “Sender is …”, in groups of All, Any or None, and the word between two parts changes the group from “and” to “or”. Parts come from the side by drag or click, or by typing “jpg”, “500 MB” or a sender. Below stand the rule as a sentence and the number of files that fit now. Every rule opens here, and one that is only opened and saved stays the same in the catalog. Other pages start it with `useBuildRule`. |
| Moving things by hand | `useRuleDrag` | Pointer events, so that it works with a finger too. A finger drags by the handle, the mouse by any empty spot. A line shows where the part will land, and nothing else moves until then. The same always works with the arrow keys on the handle and with the “…” menu, the focus stays with what was moved, and Ctrl+Z takes it back. |
| Field with suggestions | `SuggestField` in `suggestions.tsx` | Names what fits while it is typed. The arrow keys choose, Enter takes, and without a choice Enter keeps the text as it was typed. |
| Preview | `PreviewFrame`, `FilePreview`, `FileStage`, `PanePhoto` | The picture at the top of the preview pane, shown whole. Its height is shared by files and sets. |

Rules that apply to every screen:

- **Words.** Use sentence case, plain words and the name of the thing. Say “Download · harbour-02.jpg”, not “Job #14”. Technical values such as identifiers, digests and SQLite sizes go behind a “Technical details” line.
- **Status.** Show a status only when it is news: incomplete, queued, downloaded, failed. Do not mark each normal file as complete. The same goes for work: `JobState` writes “Completed” as plain muted text, and only the other states get a badge.
- **Counts.** A colored badge means that something needs attention. A plain number is only a count. From 10,000 on the counts of a row are short, such as 812.4K, with the exact number as a hint and in the detailed view. A zero among several counts is a dash. Numbers in a table end at the right, under a heading that does too (`numeric`).
- **Sizes.** A size that is worked out from the posts starts with “~” until the file's own size is known.
- **Waiting for a new list.** After a change of filter the old list stays in its place, faded and out of reach, for at most 300 ms. Then skeleton rows take over. The list of one newsgroup never stands in for that of another. A list that was read before comes back at once.
- **Numbers that are not final.** Never show 0, “No matching results” or the size of the whole newsgroup while a search is still running (`pending`). Show “…”, or the count so far with a plus. Without a search or filter, “~” or “about” marks a count that hidden and cross-posted files can change.
- **A list that changes while it is read.** During a crawl nothing moves under the reader. Counts change in place, new groups wait at the end, and the list takes on its new order when the reader is at the top. Never build a list anew because the catalog has grown or a rule has changed: read it again in place.
- **Slow choices.** A checkbox shows the choice at once, also while the server still names the files of the group. Only what acts on the selection waits.
- **Leaving a list.** A long list goes on as a job when its page is left, also on another screen. That goes for a long branch of the threaded view as well, and its note says which branch it is. The time beside “Still grouping…” is that of the job (`useJobSince`), so it goes on too. What happens to it when the next one is opened is the user's choice: finish it first, go on with it afterwards, or cancel it. The first request for a list that the user opens says `opens: true`, and every one that only asks again says `opens: false`, so that a page in the background changes no order and brings no cancelled list back. Everything else that is read for a page, such as a short branch or a preview, ends with it: each request passes an `AbortSignal`, which is aborted when another one replaces it or its part of the page goes. The server then stops the query, too (`catalog/asker.rs`). An `<img>` that can take long gets `ref={stopWhenGone}`, because a browser goes on loading a picture that was taken off the page.
- **Size of a target.** Everything that can be clicked is at least 24 px high and wide. A checkbox is drawn at 18 px and answers in 29 px.
- **Names beside icons.** The view buttons and the buttons of the viewer show their names where there is room (`wide-label`), and are icons with a tip elsewhere. The name of an opened group goes first.
- **The footer.** Its status line says what just happened, for 12 seconds. “Recent activity” keeps it. When the last download ends, the line says how many worked and how many failed.
- **A pane beside a list.** When it opens or closes, `KeepPlace` holds the result in use at its height on the screen, although the number of columns changes.
- **Words for taking something away.** Each has one meaning in the whole app, and “Discard” is not used:
  - **Delete** erases for good: a file on disk, a backup, a rule, a saved search. The button or its question says what is erased.
  - **Remove** takes one thing out of something that stays: a file out of the catalog or a set, a filter out of a search. Files on disk stay, unless the question offers to delete them.
  - **Clear** empties a list or the filters. Where files are near, the text says that they stay.
  - **Deselect** and **Deselect all** are for ticked items.
  - **Undo changes** goes back to what was saved.
  - **Cancel** stops work that is not finished, or leaves a dialog without a change.
  - **Dismiss** closes a message.
- **Same number, same form.** Rows, tabs and bars write counts with `shortCount`: exact below 10,000, then short with one decimal. The large figures on Home, the wide top bar and the Detailed view of the groups are exact on purpose.
- **Quick answers.** A press shows something within 100 ms, also during a crawl. A view with many rows draws its page and buttons first (`useDeferredValue` in `BrowseView` and in the preview pane) and the rows after that. Do not put `backdrop-filter` on anything that repeats. A double click on a button that opens something counts as one (`useSingleOpening`).
- **Short, wide windows.** At 1280 px and wider and up to 900 px high, such as Windows at 150%, the bars are lower, pages leave out their subtitle, and the tabs of a page stand on the line of its title. The filters of the groups take one line, and there the button for the order is an icon.
- **Buttons.** One filled button for each area. Refresh is an icon button. An action that deletes is quiet until its confirmation opens.
- **Disabled buttons.** A button that is off says why: `disabled={!name} {...off(!name && "Enter a name first")}`. `off()` takes the first reason that applies. The tooltip shows it below the title, and screen readers read it as the description. `ConfirmButton`, `MarkBox` and menu entries take the same text as `why`. For work in progress the text is `BUSY`.
- **Help texts.** One short sentence stands on the page. What is only good to know goes into a `Hint`, the (i) button beside a title: a tooltip for the pointer, a small panel on a press. Warnings, costs and anything that deletes are never in a `Hint`. What always stays when old posts are removed is a list of tags (`Kept`).
- **Dialogs.** Every dialog is a `Modal`. A click beside it closes it, like Escape. When text was typed into it, it stays and puts the focus on that text; `keepTyped={false}` is for text that is worth nothing, such as a search.
- **Long pages.** `JumpButtons` shows arrows to the top and bottom at the lower right. Keep that corner free. They move above the bar of selected files when it is wide. Results return to the same place after a visit to another page, and a new list starts at its top.
- **Drop-downs.** Fields and filter pills share one arrow, height and corner. A menu closes with Escape and gives the focus back to its button.
- **Views.** Each file type has its own view, held by `components/views.ts`: archives and NZB files start as a list, the other types as a grid. A view chosen while browsing becomes the default of that type. A saved search opens in the view it was saved with and changes no default. Settings → Browsing shows all of them.
- **Width.** Test at 320, 390, 768, 1440 and 2250 px. Tabs and filters scroll sideways on one line below 768 px, and the page itself never does. In a wider window beside a wide preview pane the filters wrap, and the menu bar first drops icons, words and counts. Test the pane at 480, 663 and 900 px in a 1500 px window.

### 3.12 Right-click menus and clicks

The browser's own context menu never opens. `ContextMenuHost` in `components/contextMenu.tsx` listens on the document and picks the menu: the one of the element, else cut, copy and paste in a text field, else the actions of the row, else those of the place that was clicked.

| To do this | Use |
|---|---|
| Give an element its own menu | `onContextMenu={event => openMenu(event, () => entries, label)}` |
| Add an entry for a file or a set | `fileEntries` or `setEntries` in `components/itemMenus.tsx` |
| Add an entry for several selected results | `selectionEntries` in `components/selectionMenu.ts` |
| Add entries for a whole screen | `usePageMenu(target => entries)`. Return only what fits `target`. |
| Offer a part of a list on its own page | `openEntries` or `openChoices` in `components/openedPart.ts` |
| Change the menus of the top bar, navigation, bottom bar or an empty page | `shellEntries` in `components/placeMenus.ts` |
| Give a list row a menu | Nothing. `rowEntries` offers the row's own buttons. `data-menu-label` gives a button another name in the menu. |

- **One place, one menu.** A menu holds only what fits the thing under the pointer. Refresh belongs to the page, “Refresh providers” to the provider status, and “Reload BinDiggity” to the logo. A row or a file never carries entries for the page.
- **Copying a name.** Copy the name alone, never the number of files beside it.
- **Order.** Open, download, filter, hide and block, organize, copy, delete. The entry that removes something comes last, in red.
- **Never the only way.** Each entry is also reachable without a menu, or through the visible “More actions” button.
- **Facts.** “Show only”, “Leave out”, “Hide” and “Block” name what they act on: sender, subject, file type, newsgroup or date.
- **Confirmation.** Blocking and deleting ask first and carry “…”. Hiding does not ask. Hiding and blocking offer Undo.
- **Keyboard.** Arrows, Home, End, the first letters of an entry, Enter and Escape work. Escape closes one level and gives the focus back.
- **Closing.** A menu also closes when the page changes, or when anything outside it gets the focus, such as a dialog.
- **Refresh.** The button, the `r` key and the menu call every reader that is shown. `useLiveRefresh` and `useResource` take part by themselves, and anything else calls `useRefreshable` from `components/viewRefresh.ts`. The list keeps its place. Settings have no Refresh, because it could replace what is being typed.
- **Clicks.** Settings → Browsing sets what a click and a double-click do on files and on sets. `components/clickActions.ts` holds the choices. Read them there, and do not fix an action to a click in a view.

### 3.13 A part of a list on its own page

“Open in grid view” and “Open in gallery view” show the files of a group, a branch, a set or a sender on a page of their own. Pictures need the whole width, so this is a page and neither a dialog nor the preview pane. `components/openedPart.ts` makes the query, and `App.tsx` opens and leaves the page.

- **Way back.** Back, `Escape` and the browser's Back button return to the list with its view, place, selection, open groups and focus. A choice of view on the page changes no default.
- **Head.** Back, previous and next group, the path, then the name. The buttons stand before the name, so that they stay under the pointer. Places in the path that can be opened are links.
- **Beside it.** Previous and next lead to the groups beside it that the list has read. View, order and grouping stay.
- **Counts.** The left bar keeps the counts of the whole list. The page of one sender does not repeat the sender on its cards or among its filters.
- **Filters.** Filters of the list still apply and show as chips. What makes up the page is its name and no chip, and “Clear all” keeps it.
- **Deeper.** A part can be opened from the page of another one. The path then names both.
- **Files.** A file belongs to several parts, so its entries name each one: its group, sender, subject, type and day.

## 4. Five-skin system and palette validation

### 4.1 Skin identity

| ID / name | References | Component treatment |
|---|---|---|
| `modern` · **Modern** · default | The owner's December 2026 reference screenshot; `BinDiggity Photo Library Browse-4.png`, `BinDiggity Mountain Lakes Browser-1.png` | Navy header. The rail is light in light colors and deep navy in dark ones, where the canvas has a rounded corner. Orange accent with a subtle vertical gradient on fills, bold italic page titles, 10 px controls, 16 px cards with soft shadows, pill filters, set mosaics and a floating inspector card. |
| `retro-90s` · **'90s Retro** | `screen-examples/01–06` (neon arcade boards) | Synthwave banner header: retro logo, wireframe mountains and a grid floor along the whole bar however wide it is, a CSS-drawn sun in the gap beside the status widgets, and a cyan→purple→pink→gold neon rule. The header is deep navy in dark colors. In light colors it is white to lavender with the same scene in pale lines, and the rail and the footer are light, too. Framed neon rail with a cyan active pill, pink counts, gradient group separators and decorative zigzag/triangle art in place of the mascot. 2 px neon-rimmed panels (14 px corners) with glow, chunky italic headings with a pink “/////” stripe, solid neon state pills with dark text, cyan→pink progress and footer stripes. Light has a lavender canvas and rail with magenta accent. The home banner is a sunset over a neon grid. The header compacts to 76 px below 1100 px wide or 760 px tall, and 60 px on phones. |
| `minimalistic` · **Minimalistic** | Things 3, Notion, Swiss editorial grids | Editorial: chrome takes the palette's own background, serif page and panel titles, a hairline under the page header, panels reduced to a top rule, borderless result cards, underlined active tab and a flat inspector. The rail marks the active item with a 3 px accent rule. No mascot, shadows or gradients. |
| `retro-futuristic` · **Retro-Futuristic** | Teenage Engineering, cassette futurism, `BinDiggity Neon Media Dashboard-3.png` | Instrument panel: charcoal header, rail and footer in dark colors, cream ones in light colors, with a segmented amber header rule and one diagonal band of cassette stripes that is tied to the window (`--cassette`) and runs on through the top bar, the banner on Home and the bottom bar, also while the page scrolls. Words and controls cover it. The status widgets stand beside the search field and the footer’s switches at its end, so that the band has room. Retro logo, uppercase letter-spaced rail with an amber active key and orange LED, 3 px corners, 2 px outlines with a corner notch, and panel titles as clipped tab labels. Mono type for telemetry (counts, pills, footer readouts); regular UI type for prose. Segmented progress bars. |
| `futuristic` · **Futuristic** | Arc and spatial glass interfaces | Deep-space header with aurora and a starfield (a pale glow in light colors), floating glass rail (light glass in light colors) with a glowing mascot and pill items, lilac→cyan active gradient, 12 px controls, 18 px panels with gradient rims and `backdrop-filter: blur(12px)`, a gradient underline under page titles and a floating inspector. Text sits on opaque semantic backings; solid fallbacks apply for unavailable blur, reduced transparency and forced colors. |

In a light palette the rail takes `--surface` and `--text` of that palette in every skin (`skins.css`, “The left bar in light colors”). A new rule for the rail uses the `--chrome-*` tokens, or it needs a light version there. The footer does the same with the `--footer-*` tokens.

The top bar is light in light colors too, in every skin, and has the `--chrome-*` tokens of the palette there. Its sun, mountains, stripes and glow have a light version in `skins.css`. The logos of the dark bar have a white edge that would be lost or look torn on a light ground, so each one has a second file without it (`*-light.webp`). `LOGOS` in `AppShell.tsx` picks the file by the scheme of the palette, not by the skin. A new skin needs both. The dark sign-in page follows the default of a fresh install. No other part of the frame may differ from the chosen colors.

Each skin remains identifiable by geometry with the same curated palette selected. All skins retain the same control names, hit areas, alignment relationships and behavior.

### 4.2 Preferences and migration

- **Palette choices per skin:** `skin-light`, `skin-dark`, 15 named Light themes and 15 named Dark themes. Preserve all curated labels, swatches, grouping and IDs.
- **First run:** `modern`, system-matched skin palette, comfortable density, 100% scale, file type icons on, item counts on. If scheme is unavailable, use `skin-dark`. Explicit user choices take precedence.
- **Migration:** honor valid `schmoozenet.theme` and `schmoozenet.density`, including `slate-dark`. Fall back independently for invalid preferences. Private/unavailable local storage still allows in-session changes.
- **Density:** `compact`, `comfortable`, `spacious`, preserving `--density-pad` values `0.2rem`, `0.35rem`, `0.6rem`. Use 4, 8, 12, 16, 24 and 32 px surrounding spacing. Target size and text fit take precedence.
- **Font scale:** exactly **90%, 100%, 112%, 125%**. **Show file type icons** controls optional icons while keeping type labels. **Show item counts** controls passive badges; selection size, destructive quantities and requested diagnostic values remain available.
- Apply preferences in `main.tsx` before React first renders and thereafter via the same root resolver. Skin or palette changes preserve query, dialogs, selection, focus and drafts. Resource profiles and automation remain server-backed.

### 4.3 Exact skin-relative tokens

All values are opaque sRGB. `border` is the normal separator. An essential input boundary uses a stronger tested foreground where needed.

| Skin / palette | `bg` | `surface` | `surfaceAlt` | `border` | `text` | `muted` |
|---|---|---|---|---|---|---|
| modern / light | `#F2F3F8` | `#FFFFFF` | `#F0F1F6` | `#858A9C` | `#161B30` | `#535A6E` |
| modern / dark | `#0E1222` | `#171C30` | `#20263D` | `#6F7690` | `#F3F4FA` | `#B4B9CC` |
| retro-90s / light | `#F3EEFF` | `#FFFFFF` | `#ECE4FF` | `#7F74B0` | `#1B1240` | `#4E4478` |
| retro-90s / dark | `#0A0B26` | `#121442` | `#1B1E55` | `#7C82D6` | `#F5F6FF` | `#BEC2F0` |
| minimalistic / light | `#FAFAF8` | `#FFFFFF` | `#F0F0EC` | `#777771` | `#20201D` | `#53534D` |
| minimalistic / dark | `#151514` | `#1E1E1C` | `#292926` | `#83837B` | `#F4F4EF` | `#BABAB1` |
| retro-futuristic / light | `#E8E6D9` | `#F6F3E5` | `#E2DFC9` | `#69766E` | `#202B27` | `#465A50` |
| retro-futuristic / dark | `#101917` | `#192420` | `#25332D` | `#748B7F` | `#E7F3DF` | `#B0C6B9` |
| futuristic / light | `#F2F4FF` | `#FBFCFF` | `#E8EDFC` | `#757D99` | `#202541` | `#505A79` |
| futuristic / dark | `#101126` | `#1B2039` | `#292E4B` | `#8590AE` | `#F3F2FF` | `#C2C8E9` |

| Skin / palette | `accent` | `accentText` | `danger` | `success` | `warning` |
|---|---|---|---|---|---|
| modern / light | `#BA5A10` | `#FFFFFF` | `#B42318` | `#17703E` | `#7F4E00` |
| modern / dark | `#FF9A3D` | `#1A1206` | `#FF8F8F` | `#6FDB9C` | `#FFC46B` |
| retro-90s / light | `#A3107A` | `#FFFFFF` | `#B0143C` | `#13703C` | `#7A4D00` |
| retro-90s / dark | `#22E4FF` | `#05121C` | `#FF7AA2` | `#5CFFA0` | `#FFD23F` |
| minimalistic / light | `#30302D` | `#FFFFFF` | `#992F32` | `#35603F` | `#705119` |
| minimalistic / dark | `#DDDDD6` | `#20201D` | `#F39EA1` | `#AACCAF` | `#E4C787` |
| retro-futuristic / light | `#005C58` | `#FFFFFF` | `#992E20` | `#225D38` | `#714500` |
| retro-futuristic / dark | `#F5BE5A` | `#211B0E` | `#FF9A80` | `#78E0B4` | `#F8CA70` |
| futuristic / light | `#4F459D` | `#FFFFFF` | `#A02A49` | `#176250` | `#795019` |
| futuristic / dark | `#B2ADFF` | `#19162F` | `#FF96B0` | `#84DECA` | `#F8CA87` |

**Curated fallback rule.** Keep the existing nine theme tokens. Resolve missing `success`/`warning` by the **curated theme’s scheme**, regardless of skin. Light uses `#17653C` / `#794900`; Dark uses `#81DCAA` / `#FFC573`. Use status colors as text on opaque `surface`, with a state label.

### 4.4 Contrast evidence

Linearize each sRGB channel, compute luminance `0.2126R + 0.7152G + 0.0722B`, then calculate `(lighter + 0.05) / (darker + 0.05)`. Compare unrounded ratios against 4.5. Displayed numbers are rounded to two decimals and denote ratios to 1. **Alt** is `surfaceAlt`; **label/accent** is `accentText` on `accent`. [WCAG contrast definition](https://www.w3.org/TR/WCAG22/#dfn-contrast-ratio)

| Palette | text/bg | text/surface | text/alt | muted/bg | muted/surface | label/accent | danger/surface |
|---|---:|---:|---:|---:|---:|---:|---:|
| modern light | 15.36 | 17.02 | 15.09 | 6.20 | 6.87 | 4.61 | 6.57 |
| modern dark | 16.96 | 15.36 | 13.61 | 9.53 | 8.63 | 8.77 | 7.69 |
| retro-90s light | 15.31 | 17.40 | 14.17 | 7.63 | 8.67 | 7.21 | 6.97 |
| retro-90s dark | 17.92 | 16.20 | 14.31 | 11.17 | 10.10 | 12.26 | 7.10 |
| minimalistic light | 15.63 | 16.33 | 14.30 | 7.41 | 7.74 | 13.24 | 7.48 |
| minimalistic dark | 16.56 | 15.13 | 13.22 | 9.35 | 8.54 | 11.97 | 8.12 |
| retro-futuristic light | 11.66 | 13.14 | 10.88 | 5.90 | 6.65 | 7.86 | 6.82 |
| retro-futuristic dark | 15.58 | 13.91 | 11.50 | 9.91 | 8.84 | 10.10 | 7.75 |
| futuristic light | 13.66 | 14.60 | 12.80 | 6.22 | 6.65 | 7.86 | 7.01 |
| futuristic dark | 16.77 | 14.44 | 11.95 | 11.27 | 9.70 | 8.62 | 7.80 |
| **Lowest across 30 curated themes** | **12.25** | **10.61** | **9.23** | **6.40** | **6.58** | **6.09** | **5.75** |

**PRD-011 catalog.** Each number below is that theme’s lowest result across the seven required pairs.

| Curated light ID | Minimum | Curated dark ID | Minimum |
|---|---:|---|---:|
| `paper-light` | 6.09 | `slate-dark` | 5.75 |
| `warm-ivory` | 6.11 | `midnight-ocean` | 7.12 |
| `mist-blue` | 6.40 | `forest-ink` | 7.08 |
| `sage-daylight` | 6.39 | `amber-dusk` | 7.39 |
| `rose-quartz` | 6.72 | `obsidian-copper` | 7.05 |
| `sand-dune` | 6.13 | `aubergine-night` | 7.73 |
| `lavender-mist` | 6.54 | `graphite-mono` | 6.95 |
| `arctic-white` | 6.10 | `deep-teal` | 7.13 |
| `citrus-morning` | 6.83 | `nord-frost` | 6.86 |
| `coral-reef` | 6.19 | `crimson-ember` | 8.40 |
| `ocean-breeze` | 6.25 | `solar-night` | 5.88 |
| `high-contrast-light` | 8.77 | `high-contrast-dark` | 7.36 |
| `cotton-candy` | 6.91 | `plum-velvet` | 7.96 |
| `sepia-manuscript` | 7.43 | `steel-indigo` | 7.52 |
| `meadow-green` | 6.58 | `moss-cavern` | 7.52 |

Success/surface and warning/surface minima across the ten skin palettes are **6.13** and **6.88**. Across the 30 curated themes with the prescribed fallbacks they are **6.45** and **6.91**. Rendered checks must additionally cover focus, hover, pressed, selected, disabled treatment, glass compositing and every additional text pairing actually used.

**Fixed chrome.** '90s Retro, Retro-Futuristic and Futuristic keep a dark header, rail and footer (`--chrome-*`, `--footer-*`, `--search-*`, `--rail-active-*` in `skins.css`) in both schemes. Measured pairs: chrome text/bg 17.92, 14.91 and 17.43; chrome muted on the lightest chrome surface (hover) 8.69, 7.41 and 9.60; rail active label 12.26 (`#05121C` on `#22E4FF`), 10.10 (`#211B0E` on `#F5BE5A`) and ≥8.89 across the Futuristic gradient; rail counts 6.20 (`#12002A` on `#FF2BD6`) and 4.96 (`#14181A` on `#E8572A`); '90s solid state pills ≥8.85 with `#05121C` text.

## 5. Screen-by-screen workflow and edge-case matrix

### 5.1 Browse, query and bulk selection

| Workflow | Interaction | Edge-case validation |
|---|---|---|
| Enter Browse | Preserve Photos, Files, Grid, followed groups, semantic version 1, the remembered page size (100 at first), date descending, unknown last. Include singletons, show known incomplete, hierarchy sender/extension/completeness, current evaluation time and timezone offset. | Loading, successful empty catalog, filtered no-results and request failure have separate states. Empty catalog offers Follow Group or Import NZB; no-results offers Clear filters/branch. |
| Search/filter | Apply literal `search_phrase` separately from `ast.member_selector`. Two boxes, “Contains” and “Does not contain”, look in filename, sender, extension or subject. `components/filterSyntax.ts` reads what is typed (AND, OR, NOT, brackets, quotation marks, `*`, `?`, `field:`) into a `MemberExpr` of `matches` leaves, and writes it back for the chip. Each box adds one part to the top-level `and`, so one filter stays one chip, and a click on the chip changes it. Advanced filters preserve `MemberExpr` leaves, AND/OR/NOT, numeric date/size bounds, unknown, not applicable and conflict. | Editing one control preserves unrelated stored `set_gate`, hierarchy and compound/sort settings. Validate before applying. Unsupported stored semantic versions show an error. |
| Page size | 25, 50, 100, 250, 500, 1,000, 2,500, 5,000 or Unlimited, in every view and grouping. The choice is remembered in the browser and on the server. Unlimited reads 400 at a time while the list is scrolled, and has a Load More button in place of the page buttons. | Lists over 120 rows draw only the rows near the screen (`LongList`), so row heights may differ but every item is one element, plus one for its heading. The focused row is always drawn. A saved view opens with its own size, except 25, which every view had before there was a choice. |
| New results | After each `catalog_updated` event the list reads its first loaded rows again (at most 5,000, one request, less than a tenth of the time) and adds what is new. Selection, focus, open preview and scroll position stay. | New rows that belong above the first visible row wait behind an "N new files" button at the top of the list until the reader returns to the top; the others appear at once. In groups made from the rows of a page, all new rows wait while the reader has scrolled. A change of hide or block rules starts the list anew. The tree and the category counts are updated in place. |
| Scope/sort | Followed groups, single group, all listed virtual-group IDs and set-scoped files. Sort by date, filename, size or sender, both directions and either null ordering. | Disable unavailable group scopes with an explanation. Query changes reset cursor and incompatible selection. Presentation changes preserve page, query and selection. |
| Hierarchy | Files shows returned keys, values and counts. A value emits `eq`, a null bucket `is_unknown`, passed separately as `branch`. Clear Branch resets pagination. | Sets has no returned hierarchy. Direct users to Files. A bucket filter never substitutes its count for file identities. |
| Presentations | Grid and Gallery favor photos. Details gives a comparison table. Threaded retains the existing ordered list. File actions include Preview, Download, Hide, Block, Protect, Bookmark. Set actions include Inspect, Browse Set Files and Bookmark. | Preserve actions across all presentations. Render actual photo thumbnails and metadata without synthesized thread ancestry or fictional set covers. |
| Page traversal | Previous uses client cursor history, Next the server’s `next_cursor`. Preserve AST, phrase and branch. Announce loaded count, total and revision. | On `409` with a **non-null cursor**, clear history and stale selection, reload page one exactly once with `cursor:null` and the same inputs. Announce **“Catalog updated. Reloaded page 1.”** Failed retry or first-page `409` offers manual Retry. A mutation conflict never triggers this paging behavior. |
| Select/freeze | Maintain distinct file, set and inspector split selections. Permit cross-page selection in the same snapshot. Show action, resolved count, manifest ID, full accessible digest and publication metadata. | Same numeric-looking file/set IDs remain different typed objects. A frozen manifest retains its own identity. Escape-clearing a multi-selection offers scoped Undo as specified in §3.5. |
| Download Matching / Entire Set | For individual files freeze explicit file IDs. For selected sets, resolve actual eligible members. Matching requires server-evaluated Files results preserving the original constraints, intersected with eligible member IDs, including all relevant pages. Deduplicate before confirmation. | A count or set ID never enters `file_ids`. On revision change discard partial resolution. If original matching constraints cannot be reproduced, offer Browse Set Files and explicit file selection. |
| Other manifest kinds | Retain existing picker intents `download_matching`, `download_entire_set`, `export_nzb`, `delete_local_copy`. The union also declares `remove_from_set` and `delete_set_relationship`. Dedicated inspector operations own supported relationship edits. | Freeze records intent. Queue Manifest Downloads applies to download intent. NZB export uses explicit files. Deletion requires an actual copy ID and confirmation. No generic execute-relationship-manifest endpoint is available. |

### 5.2 Set Inspector, Media Viewer, slideshow and archives

| Workflow | Interaction | Edge-case validation |
|---|---|---|
| Inspect set | Fetch by set ID and content type. Show member `ordinal`, `membership_id`, label and View. Browse Set Files opens Files with a named set scope. | Distinguish no active item, successful zero eligible members and failed fetch. Retry the specific set and ignore late responses for a prior target. |
| Reorder/reject | Up/Down changes a draft, boundary moves disabled. Save Order sends the complete displayed eligible sequence of file IDs. Reject opens **Confirm Reject Member** / **Cancel**. | On changed membership reload before retry. Never invent missing IDs or promise to restore a rejected member. Refresh Browse and members after success. |
| Split/merge | Split chosen members with optional trimmed title, review, confirm and inspect returned new set. Merge at least two selected sets, default first selected as target, list all sources, review and confirm. | Confirm buttons are named **Confirm Split Set** and **Confirm Merge Sets**, each beside **Cancel**. Cancellation issues zero writes. Retain useful drafts on refusal. After merge retain only the returned target selection. |
| Locks/properties | Preserve Lock Membership and Lock Sequence. Existing Lock Sequence requests both membership and sequence locks; disclose both. Offer explicit release and field-specific metadata changes. | Set and member DTOs omit persisted lock booleans. Show commands and acknowledged outcomes without fabricating a current lock state. |
| Grouping | Synchronous refresh reports created/updated/removed/deferred; queued grouping posts `grouping_refresh` with `{content_type,block_cap:500}` and links to its job. | Queue acceptance means accepted work. Refresh Browse on observed success. Display failures/deferred work accurately. |
| Viewer | Labeled modal with Close, Previous, Next, position and file actions. Photos use image media URL, videos native controls, archives/unidentified metadata. Use inspector member order, loaded file sequence or a one-item fallback. | Clear per-file archive/error/confirmation state on change. Media failures offer Retry and metadata. Native media errors may hide HTTP status; recheck auth status before expiring a session. |
| Slideshow | Start explicitly, step every **4,000 ms**. End modes **Stop**, **Loop**, **Next Set**. Next Set loads the next set in the current loaded set results and starts at its first eligible member. Manual stepping stops autoplay. | Stop on unavailable next set, empty membership or load failure. Avoid overlapping requests. Closing the viewer, switching context or expiring cannot resurrect a stale slideshow. |
| Viewer actions | Download current file, Bookmark, Hide, Block, Protect and confirmed Remove from catalog. Close/reconcile affected media after policy or purge success. | Respect blocked/protected/unavailable results. For a bookmarked file with no loaded DTO use known label and ID, with unknown metadata. |
| Archive inspection | List recorded members first. On successful empty list invoke sandboxed inspect. Re-inspect directly calls inspect. Shared contextual/by-ID table displays path, format, uncompressed/packed bytes and encryption. | Failed listing remains a list error. Empty inspected archive reads **“No archive members recorded.”** Null sizes remain Unknown. Raw ID/time details are collapsible. No extraction/execution control. |
| Archive passwords | One row for each password: the value in the monospace token, its source in muted text, **Copy**, and **Remove** for stored ones. **Encrypted: Yes** in the member table leads to this block. | Passwords from subjects and text files say “not checked”. The app opens no archive, so it never calls a password right. The files of a set and the RAR, ZIP or 7z volumes that one sender posted under one name share their passwords. Without clipboard access the value is selected and the button says “Press Ctrl+C”. |

### 5.3 Newsgroups and Saved views

| Workflow | Interaction | Edge-case validation |
|---|---|---|
| Follow | Show real group name, ID and `followed`. Choose a non-disabled provider, validate a nonempty whitespace-free group name and send `followed:true`. | No active provider links to Settings → Providers. Retain form on failure. Listed groups are local catalog records. |
| State of a group | `groupCrawlState` joins all crawls of a group: Crawling, Waiting, Stopped, Paused or Problem, the progress of all providers together, and the new files by type. A failed crawl gives its provider, its reason and **Try again**, until a newer crawl from that provider works. | A group without news shows no badge, only a line that says when it refreshes. The provider of a crawl comes from the `epoch_id` of the group's sources; without one no name is shown. |
| Waiting and slow answers | An open panel says **Loading its settings…** until the schedule is there, and shows the error with **Retry** if it can't be read. The confirm button reads **Cancelling…** until the answer comes, and its question stays open when the job changes state. A group leaves every list as soon as its removal begins; the row above the footer shows the progress and **Stop**. A removal that was stopped or failed brings the group back with the reason. | Use every answer, however slow; only a change made on the page makes an earlier read too old. At most two reads of one resource run at once. |
| Crawl | From follow response, send `kind:"header_crawl"` and `{group_name,group_id,epoch_id}`. Link actual returned job. | `listGroups` has no endpoint or epoch. For later crawl, request provider context and obtain a confirmed epoch through the group flow. Never derive epoch from group ID. A failed enqueue retains retry context. |
| Browse a group | Set Browse scope to the selected decimal group ID, reset incompatible branch/cursor/selection, show its name in the toolbar. | No headers suggests Crawl now. Filtered no-results suggests clearing constraints. |
| Saved searches | Save trimmed name, current AST and presentation. On load validate JSON/version, merge compatible defaults, refresh evaluation time, reset page and apply presentation. Unknown presentation falls back to Grid. | Standalone phrase, branch and cursor are outside the saved AST. Disclose this when saving with transient inputs, and clear them on load. Invalid stored JSON remains listed with an error. Deletion is confirmed. |
| Bookmarks | Store file/set target, label and optional note. Jump to a set opens Files in set scope. Jump to a known file previews it; otherwise use the identity available in the bookmark. | Bookmark DTO lacks content type. Keep content choice visible for a set jump. Missing target can be removed from Bookmarks after confirmation. |
| Virtual scopes | Create named AST, open in current presentation, show new-since-reviewed count and last reviewed revision, mark reviewed explicitly. | Disable Mark Reviewed for zero new items. No delete-scope API. Searches, bookmarks and scopes have independent loading, empty and failure states. |

### 5.4 Transfers and refresh cadence

**Refresh contract.** On authenticated entry to Transfers, read `listJobs()` and `listDownloads()`. Provide **Refresh**. After job, download, import, attachment, cache or copy mutations, reconcile the returned DTO and reload the affected inventory immediately. Queue, Groups and footer counts share one job snapshot.

While the document is visible and authenticated, poll `listJobs()` **every 5 seconds** when Queue is visible or the last snapshot contains queued/running work. Refresh `listDownloads()` on the same cadence only while a download-related view is visible or active download work needs reconciliation. A completed grouping job invalidates the relevant Browse result. Outside Transfers with no queued/running jobs, stop interval polling; section entry, manual refresh and post-mutation reads still work. Pause polling when hidden or unauthenticated. On return to visibility, refresh once if relevant. Use one in-flight read per resource, ignore stale responses and back off failed polling to 15, then 30 seconds. A `401` stops polling immediately. Keep last successful numbers labeled stale on failure.

| Sub-view | Interaction | Edge-case validation |
|---|---|---|
| Queue, and Groups → All crawls | Queue shows `file_retrieve` and `file_download`. All crawls shows `header_crawl` and `grouping_refresh`, with the provider and what each crawl reads. Queue uses `DownloadQueue` and All crawls `JobList`: job ID, state, attempts, times, progress and errors. Queued/running allow Pause or Cancel; paused allows Resume or Cancel. | Queue lists cancelled downloads in a section of their own, apart from finished ones. A download without a known file name is named by its file or job number, never only “Download”. Succeeded/failed/cancelled are terminal in these controls. Respect `changed:false`. Preserve focus in a refreshed row. A background poll must not overwrite a newer mutation response. |
| Local copies | Managed path, file and copy IDs, bytes, verified time, hash and state. Copy deletion and metadata purge use different identities and named confirmations. | Distinguish multiple copies of one file. Server refusal remains visible. Refresh before claiming removal on ambiguous outcomes. |
| NZB intake | Choose several `.nzb` files, drop them anywhere in the window, or paste text. A drop shows an overlay on the canvas and opens this view. Each file is a row with its file count and size, and a Contents disclosure with segments, unknown sizes, overlaps and per-file facts. **Import** and **Import all** are explicit. An imported row links to the newsgroup that lists its files and says when it is not followed. A newsgroup is added to the catalog, unfollowed, when no named one is listed. | At most 20 files at once. Other file types and files already listed are named and skipped. Each file has its own request, so a bad one never blocks the rest. The list survives a visit to another section. Never infer missing byte sizes. Drops are refused while a dialog is open. |
| NZB export | Enable for explicit file IDs, return XML in labeled read-only field, show returned file count and offer **Save .nzb file** with `bindiggity-export.nzb`. From the bar of the selected files or the menu of a set, the export runs in a row between the page and the footer (`NzbExportTray`, in the same tray as other long work) with **Cancel**, on every page. It saves the file when it is ready, and asks first when parts are missing. The bar stays usable. | Set projections require resolved files. Exported XML is data. One export at a time: a new one replaces the last. |
| Supplemental NZB | In Job Details prefill ID. Manual path requires a valid decimal ID. Show the target and attach only on explicit action. | Report actual `added_segments`, including zero. Preserve input for correctable job/XML errors during the authenticated session. |
| Cache | Show payload and thumbnail counts, usage and separate budgets. Confirm Purge Cache, then use returned stats. | Preserve stale readings on failure. Do not conflate cached payload with a managed local copy. |

### 5.5 Rules & review

**Intentional bug fix.** The existing basic Rules panel offers literal Sender/Group target kinds and a predicate example that omits the `MemberExpr` wrapper. Phase 2 preserves the user-facing choices and compiles them into the server’s accepted representation. Basic rules expose Hide, Block and Protect; File, Set, Sender, Group or Predicate. Membership and source observation are **hidden from basic authoring**. Both remain available as exception targets, and existing rules targeting them remain intelligible.

| Step | Required behavior |
|---|---|
| File or Set | `target_kind:"logical_file"` or `"real_set"` with an existing decimal target ID and no predicate JSON. |
| Sender | Emit `target_kind:"predicate"`, `target_id:null`, canonical `{"node":"leaf","value":{"op":"contains","field":"sender","value":"Example"}}`. Preview: **“Hide files whose normalized sender contains ‘Example’ (case-sensitive). The rule will be enabled.”** Use literal substring behavior against stored normalized sender text. |
| Group | Emit predicate target, null ID and canonical leaf with `op:"eq"`, `field:"group_name"` and entered group name. Preview: **“Block files with a group name exactly equal to ‘alt.binaries.example’ (case-sensitive). The rule will be enabled.”** Equality applies to an entry in the file’s group collection. |
| Advanced predicate | Require canonical `MemberExpr` JSON, maximum 64 KiB. Validate keys, node/operator/field compatibility, value types and nesting. Preview the actual expression with grouping, case-sensitive text operations, target, axis and initial enabled state. Display exact JSON under Advanced. |
| Commit | Preview updates locally before creation; no preview mutation or fabricated affected count. **Create Rule** sends the reviewed draft once. Contextual Protect pre-fills the actual file label/ID and uses the same preview. Preserve invalid inputs/server errors for correction. |
| Rules and exceptions | Show ID, revision, axis, target, enabled state, predicate and actual exceptions. Editable frontend axes allow enable/disable. Server-side **`auto_delete` and `group_exclude` are read-only**: show a lock, “Read-only”, their returned state and exceptions, with no author, toggle or add-exception action. An `auto_delete` rule has no effect by itself, so it can still be deleted. Unsupported axes also render read-only. |
| Add exception | For an editable rule choose `logical_file`, `membership`, `real_set` or `source_observation` and an existing decimal ID. Review target/rule, Confirm Add Exception, then reconcile. The API has no per-exception removal. |
| Hidden files | Show personal hidden entries, filename/subject/ID fallback and Unhide. Reload queue and Browse. Other policies can still restrict visibility. |
| Decision history | Ordered real events with recorded time, policy version, trigger, optional scope and reason. Successful empty reads **“No recorded decisions.”** Failed read offers Retry. A local Rule Preview never appears as recorded evidence. |

**Acceptance.** Compare exact payloads for structurally identical Sender and Group drafts with mixed-case input. Verify case-sensitive matching against stored values, invalid canonical JSON, disabled creation on bad input, toggling a supported rule, block recovery, all exception target choices and read-only server-only axes.

### 5.6 Settings

| Sub-view | Interaction | Edge-case validation |
|---|---|---|
| Appearance | All five skins, both skin-relative palettes, 30 curated swatches, densities, font scales and both display toggles. Selected swatches have human names and state. | Legacy preferences migrate. Changes work with storage unavailable, do not send a server mutation and do not dismiss the current surface. |
| Providers | Add/edit name, host, port `1–65535`, TLS `implicit_tls`/`starttls`, role `primary`/`fill`/`disabled`, max connections `0–64`, optional credentials. Existing form defaults port 563 and four connections. Support Cancel Edit. **Test Connection** checks the entered values before they are saved and shows each step. | On unchanged endpoint, blank credentials omit replacement. Replacing requires both values. Clear uses `clear_credentials:true`. Host/port/TLS changes review credential binding. Never prefill secrets. A test saves nothing, and uses a stored login only for the server that login belongs to. Changing a tested value removes the result. Show Locked recovery and `disabled_in_use`. |
| Provider Contribution | Endpoint name, host:port, role, max connections, epochs, locations, unscanned/partial, unresolved and pruned ranges. Refresh Activity. | Missing statistics remain unavailable. A configured endpoint does not imply a live connection. |
| Automation profiles | Balanced, Browsing, Crawl, Download, Background, Custom. Show effective connections/provider, prefetch window, batch size and concurrent downloads. Custom exposes four positive integer inputs. | Preserve draft on server refusal. The last confirmed profile remains identifiable until successful Apply. |
| Automation switches | Actual switch key, confirmed enabled state, server update time. Share with footer. | Disable pending duplicate writes. An omitted switch is unavailable. Do not synthesize a timestamp. |
| Diagnostics/maintenance | Show root path/UUID, volume free/total, catalog DB/WAL/SHM, SQLite page size/count/freelist, dbstat allocation, downloads, cache directory, memory cache, staging, backups, scratch, logs, article/file counts and estimated bytes/article. Forecast per million articles = estimate × 1,000,000. | Use decimal byte units, label forecasts as estimates, represent missing values as Unknown. Maintenance reports actual freed bytes and integrity outcome, including failed integrity. |
| Prune | Nonnegative integer older-than-days, default 90; optional group. Compute absolute `older_than_utc` once for Plan. Show eligible files/articles, affected ranges and skipped protected files. Explain reference safety for protected, bookmarked and locally copied files. | Editing criteria invalidates plan. Replan after known catalog changes. Confirm with the reviewed values. Report actual deleted files/articles and pruned ranges. |
| Backups | Create Tier A JSON or Tier B SQLite. Receipts show ID, tier, relative path, byte size, full accessible BLAKE3, schema version and created time. | Restore Tier A only. Parse JSON locally, explain replacement of user state including saved searches, bookmarks and policies, then Confirm/Cancel. Edits disarm. On success clear bundle, report restored rows and refresh. |
| Shortcuts | Same reference as `?`, grouped by workspace, results, tabs and viewer. Visible alternatives for every shortcut and single-character shortcut preference. | Check compact rail, browser conflicts, Windows AltGr, forced colors and 125% font scale. |
| About | A page of its own at the end of the navigation, no longer a tab of Settings. Approved `about-logo`, BinDiggity name and *“No diggity. Just binaries.”*, version, build, links to the project and the license. | `GET /api/v1/about` supplies the version, the build and every address. Without a recorded build, say so. The tip form of Ko-fi is a dialog that loads only after a click, because it brings payment and statistics services along. The app window opens exactly the linked addresses in the web browser, Ko-fi too, because a payment needs servers that the window does not reach. No fake profile, membership or cloud account. |

## 6. Independent acceptance and handoff

| Gate | Evidence required from Phase 2 |
|---|---|
| **API parity and ID fidelity** | Exercise every §2 member through its assigned surface/session transition. Record method, path, payload and returned-state reconciliation. Include coincident file/set ID digits, multiple copies of a file and `DecimalId` **`"9007199254740993"`** on a supported string-ID path. Verify exact request bytes and identity in focus, selection and confirmation. |
| **Numeric policy boundary** | Policy authoring requests accept decimal-string target IDs, while current `api.rs` policy list/results expose numeric `rule_id` and numeric nullable `target_id` through the policy DTOs; exceptions likewise include numeric IDs. Test those separately. Use exact safe integers for normal numeric DTO tests. If a returned numeric identity is outside `Number.isSafeInteger`, show an unsupported-precision state and disable identity-dependent actions. Never stringify a rounded number to locate a block rule or mutate a target. |
| **Mutation contract** | Compare the public inventory with §3.8: 45 classified, zero duplicate or missing mutators. For every two-step path inspect **zero writes** on opening/Cancel and **one correctly targeted write** on Confirm. Include `clear_credentials`, host/port/TLS edits, `disabled_in_use`, member rejection, split/merge, cache purge and named saved-item deletion. |
| **Recovery** | Hide/Undo, persistent Unhide, explicit Unhide/Undo, block → disable exact resulting logical-file block rule, rule toggle, and multi-item selection Escape/Undo. A changed publication or expired session cannot restore stale selection. |
| **Session and immediate splash** | Inspect raw HTML for visible live status. Test delayed JS, stalled/failed artwork, duplicate-mount nonce handling, consumed nonce with `bindiggity-app`, Docker sign-in, unknown mode, sign-out failure and `401` while an inspector, viewer, pending mutation or poll is active. |
| **Query consistency** | All content types, projections, presentations, scopes, hierarchy null bucket, sorting, null ordering, paging, multi-page resolution, stale response and cursor `409`. Verify one null-cursor retry and no mutation replay. |
| **Media, transfer and storage workflows** | Native image/video plus metadata fallback; all slideshow endings; list/inspect/re-inspect; NZB file/paste/preview/import/export/attach; queue transitions; local-copy versus metadata confirmations; prune plan versus actual outcome; backup receipts and Tier A restore. |
| **Polling** | With controlled time, verify immediate entry read, 5-second active cadence, no overlapping reads, state-aware stop, hidden-tab suspension, visibility refresh, failure backoff, manual refresh and immediate `401` shutdown. |
| **Policy semantics** | Verify canonical Sender Contains and Group Equals payloads and explicit preview case sensitivity. Test structural targets, canonical predicate failures, read-only `auto_delete`/`group_exclude`, rule-scoped exceptions and absence of fabricated decision events. |
| **Appearance and accessibility** | Render **160 skin/palette combinations**: five skins × 32 choices. Compare accessible tree and commands, compute actual foreground/background pairs and inspect focus and composited states. Sample every density/scale, including compact/125%, 320 CSS px, forced colors and reduced motion. Complete core flows using a screen reader and keyboard. |
| **Installed asset delivery** | Verify committed masters and derivatives, Vite output, per-file budgets, same-origin requests, correct PNG/ICO/SVG/WebP/JPEG/WOFF2 MIME types and unchanged CSP/security headers. Inspect the persistent shell in every skin for the mascot head and approved wordmark only. |
| **Failure and empty states** | Exercise independent panel failures, unknown provider state, malformed saved AST, unknown presentation, unavailable preference storage, zero job total and null bytes. Successful empty, filtered no-results, stale data and failed load remain distinguishable. |

**Validation boundary.** The design checks verified method coverage, unique mutation classification, the geometric mark, source asset sizes and 360 numerical contrast comparisons. The chosen first-run scheme, uniform two-step provider edit, 5-second polling cadence and decimal byte budgets are explicit design decisions for independent review. AgentMemory MCP rejected the configured plain-HTTP remote transport, so no tracking record was saved. No repository files or frozen contracts changed.

### Worker report

```json
{
  "task_id": "bindiggity-phase-1-design-gate",
  "status": "ready_for_review",
  "requirements": [
    "Standalone Phase 1 design specification",
    "100% ApiClient and existing workflow parity",
    "Ten design standards",
    "Unique classification of all 45 public mutators",
    "Restrained geometric workspace branding",
    "Runtime asset packaging, byte limits and immediate HTML status",
    "PRD-011",
    "PRD-013",
    "DEP-013"
  ],
  "commit_sha": "c3b0e994d8eb037f5f78c35ad4587178e2b159db",
  "files_changed": [],
  "tests_passed": 360,
  "tests_failed": 0,
  "tests_skipped": 0,
  "contract_changed": false,
  "security_impact": "Design preserves the same-origin CSP, CSRF handling, authenticated media and sandboxed inspection. Phase 2 adds static MIME types without relaxing CSP.",
  "performance_impact": "Design caps runtime art at 120000 bytes per splash or illustration and 30000 bytes per logo or icon. HTML status is independent of image loading. Queue polling is scoped, coalesced and visibility-aware.",
  "blockers": [],
  "evidence_paths": [
    "frontend/index.html",
    "frontend/src/main.tsx",
    "frontend/vite.config.ts",
    "frontend/src/api.ts",
    "frontend/src/contracts.ts",
    "frontend/src/App.tsx",
    "frontend/src/themes.ts",
    "frontend/src/components/AuthGate.tsx",
    "frontend/src/components/ProvidersPanel.tsx",
    "frontend/src/components/StorageBackupPanel.tsx",
    "frontend/src/components/ThemesSettings.tsx",
    "frontend/src/components/WorkflowViews.tsx",
    "docs/assets/branding/README.md",
    "docs/assets/branding/palette.json",
    "docs/assets/branding/QA-REPORT.md",
    "docs/assets/branding/in-app-illustrations/README.md",
    "docs/assets/branding/screen-examples/README.md",
    "docs/assets/branding/logos/pixel-mark.png",
    "docs/assets/branding/logos/wordmark-compact.png",
    "docs/assets/branding/application/splash-1600x900.png",
    "crates/server/src/static_ui.rs",
    "crates/server/src/api.rs",
    "crates/engine/src/policies/mod.rs",
    "crates/engine/src/query/expr.rs",
    "docs/contracts/worker_report.schema.json"
  ],
  "remaining_work": [
    "Independent reviewer sign-off on the revised Phase 1 specification.",
    "After sign-off, implement and verify the Phase 2 workflows, asset derivatives, static MIME additions, executable naming and installed-delivery criteria.",
    "The 360 passed checks are numerical color comparisons: 280 required pairs plus 80 success/warning pairs. Rendered accessibility and end-to-end application acceptance remain Phase 2 work."
  ]
}
```
