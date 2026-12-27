# What became of the 21 proposed rules

`UI_DESIGN_SKILLS_PROPOSED_UPDATES.md` proposes 21 rules for the UI design skills. All 21 are now in the skills, in `.agents/skills/` and as the same text in `.claude/skills/`. Each was then compared with the running app on 2026-12-27, with simulated newsgroups in a Linux build, not in the Windows app. "PR 96" is the visual review of the day before, see `ui-review-2026-12-26/REVIEW.md`.

| # | Rule | In the app |
|---:|---|---|
| 1 | Shortening of names with dots | New. `GroupName` shortens the first parts, keeps similar names apart, and has the full name in its tooltip. |
| 2 | The same number in the same form | New. Rows, tabs and bars share `shortCount`. The large live figures are exact, which the design system now says. |
| 3 | A second line never moves the main figure | New. "+14" stands on a line below, and all numbers of a row share the first line. |
| 4 | The page stays still when a pane opens | PR 96. The file in use keeps its height. |
| 5 | Room in short windows | Partly. Pages leave out their subtitle there. At 1500×840 everything above and below the list takes 31% of the height on Discover (35% before) and 40% on Groups (47% before), where the filters take two lines. |
| 6 | Focus ring as wide as the text | PR 96. |
| 7 | A sample never looks chosen | PR 96. |
| 8 | No mascot as a file type icon | PR 96. |
| 9 | Only active work moves | New. One `ProgressBar` with a pattern for each state. |
| 10 | Steady lines of speed | New. Fixed steps, smoothing, a steady scale, and a number that is the end of the line. |
| 11 | Two kinds of progress | New. "Newsgroup" and "This crawl" are two named bars. |
| 12 | Counts of a part stay in the part | PR 96. |
| 13 | Quiet routine states | PR 96. |
| 14 | One polarity for the whole frame | New for the bottom bar, which was dark in light colors in three skins. The top bar stays dark, and the design system now says why. Open question 1. |
| 15 | Useful tooltips | New. All tooltips have the style of the skin, work with the keyboard, and show labels with values. Not every disabled button says why it is off yet. |
| 16 | Less prose | New on the Groups page and in the list of crawls. Warnings stay in words. The help texts in Settings are unchanged. |
| 17 | Menus close with their page | PR 96. |
| 18 | Honest status | PR 96, and new: a cancelled download says "Download again" and a cancelled crawl "Run again", not "Retry". One part is not followed, see open question 2. |
| 19 | Same order of fields, nothing to filter on the first run | PR 96. |
| 20 | An answer within 100 ms, and safe double clicks | New, see below. |
| 21 | Evidence in reviews | Only for the skills. |

## Response times

Milliseconds from the press to the next picture, two runs each, during a simulated crawl at 2250×1260. The browser drew without a graphics card, so a normal PC should be faster.

| Action | Before | After |
|---|---|---|
| Open Groups | 104, 72 | 80, 72 |
| Open Photos | 192, 136 | 32, 40 |
| Open Videos | 56, 200 | 56, 40 |
| Open Archives | 56, 176 | 40, 32 |
| Open Discover | 128, 216 | 40, 32 |
| Gallery view | 120, 64 | 40, 40 |
| Details view | 88, 104 | 40, 40 |
| Grid view | 176, 152 | 40, 40 |
| Viewer | 208, 240 | 80, 72 |
| Counts | 104, 88 | 72, 72 |
| Preview pane | 160, 128 | 104, 96 |
| Command palette | 176, 160 | 56, 56 |

Everything else that was measured (22 more actions) took 24 to 104 before and 24 to 96 after.

## Open questions for the owner

1. **Dark top bar in light colors.** Kept in four skins as the sign of the skin. The other way is a light top bar with a second version of each logo and scene.
2. **Delete on read-only rules.** Rule 18 says never to show Delete there. The app keeps it on rules that delete downloads, because it is the only way to clear such a rule away. The switch and the exceptions are gone, and a lock says "Read-only".
3. **The global skills library.** The skills here are copies. The library they come from needs the same 21 rules, or a later sync brings back the old text. `.skill-sync.json` is unchanged, so that a sync notices the difference.
