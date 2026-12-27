# Check of the findings against the code

The review tested `43eaefc`. Its 26 findings (F01 to F26) were read against the same commit on 2026-12-27, and looked at before and after in the running app with the review's own sample data: five skins, light and dark, at 320, 390, 768, 1024, 1200, 1440, 1500×840, 1700 and 2250 px. This was a Linux build with simulated newsgroups, not the Windows app. The review itself is unchanged.

## Findings

| Finding | Result | What happens now |
|---|---|---|
| F01. The page of an opened group makes the catalog look smaller | Confirmed | The left bar keeps the counts of the whole list. The page of one sender does not repeat the sender on each card or offer a sender filter. |
| F02. A rule that deletes downloads looks editable | Partly | Its switch and its exceptions are gone, and a lock with "Read-only" says so, as the design specification asks. Delete stays: the server never makes such a rule by itself, it has no effect alone, and without Delete nobody could clear it away. The two wordings are fixed. |
| F03. The footer goes on saying "Queued" | Confirmed | The line leaves after 12 seconds, and "Recent activity" keeps it. When the last download ends, it says "Downloaded …" with the number of failures. |
| F04. Green "Completed" on every row | Confirmed | Completed is plain muted text. Only states that need a look have a badge. |
| F05. Local failures blame the provider, Offline has no word | Confirmed in the code | A failure to read the list of downloads or jobs never mentions a provider. The failure in the picture itself was not reproduced. The top bar says "Offline", also in narrow windows. |
| F06. Mixed and repeated numbers in Groups | Confirmed | From 10,000 on all counts are short, with the exact number as a hint and in the Detailed view. A zero is a dash. Two providers that failed for the same reason share one sentence. |
| F07. The focus ring of the title is too wide | Confirmed | The title is as wide as its text: 109 px instead of 394 for Discover. |
| F08. Mascot heads as file type icons | Confirmed | Line icons for each type. The seven pictures are no longer shipped. |
| F09. A right-click menu stays open | Partly | It closes when the page changes and when anything else gets the focus, such as a dialog. Escape did work: it closes a submenu first and the menu second, as specified. |
| F10. Small targets | Partly | Checkboxes answer in 29 px, text buttons are at least 24 px high. The checkboxes on cards already had 32 px. |
| F11. The grid jumps when Details opens | Confirmed | The number of columns still changes, but the file in use stays at its height. In a scrolled list it moved by 238 px before, and by 1 px now. |
| F12. The queue hides names, shows parser errors and mixes in cancelled jobs | Confirmed | Cancelled has a section of its own. A download without a name is called by its file or job number. A record that cannot be read says so in words, with the original text under the details. The button is still called Retry. |
| F13. Controls without names | Confirmed | The views and the viewer's buttons show their names in wide windows, and thumbnails show their size in pixels. The name of an opened group goes first where both do not fit. |
| F14. Details repeats itself | Confirmed | The name stands once. Completeness and availability appear only when something is wrong. Subject and file ID are under "Technical details". |
| F15. Too little room at 150% scaling | Confirmed | In windows at least 1280 px wide and up to 900 px high the bars are lower and result pages drop their subtitle. At 1500×840 the second row of photos now shows its names. |
| F16. Two sizes for the catalog | Confirmed | The catalog file and the changes not yet written to it are separate lines. |
| F17. Long gaps in wide rows | Mostly | Setting rows end at 960 px and progress bars at 480 px. Rules and saved views keep their buttons at the right edge, like all lists. |
| F18. A long menu with crowded shortcuts | Partly | Shortcuts stand clear of the names. The entries for grid and gallery view stay where they are, because the owner asked for them. |
| F19. Find groups wraps and repeats itself | Confirmed | Counts stay on one line and the "Followed" badge is gone, because the button beside it says Unfollow. |
| F20. Headings of number columns | Confirmed for two tables | The headings and numbers of Providers and of the transfers table end at the right. The others already did. |
| F21. Fields in a different order | Confirmed | Newsgroup comes first in both panels. The confirmation names the date and the newsgroup. |
| F22. Narrow windows | Confirmed | The badge of the narrow left bar is clear of its icon, wrapped filters start at the left, the search hint fits, and the chosen queue tab scrolls into view. |
| F23. Sign-in | Partly | The error is a sentence, and both buttons share a row. The dark colors are the default of a fresh install, and a saved choice was not tested by the review. Nothing was changed there. |
| F24. Filters before there is anything to filter | Confirmed | Without a provider and without files, Discover shows only how to begin. |
| F25. Palettes that look chosen | Confirmed | All palettes have the same thin border. The chosen one has a frame in the accent color and a check mark. |
| F26. The slogan twice in '90s Retro, a large banner on Home | Partly | The top bar leaves the slogan out on Home. The banner keeps its size, because the owner asked for it a day earlier. |
