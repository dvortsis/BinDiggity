# Principles and Wording

When two principles compete, the **higher-numbered priority (1 first)** wins.

## 10 core principles

1. **Content first.** The frame is quiet and the content gets the space. Controls that are rarely used wait behind one click. Brand pictures never stand among results.
2. **Show only what is true.** Every number, bar, and state comes from something the app actually measured. When the total is unknown, show no percent. An estimate gets a `~`.
3. **Status only when it is news.** Everything being fine needs no badge. "Completed" is plain text. A colored badge means someone should look.
4. **Undo beats asking.** For reversible actions, do it at once and offer Undo for 8 seconds. Ask before anything is lost for good — and also when clearing unfinished/running work or starting costly bulk operations (see [behavior-and-states.md](behavior-and-states.md)).
5. **Nothing jumps.** Reserve the place of what is still loading. Keep scroll position, selection, and the item under the pointer when the page changes.
6. **Answer within 100 ms.** Each click changes something at once, even when the work takes longer.
7. **One way to do it, several ways to reach it.** The button in the row, the right-click menu, and the command palette run the same code, ask the same question, and are disabled for the same reason.
8. **Same place, same look, same word** for the same thing on every page and in every skin.
9. **A skin changes the clothes, not the body.** Order, labels, target sizes, and behavior are equal in all skins.
10. **Dense but calm.** Line up numbers and columns, separate with space and thin lines, and use color for meaning. Don't put a card around everything: lists are rows with lines between them.

## One main action

- Each area has **at most one** filled button (`.primary-btn`). Everything else is outlined, quiet (`.quiet-btn`), or a link (`.link-button`).
- A destructive button is outlined until it is the answer to a confirmation question; only then is it filled.

## What to avoid

- Cards inside cards, a row of equal cards for everything, or a dashboard of numbers nobody uses.
- A badge, icon, or color on every row that says the same thing everywhere.
- Helper text that repeats what the control already says.
- Blur (`backdrop-filter`) on repeated elements or behind dialogs — it cost up to 100 ms per click in upstream testing.
- Motion without a reason. Only running work moves.
- A toast for a result the page already shows (use `status` for announcements/bottom bar/bell log; reserve toast for Undo).

## Wording rules

- **Sentence case everywhere:** "Save search", not "Save Search". Skins may draw capitals visually via CSS.
- **Short, plain words**, and the same word for the same thing on every page. Write down the app's nouns and verbs before coding.
- **Buttons say what happens:** "Copy 9 items", "Stop", "Try again" — never "OK", "Submit", or "Yes".
- **`…` suffix** means a question or form comes next (e.g., `"Delete…"`, `"New saved search…"`).
- **Errors say what happened, then what to do:** "The folder is full. Free some space, then try again." No error codes, no "Oops", no blame.
- **Empty states** explain what belongs here and how to create the first item, with a button. "No matching results" offers to clear filters.
- **Say what stays** when something is removed or cleared: "Copies on this device stay."
- **Numbers:** "1 item", "2 items" (`plural()`). `~` before an estimate. `–` (en dash) for nothing measured, not `0`.
- **Times:** relative age ("5 min ago") in lists; exact timestamp in the tooltip (`formatTime()`).
- No internal code names, no exclamation marks, no promotional copy inside the app.
- Read every page once and delete any sentence nobody would miss.

## Words for taking away (strict vocabulary)

Each kind of taking away has **one** word. **Never use "Discard"** — it is ambiguous across these meanings.

| Word | Meaning | Example |
|---|---|---|
| **Delete** | Erases for good. Button or question states what and how much | "Delete 3 files" |
| **Remove** | Takes one thing out of something that stays | A part of a rule, a filter, a source |
| **Clear** | Empties a list or filters. Always state that underlying files stay | "Clear from list", "Clear all" |
| **Deselect / Deselect all** | Takes the check mark off (replaces older "Clear selection") | Selection bar |
| **Undo changes** | Reverts a modified form back to what was saved | Changed rule/form |
| **Cancel** | Stops unfinished work, or leaves a dialog without changing anything | Dialog / running export |
| **Dismiss** | Closes a message | Undo toast |
