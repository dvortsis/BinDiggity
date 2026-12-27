# Check of the findings against the code

The report tested `d87f8ed`. Its 17 findings were read against `dce4e5c` on 2026-12-27, which already had PRs 86 to 90. The report itself is unchanged. Its times come from one Windows computer with a simulated slow drive and 100 million posts. They were not measured again there, so "fixed" means that the cause is gone and covered by a test, not that the same run was repeated.

## Findings

| Finding | Result | What happens now |
|---|---|---|
| 1. Pages wait 100 ms for counts | Confirmed | A page waits 20 ms. The counts follow by themselves, as before. |
| 2. Move, pause and add give no sign | Confirmed | The queue and the crawl list say "Pausing…" or "Moving to the top…" as soon as a click takes longer than a moment, and after 2.5 seconds that another write goes first. The log names any change that had to wait 5 seconds or more, apart from how long a write itself took. The waits themselves come from findings 5, 10 and 17. |
| 3. Summary and facets take 2 seconds | Partly | Facets now answer after 0.3 seconds with those of the newest files. The summary is asked for after the page is shown, and waits on purpose, because each new question takes one of the browser's few connections. Pending counts are no longer shown as 0 by the page (separate pull request). |
| 4. Provider errors logged as "internal persistence error" | Confirmed | The log has the provider's own error. Only trouble with the catalog is called that. |
| 5. Grouping and crawls hold up all writes | Confirmed | Each write is now as large as the last ones on this drive allow, aiming at three quarters of a second. On a slow drive a crawl batch is split into several writes, and grouping lets everyone else go first. |
| 6. An automatic crawl overtakes a paused one | Confirmed | While someone has paused a crawl, no automatic one starts for that newsgroup, and the paused crawl says so. Starting the newsgroup by hand still works. |
| 7. Downloads are slow during a crawl | Follows from 5 | Nothing was changed for downloads themselves. How much is left after finding 5 has to be seen on a real drive. |
| 8. Sender filter reads too much | Confirmed | The filter uses the index of senders, also when only a part of the name is given, and in lists, trees, counts and deletions. With 3 million photos on a fast drive: 3.2 seconds before, 0.02 after. |
| 9. A common word is searched slowly | Confirmed | What the search finds is collected once, and the newest files are compared with it in memory. In the same catalog, a word that only the oldest third had took 42 requests and 65 seconds before, and takes one request and 0.4 seconds now. |
| 10. A settings backup holds up all writes | Confirmed | It reads on a connection of its own. Only the short receipt is written. |
| 11. Grouped and threaded lists wait before their first look | Confirmed | The first look begins after at most 0.15 seconds and takes at most 0.4. If the whole list is ready by then, it is shown at once instead of a part. |
| 12. Crawls lose their totals and give no reason for waiting | Confirmed | A crawl that goes on counts from what it had read. One that finds nothing left says so instead of "1 of 1". A waiting crawl says what it waits for: its provider, another crawl of the same newsgroup, its turn, a pause, offline mode or quiet hours. |
| 13. Planning to hide or delete a sender takes over 30 seconds | Partly | Since PR 89 the count goes on in the background and the page can be used. Deleting a sender's photos, videos or archives now also finds them by the index. Files of unknown type have no index by sender. A new one would read the whole table of files once during an update, minutes on a slow drive, so it was left out. |
| 14. A full backup keeps its request open | Confirmed | It goes on in the background, with the copied amount and a Stop button above the footer. |
| 15. Storage figures take over 30 seconds | Confirmed | Disk space and the size of the catalog come at once, folders and numbers of posts when they are measured. |
| 16. "Cannot play the converted video" | Confirmed | The text says that the formats of the browser are not known, or that it cannot play VP9. |
| 17. The one-time rejoin holds up all writes | Confirmed | It follows the drive like finding 5, and others go first. |

## Suspicions

None of the six was tried again. Number 6 is settled in another way: the list now says when a crawl waits for its provider.

## Ideas for the page

| Idea | Result |
|---|---|
| A1, A2: follow and start in one step, a clear name for crawling a part | Done in a separate pull request. |
| A3: Pause and Stop | The crawl's button explains that Resume goes on where it stopped. The newsgroup keeps Start and Stop, which the owner asked for. |
| A4, C1: "Continuous scrolling" instead of "Unlimited", fewer page sizes | Not done. The names and sizes are the owner's choice. |
| A5, C5: two buttons called "Add" | They are called Include and Exclude. |
| A6: no sign while the queue is reordered | See finding 2. |
| B1: what the queue waits for | Done for crawls. The queue of downloads already says it. |
| B2: search before counts | Was already so. The page comes first, and counts that nobody waits for are stopped. |
| B3: continuous scrolling as the default | Not done, the owner chose pages. |
| B4: a crawl started by hand goes before automatic ones | In part. Paused crawls are no longer overtaken. An automatic crawl that already runs is not stopped for another one. |
| B5: filters that stay in view | Not done. |
| C2: one menu for all crawl actions | In part, in a separate pull request. |
| C3: no attempts while the provider is away | Done for crawls. |
| C4: "up to 4,109,871" in the header of a search | Done in a separate pull request. |
