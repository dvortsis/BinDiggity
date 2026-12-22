# BinDiggity workspace redesign

The redesign implements the owner's December 2026 reference screenshot in the shared frontend used by the browser and desktop app. A navy header and navigation rail frame a rounded canvas. Discover opens as **Browse Usenet** with metrics, content tabs, Group by pills, filter pills, set mosaics and a floating set inspector. Skin and theme choices stay in Settings → Appearance and the session menu, not in the rail. To see the reference layout in the study, select **Sets** and click **Inspect Set** on **Field collection**.

| Reference element | Implemented behavior | Data substitution |
|---|---|---|
| Header: logo, search with ⌘K, Providers, Crawl, avatar, bell | Logo, catalog search with a `Ctrl K` command chip, Providers and Crawl widgets, a session-local activity list and the session menu (Quick Appearance, shortcuts, Sign Out). | "3/3 Online" becomes *enabled of configured*, because liveness isn't recorded. Crawl shows running and queued crawl counts; throughput isn't recorded. The avatar shows **Admin** or **Local session**, not a fabricated name. |
| Rail: mascot; Home, Discover, Groups, Photos, Videos, Archives; Queue, Downloads; Rules, Themes, Settings | Same order, plus **Saved views** (required navigation). Photos/Videos/Archives open Discover preset to that type. | Themes and the skin choice stay in Settings → Appearance, as requested. Promotional cards are omitted. |
| Browse Usenet title, stats card, content tabs | Italic page title; followed groups, matching files or sets, and running crawls; Photos/Videos/Archives/Unidentified tabs. | "Items indexed" and MB/s aren't available from the API. |
| Group by Sender / Subject pattern / Sequence / Date, view toggles | Group by pills, Sets/Files, thumbnail size, Grid/Gallery/Details/Threaded toggles and a Details-panel toggle. | — |
| Filter pills and Sort | Filters (field predicate, incomplete, singletons), scope, group, sender, age, minimum size, completeness, Sort (field, direction, null ordering) and Save search. | "Any Trust" becomes **completeness**; no trust score exists. |
| Set cards with mosaic and "+42" tile | Lead image, three members and a "+N" remaining tile; title, completeness badge, sender, group or tag, age and file count. | "Trusted" becomes **Complete / Incomplete / Unverified** from structural completeness. |
| Inspector card | Carousel with position, filmstrip, **Download set · size** split button (export NZB, open as files), Queue, Details / Sequence / Files (N) / Notes, icon fact rows, sequence and integrity cards. | Integrity comes from catalog completeness and contiguous ordinals. |

[Interactive workspace](index.html) · [Home](home.png) · [Browse](browse.png) · [Set inspector](set-inspector.png) · [Dark](dark.png) · [Phone](mobile.png) · [File preview](preview.png) · [Original interface](current.png)

## Skins

All five skins share one DOM, one set of control names and one image list; `frontend/src/styles/skins.css` restyles them. The neon '90s boards in `docs/assets/branding/screen-examples/` drive '90s Retro, and the same idea (a strong, identifiable shell rather than a recolour) shapes the other three. Switch skins from the session menu's Quick Appearance or Settings → Appearance.

| Skin | Character | Captures |
|---|---|---|
| Modern (default) | The owner's reference: navy chrome, rounded canvas, orange gradient accent, title card, floating inspector. | [Light](set-inspector.png) · [Dark](dark.png) |
| '90s Retro | Synthwave banner header with the retro logo, CSS-drawn sun, mountains and grid; framed neon rail with zigzag art; neon-rimmed panels, italic headings with “/////” stripes, solid neon state pills, footer stripes. The tagline appears at 1680 px and wider. | [Dark](skin-90s-retro-dark.png) · [Light](skin-90s-retro-light.png) · [800 px](skin-90s-retro-800.png) |
| Retro-Futuristic | Cassette-era instrument panel: segmented amber header rule, cassette stripes, uppercase rail with LED, tab-label panel titles, mono readouts, segmented progress. | [Dark](skin-retro-futuristic.png) |
| Futuristic | Aurora and starfield header, floating glass rail, gradient-rimmed glass panels, lilac→cyan active state. | [Dark](skin-futuristic.png) |
| Minimalistic | Editorial: palette-coloured chrome, serif titles, hairlines instead of cards, underlined tabs. | [Light](skin-minimalistic.png) |

**Shrinking the window.** The canvas is a CSS container, so the toolbars respond to the space the canvas actually has, not the viewport. Between 768 and 1199 px the rail collapses to icons automatically, unless the user pinned it open or closed with `[`. The inspector docks at 1440 px and wider (1240 px with the rail collapsed); below that it overlays the canvas. Below 960 px the header widgets show icons only; below 600 px they hide. In a narrow canvas, Group by and the filter pills become single-line horizontal scrollers. The footer drops the catalog count and then truncates the provider name. On short windows the rail mascot shrinks, then hides. The '90s header compacts from 104 px to 76 px below 1100 px wide or 760 px tall. Captures at 1920, 1440, 1280, 1100, 960, 800 and 390 px showed no horizontal overflow of the page or canvas.

## Page coverage

The interactive study uses the production workspace components and styles with an in-memory client. The screenshots were captured from the study at 1440 × 900 (phone: 390 × 844). The reference is [the design specification, §§1, 3.2 and 5](../BINDIGGITY_DESIGN_SYSTEM.md).

| Page | Visible on entry | Contextual features and how to reach them |
|---|---|---|
| Workspace shell | Header logo, search, Providers and Crawl widgets, activity, session menu; rail with mascot and eleven entries; footer transfer summary, Offline Mode, Pause All and live status | Collapse the rail (`[`) or use mobile navigation. `Alt+1`…`Alt+8` follow the rail. `Ctrl+K` opens the command palette, `?` the shortcuts. The session menu holds Quick Appearance and Sign Out. The rail auto-collapses between 768 and 1199 px; the inspector overlays the canvas below 1440 px (1240 px with the rail collapsed). |
| [Home](home.png) | Hero with Discover / Import NZB / Manage groups, the next setup step, Providers / Groups / Crawls / Downloads cards, recent jobs and saved-view counts | Each card links to its page; a recent job opens it in Queue. |
| [Discover](browse.png) | Metrics, content tabs, Group by, Sets/Files, view toggles, filter pills, sort, results and paging | Filters popover, applied chips with Clear all, Hierarchy disclosure with Clear Branch, card checkboxes for bulk selection (freeze/queue manifest, NZB export, merge sets), Inspect Set, file Details, Browse Set Files. |
| [File preview](preview.png) and [inspectors](set-inspector.png) | Click a thumbnail or filename to open the viewer; Inspect Set or Details opens the inspector card | Viewer: Previous/Next, slideshow, metadata, download with destination. File inspector: Download, bookmark, protect, hide, block, metadata purge, archive members, grouping. Set inspector: carousel, download/export, queue, members, sequence, notes, set properties and curation. |
| Photos / Videos / Archives | Discover preset to one type, without content tabs | Same controls as Discover. |
| [Groups](groups.png) | Cataloged groups, followed status, Browse Group, Crawl options, Add & Follow Group | A failed enqueue can retry with the confirmed epoch. A missing provider links to Settings → Providers. |
| [Saved views](saved.png) | Saved searches, Bookmarks and Virtual scopes | Save, load and delete searches; add, jump to and remove bookmarks; create, open and mark scopes reviewed. |
| [Queue](queue.png) | Running / Queued / Paused / Failed / Completed tiles; All jobs or Download jobs; aligned job rows | Pause, Resume and confirmed Cancel; inline errors; Job Details with supplemental NZB. Progress appears only when measured. |
| [Downloads](downloads.png) | Local copies, NZB, Cache | Confirmed Delete Local Copy and Purge Metadata, BLAKE3 digest, NZB preview/import/export and archive lookup, cache usage and confirmed purge. |
| [Rules](rules.png) | Rules, Hidden files, Decision evidence | Author with preview, toggle rules, add exceptions, unhide files, refresh evidence. |
| [Settings](settings.png) | Appearance, Providers, Automation, Storage, Shortcuts, About | Five skins, skin-relative and 30 curated palettes, density, scale and toggles; provider CRUD and credentials; resource profiles and switches; diagnostics, maintenance, prune and backups. |

The study starts authenticated with fictional records. Sample photos and the short silent video derive from the supplied Photo Library reference. Controls that require an installation can be inspected through their forms and confirmation steps. Unsupported submissions report that a connected installation is required. Reloading resets sample records. Open the HTML directly; after a source change, rebuild it with `node docs/design/workspace-redesign/build-study.mjs` from the repository root.

## What the current UI gets right, and where it breaks down

The original baseline is a Chrome render of the earlier working-tree React frontend at 1440 × 900 with an authenticated fixture, eight photo records and unavailable thumbnails. Transfers and Newsgroups were reviewed in source. The render illustrates one valid fallback state. It does not establish thumbnail failure rates or production performance.

| Priority | Evidence and user cost | Change |
|---|---|---|
| High · Browse hierarchy | The baseline has two search entry points with different scopes, two Details controls and two wrapped rows of query settings. “Literal FTS5 phrase” asks users to understand the search implementation. | Label the local input for its content and scope. Keep the global command launcher compact and keyboard-accessible. Move null ordering, direction and thumbnail sizing into Sort and View menus. Show applied constraints as removable chips. |
| High · Recognizing a result | In the fixture each card repeats “Thumbnail unavailable”, two action buttons, an enum with an underscore and an unformatted byte count. The filename has to compete with all four. | Use a stable media frame, filename and human-readable size. Put structural status, sender and exact bytes in Details. When artwork is missing, show a file-type tile with an accessible fallback description. Reserve alerts for conditions the user can act on. |
| High · Focus versus bulk selection | Browse maintains separate active and checked identities. Preview, Details, checkboxes and manifest preparation all use adjacent controls. Opening a file and preparing a multi-file operation require different feedback. | A focused tile identifies the item in Details. A separate check control enters selection mode. Its bar says “3 files selected” and offers review of the exact download scope. Retain manifest freezing, counts and confirmation before enqueue. |
| High · First usable catalog | An empty catalog can show provider setup alongside Follow Group and Import NZB. In Newsgroups, “Choose provider for crawl” fills the Add & Follow form. The next operation depends on input elsewhere on the page. | Show the next available step where the empty results would be. With zero providers, lead with Add provider. With a provider, lead with Follow a group. For a followed group, keep provider choice and Crawl now together on that row. After enqueue, link directly to its job. |
| Important · Monitoring work | Job cards lead with ID and kind, then repeat attempts, pause/cancel and details disclosures per job. At a glance, identifying stalled work requires reading each card. | Align identity, state, measured progress and the applicable action in consistent columns. Keep failure reason beside the failed job. Move attempts, timestamps, supplemental NZB and confirmed cancel into job details. |
| Important · Shell and narrow widths | Rail entries and utility actions share outlined button treatment. At 960 px a 216 px rail and 360 px inspector can leave approximately 384 px before padding for the catalog. | Flatten rail links and pin Settings. Decide when to dock Details from the remaining media width. Preserve the full-width inspector, a visible Back action, focused tile and scroll position on return. |

Evidence: [shell](../../../frontend/src/components/AppShell.tsx), [query controls](../../../frontend/src/components/BrowseQueryControls.tsx), [results](../../../frontend/src/components/BrowseView.tsx), [layout](../../../frontend/src/styles/layout.css), [groups](../../../frontend/src/components/NewsgroupsView.tsx), [transfers](../../../frontend/src/components/TransfersView.tsx).

Preserve the current scoped queries, four result presentations, keyboard navigation, visible native focus, independently scrollable panes, explicit confirmations, and the distinction between queue jobs and managed local copies. The redesign changes how people reach these capabilities.

## Decisions from the strategy and visual references

| Source | Decision |
|---|---|
| [Design system](../BINDIGGITY_DESIGN_SYSTEM.md), especially §§1, 3, 5 and 6 | The owner's reference screenshot supersedes the six-destination rail (see §1.1). Retain contextual inspectors, session handling, mutation classifications and all appearance preferences. |
| Mountain Lakes Browser and Photo Library Browse | Adopt their dominant thumbnail field, adjacent inspector and shared content baseline. Show the selected filename on both tile and inspector. Use the geometric workspace mark from the strategy. |
| 01 Dashboard, 02 Browse and Preview, 03 Newsgroup Browser, Neon Media Dashboard | Use the clear left-to-right relationship between navigation, inventory and selected object. Keep Browse as the landing destination. Reserve neon styling for an explicitly selected skin. |
| 04 Download Queue, 05 Download Detail, 06 Completed Library | Use aligned queue rows, separate job inspection and a distinct local-copy inventory. Render progress only when the total is known. Omit example throughput, ETAs and provider metrics without a corresponding field. |
| Mobile storyboard, app showcase, appearance settings and asset sheets | Use full-page drill-in, short titles and a visible return path. Show a live sample in Appearance so density and palette can be judged on real components. Reserve mascot artwork for onboarding, empty or authentication states. |

[Screen example collection](../../assets/branding/screen-examples/)

## Layout and task flows

- **Desktop Browse.** Open on Photos / Files / Followed groups, sorted newest first. Keep the scope visible and show the current sort and presentation on their menu buttons. Save search carries the active query into Saved views.
- **Browse → preview → act.** Clicking a file immediately opens the viewer. Space on a focused result toggles selection; clicking its Details control opens the inspector. A successful file download exposes its returned job link. Users can keep browsing or follow that link into Queue.
- **Phone and tablet.** Keep the same file activation behavior at every width. Open navigation on demand and let sort/view options use native popovers. Restore focus on closing the modal. Allow metadata and tables to scroll in their own regions.

- **First run → first results.** Provider save returns to the group setup step with the new provider selected. Follow is a durable outcome. Crawl is a separate explicit action. Show the returned job ID and a queue link, then offer Browse group with its scope applied. Differentiate an empty index, no query matches, paused work and failed inventory reads. Preserve the last successful listing with a stale label on refresh failure.
- **Queue → Downloads.** Use the job kind and ID whenever a filename cannot be resolved. Pause/resume updates the returned job state. A failed job exposes the actual error and permitted recovery. Completed retrieval links to a matching local copy only when the relationship is known. Keep delete copy, purge metadata and cancel job distinct, named confirmations.
- **Other destinations.** Saved views groups searches, bookmarks and virtual scopes with a recognizable query or target summary and a return path. Rules & review opens on rules, with explicit preview and exception scope before changes. Settings uses the existing category tabs; provider setup and storage recovery can deep-link to the relevant category. Advanced work stays findable via the command palette and visible menus.

## Delivery order and acceptance

| Phase | Implementation slice | Exit condition |
|---|---|---|
| 1 · Baseline and shell | Capture populated, missing-thumbnail and empty Browse at 390, 960 and 1440 px, both palettes. Inventory commands from the design register. Refine AppShell, layout tokens and control hierarchy. | All rail entries, session and utility actions work with keyboard. At 320 CSS px and 125% text, the page has no horizontal overflow. Focus is visible in every skin. |
| 2 · Browse vertical slice | Restructure BrowseQueryControls, BrowseView, FileDetails and InspectorDrawer together. Format sizes and enum labels. Retain query AST, cursor semantics, IDs and confirmation behavior. | A user can find a photo, inspect it, preview it, queue it and return to the same result. File/set switching, advanced filters, four presentations, selection across pages and unavailable media pass regression checks. |
| 3 · Setup and transfer loop | Link provider setup, group selection, crawl receipt and scoped Browse. Refactor JobRow and job details around state. Keep polling, stale-data handling and destructive-action guards. | From an empty installation, complete provider → follow → crawl → open job → browse group. With a failed or indeterminate job, identify its state and open details without inventing progress. |
| 4 · Parity and qualification | Carry shell and action hierarchy through Saved views, Rules and Settings. Exercise actual light/dark themes, skins, zoom, screen readers, forced colors, reduced motion and native desktop focus. | Run the design system §6 gates, existing frontend tests and production build. Compare before/after task time, first-action errors and completion on the same fixtures. Record failures by task and input method. |

**Decision gate before broad rollout.** Give five representative users three unprompted tasks: find and preview a named file, follow a group and find its crawl job, and identify why a transfer stopped. Proposed target: at least four of five complete each task without coaching, with zero unintended mutations. Compare median task time against the current interface and investigate any regression. These are proposed acceptance thresholds.

**Implementation verification (December 2026 revision).** `tsc -b`, the production build and all 138 frontend tests pass, as does `scripts/validate_traceability.py`. Headless Chrome captures of the study covered every rail entry at 1440 × 900, Sets with the inspector, and the file viewer. They also covered all five skins in light and dark, and the Modern, '90s Retro and Retro-Futuristic skins at 1100, 800 and 390 px. Provider traffic was simulated. Live-provider behavior, installed native-host qualification, screen-reader passes and representative-user task timing remain unverified.
