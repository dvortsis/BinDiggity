# Check of the findings against the code

## P1

The 17 P1 findings were read against `0cbb85d` on 2026-12-26. The checks do not change the report. P2 and lower follow below.

The owner revised the report later that day: the same 85 findings, some worded anew, and F-086. The findings left out or fixed only in part were then read once more against `bcc96e0`, and 16 of those 35 were fixed or settled, some in part. This page shows the state after that.

| Finding | Result | What happens |
|---|---|---|
| F-001 | Confirmed | The log is folded into the replaced catalog before the swap, so its file alone is whole. |
| F-002 | Confirmed, needs two restores of diverging copies | A restored catalog gets a new index token, so the Message-ID index is made anew. |
| F-003 | Confirmed | The file's own date and type are used. Rows stored before keep the date they have. |
| F-004 | Confirmed | Fixed. Such a subject ended the crawl batch with a panic. |
| F-005 | Partly | A waiting thread per distinct list exists, but lists nobody waits for are stopped (PR 80, 81). Not P1 for one user. |
| F-006 | Known limit | Values seen once are dropped above one million by design. The total does not say so. Open, low. |
| F-007 | Known limit | The next page may come from a newer list by design, and the live refresh corrects it. |
| F-008 | Theoretical | Needs many NZB files of 192 MB sent at once by the signed-in user. Open, low. |
| F-009 | Theoretical | Needs tens of thousands of missing blocks in one set. A repair now refuses more than 8,192 before it takes memory for them. |
| F-010 | Confirmed | Resumed downloads and posts without a size now keep 256 MB free, and downloads that run at once share the free space. |
| F-011 | Environment | Both systems pass in CI. The page tests now also run under Node 26, which has its own storage object. |
| F-012 | Confirmed | The box in the Block dialog begins with the setting, and what it shows is what happens. |
| F-013 | Confirmed | Set members follow rules by sender or name, and exceptions. |
| F-014 | Not a defect | The rules are checked when the export begins, and the page says when a password is included. Asking first is a product choice. |
| F-015 | Negligible | Downloads and repairs check the rules again directly before publishing. A copy that slips through stays blocked. |
| F-016 | Confirmed on Linux | Install, update and uninstall refuse a data folder inside the program folder. On Windows only `ui` and `third-party` are removed, and the app now refuses a data folder there. |
| F-017 | Confirmed in part | Publishing needs a passed CI run of the same commit. The evidence gate stays a decision for the first release. |

## P2 and lower

The 68 findings were read against `9e4d58f` on 2026-12-26. With F-086 that makes 69. 50 are fixed or settled, some in part. The other 19 are listed with the reason why not. Most reasons come from reading the code, not from a trial.

### Fixed

| Finding | What happens now |
|---|---|
| F-018 | A document with millions of `&` is read at once. |
| F-023 | The worker and the note that it runs now end in one step. |
| F-024 | The buffer has the alignment the system call asks for, whatever the allocator gives. |
| F-025 | A removal whose check fails at the start keeps its note and is tried again at the next start. |
| F-026 | One publication that cannot be recovered no longer stops the others. |
| F-028 | A still that is being made keeps its place until the video tool has ended. |
| F-030 | Only unfinished jobs are read at the start. |
| F-032 | Deleting the downloads of a group works without also ticking "protected files". |
| F-033 | Selecting a branch asks the server when more files are counted than listed. |
| F-034 | In part: a file blocked in another tab leaves the lists at once. The waiting loops stay as they are. |
| F-036 | Saved searches and watches keep the search words, the category and the group (migration 0021). A set that no filter can name is left out with a note, and refused for collections and watches. |
| F-037 | SECURITY_MODEL.md, DATA_MODEL.md, the README and the evidence notes say what is built. |
| F-041 | Containers get 60 seconds to stop and 15 minutes for a first start after an upgrade. |
| F-043 | In part: the Caddy image is pinned by digest. Build provenance is for the first release. |
| F-044 | In part: a licence that is not on the approved list stops the build. A legal review is for the owner to decide before the first release. |
| F-045 | In part: a log that cannot be rotated is tried again soon, and the log says so. Logs stay on the computer and hold file paths. |
| F-047 | An NZB is read in the encoding it declares. |
| F-048 | The warning no longer appears in the page tests. |
| F-049 | In part: axe-core finds no WCAG 2.2 A or AA failure in the main sections, in five skins, light and dark, and at 390 and 320 pixels wide. Its two contrast reports were a button with a gradient, which it cannot read. Dialogs, menus and the viewer were not part of that run, and a trial by a person with a screen reader is open. |
| F-050 | A RAR5 block with an absurd size ends the listing. |
| F-051 | More than 1,000 block rules no longer make lists fail. |
| F-052 | In part: archive passwords go with the last file of a removed group. The one-time rejoin of split files is done in existing catalogs. |
| F-053 | Removing old posts goes in steps, and its preview does not hold up other writes. |
| F-054 | A damaged Message-ID index is made anew. |
| F-055 | Ranges that were read in part stay open, so missing posts can still be read. |
| F-057 | Watches see files known only from an NZB. |
| F-058 | Rules, exceptions and empty sets go with the files. |
| F-059 | Sizes stay right after deleted IDs are used again. |
| F-061 | Downloads are read before the locks are taken. |
| F-062 | The end of a job is written later when it could not be written at once. |
| F-063 | The next try finishes an interrupted publication. |
| F-064 | A late crawl keeps its own other ranges. |
| F-065 | The parts are kept when the folder is missing. |
| F-066 | The scheduler, prefetch and connection watch start again when they fail. |
| F-067 | The server ends within a time limit without a window too. |
| F-068 | A hold waits for a job that was just claimed, and a rebuild that was taken back does nothing. |
| F-069 | A waiter is counted on the run it joined. |
| F-070 | A request whose body does not arrive within 20 seconds is refused before it takes a handler. |
| F-071 | The sets of a file follow the same rules as the lists. |
| F-072 | The video tool can set limits only for itself. |
| F-073 | Left-over copies of the provider accounts are removed at the start. |
| F-077 | Automatic downloads keep a cleaned name, and long names their extension. |
| F-078 | Exceptions that nothing would follow are refused, and the page offers only those that work. |
| F-079 | The separate viewer window starts its live updates again and notices an ended session. |
| F-080 | A late answer to an overtaken seek is ignored. |
| F-081 | A converted stream that was cut off plays on. |
| F-082 | The preview pane stops when a viewer opens, which goes on at the same place. |
| F-083 | Watches see files that join a followed set later (migration 0020). |
| F-084 | Every watch gets its turn during a long crawl, and a long first search no longer holds up the daily upkeep. |
| F-086 | A collection counts what its search lists. Home shows how many collections have new files instead of a sum that counted files twice. |

### Not fixed

| Finding | Why |
|---|---|
| F-019 | Export has no limits of its own, but the size of an NZB beyond the import limit stands for over a terabyte, and other programs still read it. |
| F-020 | Only posts with very many names for one file are slow. No case was seen in the measurements of real groups. |
| F-021 | Measured in millionths of a second for lists of normal length. |
| F-022 | Needs a backup that was damaged or edited by hand. |
| F-027 | Overshoots by at most a few posts, because a post is always fetched whole. |
| F-029 | Playback checks the block list and the session in memory for each part. The slower check would add waiting and nothing more for one user. |
| F-031 | Left-over listeners go with the next event, which comes within seconds while the app works. |
| F-035 | Two files that share a post are shown as "Same post". The wording is loose for files that share only some; nothing is deleted because of it. |
| F-038 | The app warns about exFAT and asks before it uses such a drive, which the owner accepted. |
| F-039 | docs/DEPLOYMENT.md and the Compose file describe the key file. A default would lock people out who lose it. |
| F-040 | Only when the server is open to others. Sessions that exist go on. |
| F-042 | Needs a program on the same computer that swaps the file within milliseconds. Such a program can do harm without the app. |
| F-046 | Paperwork about additions to the contract. Old searches still open. |
| F-056 | After a restored catalog the first crawl waits until the index is made. Splitting that is a larger change. |
| F-060 | Fast enough at the size of the catalog kept for a few weeks; the index would slow every crawl. |
| F-074 | Only in a browser, and needs a hostile program on the same computer. |
| F-075 | A takeover of one conversion could leave files for the next, both still locked in. Worth doing before a public release. |
| F-076 | Only when a second start meets one that hangs. The first window or its tray icon is there. |
| F-085 | At most three neighbouring files are fetched after the viewer closes, within the set limits. |

## Recommendations outside the findings

| Recommendation | Where it stands |
|---|---|
| Get the tests running again on Windows and Linux, and run cargo-deny | Both systems and cargo-deny run for every pull request. The report's machine ran out of memory while linking. |
| One place for the block rules | Lists, sets, set members, exports and collection counts now give the same answer (F-013, F-071, F-086). They are not one piece of code. |
| Same guarantees for a restore as for shrinking the catalog | Done (F-001, F-002, F-054). |
| Limits by size instead of by number | Done where one user can meet it: downloads (F-010), repairs (F-009), stills (F-028) and requests (F-070). F-005 and F-008 stay as described above. |
| Publish only with full evidence, a billion posts, seven days of crawling, ARM64, a live Unraid server, signing keys, legal review | Gates for a first public release. They need equipment, keys or people, and the owner's decision. Nothing is published. |
| Owner decisions on blocking, exports, group removal and exceptions | The app keeps what the owner already chose or what the page shows before the action. No choice was changed. |
| Decide whether PAR2 repair ships | It is in the app and works. The acceptance matrix still says it is not shipped, which has to change with the evidence for a first public release. |
| Keep the SQLite catalog (ADR-003) | Kept. |
