# Check of the P1 findings against the code

The 17 P1 findings were read against `0cbb85d` on 2026-12-26. The report itself is unchanged. P2 and lower are not checked yet.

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
| F-009 | Theoretical | Needs tens of thousands of missing blocks in one set. A limit before the allocation is worth adding. Open. |
| F-010 | Confirmed | Resumed downloads and posts without a size now keep 256 MB free. Downloads that run at once are still checked one by one. |
| F-011 | Environment | Both systems pass in CI at `3e36ea4`. Frontend tests under Node 26 are open. |
| F-012 | Confirmed | The box in the Block dialog begins with the setting, and what it shows is what happens. |
| F-013 | Confirmed | Set members follow rules by sender or name, and exceptions. |
| F-014 | Not a defect | The rules are checked when the export begins, and the page says when a password is included. Asking first is a product choice. |
| F-015 | Negligible | Downloads and repairs check the rules again directly before publishing. A copy that slips through stays blocked. |
| F-016 | Confirmed on Linux | Install, update and uninstall refuse a data folder inside the program folder. On Windows only `ui` and `third-party` are removed, and the app now refuses a data folder there. |
| F-017 | Confirmed in part | Publishing needs a passed CI run of the same commit. The evidence gate stays a decision for the first release. |
