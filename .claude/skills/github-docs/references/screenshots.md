# Screenshots and visual evidence

Use real screenshots whenever the application has a visual interface (web, desktop, mobile, or rich TUI) and you can inspect existing captures or run the app to capture them. Accurate screenshots reduce reading, prove the UI works, and help readers verify steps fast.

## Targets by complexity tier

| Tier | Target real screenshots | What to cover |
|---|---|---|
| `simple` | 1–2 | Hero view or primary CLI/TUI output showing the core result |
| `standard` | 3–6+ | Main view, primary workflow, key configuration/settings screen, important modal or result state |
| `comprehensive` | 6–12+ | Hero overview, navigation/layout, each major workflow, settings/admin screens, security/auth view, diagnostics/status |
| `user-guide` | As needed per procedure | One screenshot (or explicitly documented pending capture) for each screen where readers must locate controls |

Headless libraries and pure non-interactive APIs need zero UI screenshots; use concise code examples and Mermaid architecture/sequence diagrams instead.

## Workflow: real screenshots first

1. **Inventory existing captures.** Check `docs/images/`, `screenshots/`, `assets/`, `public/`, and user attachments (`discover.py` lists candidates). Reuse only captures that match the current UI and labels; delete or flag stale ones.
2. **Capture live screens whenever runnable.** If the app can be started or rendered locally (dev server, preview build, Docker Compose, Storybook, Electron/Tauri window, or CLI/TUI terminal), capture real screenshots using available tooling:
   - **Web apps:** browser automation tool, Playwright (`page.screenshot`), Puppeteer, or headless Chromium (`--headless=new --screenshot=...`).
   - **Component libraries:** Storybook stories or an isolated preview route.
   - **Desktop apps:** OS window capture or framework screenshot harness.
   - **CLI / rich TUI:** terminal PNG/SVG renderer (for example `rich`, `freeze`, or `vhs`) — prefer PNG output for crisp compatibility on GitHub.
3. **Seed realistic, safe state.** Show populated data (never blank loading spinners or empty error boxes unless documenting those states). Use clearly synthetic names, emails (`alex@example.com`), and placeholders.
4. **Capture settings and hygiene.**
   - Desktop viewport: `1280x800` or `1440x900` (use `deviceScaleFactor: 2` when supported for crisp Retina rendering).
   - Mobile/responsive view (only when relevant): `390x844`.
   - Wait for fonts, images, and network requests to settle before snapping. Disable animations if they cause mid-transition blur.
   - Save PNG (preferred for crisp UI text) or WebP in `docs/images/` (or `assets/` for `simple` README-only repos). Use descriptive kebab-case filenames (`settings-network.png`, `dashboard-overview.png`).
   - Keep file sizes reasonable (compress oversized PNGs when needed) without blurring text.
5. **Redact before saving.** Replace or mask API keys, tokens, passwords, session cookies, private emails, internal hostnames, public IPs, and personal filesystem paths (`<redacted>` or synthetic seed values).
6. **Visually inspect every capture.** Open each saved image to verify no clipped text, broken styles, console error overlays, cookie banners, scrollbars hiding content, or leaked secrets. Re-capture any defective screen.
7. **Clean up.** Stop temporary dev servers or containers, remove temporary seed databases/profiles, and leave the repo free of scratch files.

## Markdown format

- Always include descriptive alt text of four or more words: `![Beacon network settings showing local bind port](images/settings-network.png)`.
- In `comprehensive`, follow every content figure on the next line with an italic unnumbered caption: `*Figure: Network settings screen with safe defaults.*`.
- In `user-guide`, follow every content figure with an italic numbered caption: `*Figure 2.1: Network settings screen with safe defaults.*` (`docs_tool.py sync --profile user-guide` maintains numbering).
- In `simple` and `standard`, captions are encouraged whenever multiple screenshots appear on one page and use `*Figure: ...*` style if present.
- Record pending or blocked captures in `docs/images/SHOTLIST.md` (`simple`: `assets/SHOTLIST.md` or `images/SHOTLIST.md`) with a non-empty `Blocker` column explaining why live capture was impossible.

## Fallback: when live capture is genuinely impossible

Only fall back when the app cannot be run or captured in the current environment (for example: hardware- or NAS-only UI such as Unraid, missing private backend/credentials, proprietary OS dependency, or no browser/display runtime):

1. Record the exact blocker and capture instructions in `docs/images/SHOTLIST.md` (figure, target filename, screen/state to show, redaction checklist, status `Pending`, and why it could not be captured).
2. Use Mermaid diagrams for architecture, data flow, and decision paths.
3. Build a source-gated stamped SVG illustration (`docs_tool.py figure ...-illustration.svg --source "<file:line>" --field "<Label>=<Value>|<Note>"`) **only** when a screen schematic helps the reader locate controls discovered in source code.
4. Keep the visible stamp `Illustration, not a live screenshot` inside the SVG and in its caption. Never use stock images, clipart, AI-generated mockups pretending to be the app, or unsourced screenshots.
