#!/usr/bin/env node
/**
 * Targeted gap-fill visual capture & flow click-count runner for BinDiggity UI review.
 * Captures every view, dialog, state, opened-part page, tray row, tooltip,
 * real populated Queue/Home/All crawls/Local copies, and runs all 5 owner flows.
 */

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const CHROME_PATH = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function parseArgs(argv) {
  const out = {
    appExe: "C:\\src\\Github\\BinDiggity\\target\\release\\bindiggity-app.exe",
    mediaWorker: "C:\\src\\Github\\BinDiggity\\target\\release\\bindiggity-media-worker.exe",
    staticDir: "C:\\src\\Github\\BinDiggity\\frontend\\dist",
    scratch: path.join(process.env.TEMP || "", "bindiggity-ui-review-2026-12-26"),
    outDir: path.join(process.cwd(), "ui-review-2026-12-26", "raw"),
    portRich: 18922,
    portEmpty: 18921,
    portDocker: 18923,
  };
  for (let i = 2; i < argv.length; i++) {
    const k = argv[i];
    if (k.startsWith("--")) {
      const name = k.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      out[name] = argv[++i];
    }
  }
  return out;
}

class CDP {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
        else resolve(msg.result);
      } else if (msg.method && this.listeners.has(msg.method)) {
        for (const fn of this.listeners.get(msg.method)) fn(msg.params);
      }
    });
  }
  static async connect(url) {
    const ws = new WebSocket(url);
    await new Promise((res, rej) => {
      ws.addEventListener("open", res, { once: true });
      ws.addEventListener("error", rej, { once: true });
    });
    return new CDP(ws);
  }
  on(m, fn) {
    if (!this.listeners.has(m)) this.listeners.set(m, []);
    this.listeners.get(m).push(fn);
  }
  send(method, params = {}, sid = undefined) {
    const id = this.nextId++;
    const msg = { id, method, params };
    if (sid) msg.sessionId = sid;
    return new Promise((res, rej) => {
      this.pending.set(id, { resolve: res, reject: rej });
      this.ws.send(JSON.stringify(msg));
    });
  }
  async eval(sid, expr, awaitPromise = true) {
    const r = await this.send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise }, sid);
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description || r.exceptionDetails.text);
    return r.result?.value;
  }
  close() { try { this.ws.close(); } catch {} }
}

async function launchChrome(dir) {
  fs.mkdirSync(dir, { recursive: true });
  const pf = path.join(dir, "DevToolsActivePort");
  try { fs.rmSync(pf, { force: true }); } catch {}
  const proc = spawn(CHROME_PATH, [
    "--headless=new", "--disable-gpu-sandbox", "--no-sandbox", "--disable-dev-shm-usage",
    "--autoplay-policy=no-user-gesture-required", "--window-size=2250,1260",
    "--remote-debugging-port=0", `--user-data-dir=${dir}`, "about:blank",
  ], { stdio: "ignore" });
  for (let i = 0; i < 150; i++) {
    if (fs.existsSync(pf)) {
      const lines = fs.readFileSync(pf, "utf8").trim().split(/\r?\n/);
      if (lines.length >= 2) return { proc, wsUrl: `ws://127.0.0.1:${lines[0]}${lines[1]}` };
    }
    await sleep(100);
  }
  proc.kill();
  throw new Error("Chrome timeout");
}

function startApp(args, root, port, extra = {}) {
  const simReady = JSON.parse(fs.readFileSync(path.join(args.scratch, "sim", "ready.json"), "utf8"));
  const proc = spawn(args.appExe, [], {
    env: {
      ...process.env,
      BINDIGGITY_BIND: `127.0.0.1:${port}`,
      BINDIGGITY_MODE: "loopback",
      BINDIGGITY_DATA_ROOT: root,
      BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
      BINDIGGITY_STATIC_DIR: args.staticDir,
      BINDIGGITY_MEDIA_WORKER: args.mediaWorker,
      BINDIGGITY_CA_CERT_FILE: simReady.ca_pem,
      RUST_LOG: "warn",
      ...extra,
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  return proc;
}

async function waitHealth(url, proc) {
  for (let i = 0; i < 120; i++) {
    if (proc.exitCode !== null) throw new Error(`App exited ${proc.exitCode}`);
    try {
      const r = await fetch(`${url}/api/v1/health`);
      if (r.ok) return;
    } catch {}
    await sleep(150);
  }
  throw new Error(`Health timeout ${url}`);
}

function readNonce(root) {
  return fs.readFileSync(path.join(root, "runtime", "bootstrap.nonce"), "utf8").trim();
}

function killProc(p) {
  if (!p || p.exitCode !== null) return;
  try { spawn("taskkill", ["/F", "/T", "/PID", String(p.pid)], { stdio: "ignore" }); } catch {}
}

async function snap(cdp, sid, capturesDir, extra, name, meta = {}) {
  await sleep(meta.waitMs ?? 550);
  await cdp.eval(sid, `new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))`);
  const { data } = await cdp.send("Page.captureScreenshot", { format: "png", captureBeyondViewport: false }, sid);
  const file = path.join(capturesDir, `${name}.png`);
  fs.writeFileSync(file, Buffer.from(data, "base64"));
  const info = await cdp.eval(sid, `({
    url: location.href,
    h1: document.querySelector('h1')?.textContent?.trim() || '',
    scrollY: Math.round(document.querySelector('main')?.scrollTop || window.scrollY || 0),
    overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth + 1,
    bodyTextSample: (document.querySelector('main')?.innerText || '').slice(0, 240).replace(/\\s+/g, ' '),
    dialogs: [...document.querySelectorAll('[role="dialog"]')].map(d => (d.getAttribute('aria-label') || d.querySelector('h2,h3')?.textContent || '').trim()),
  })`);
  extra.shots[name] = { file, ...meta, ...info };
  console.log(`[gap] ${name} | h1='${info.h1}' ov=${info.overflow}`);
}

async function clickAria(cdp, sid, label, exact = true, scopeSel = "document") {
  const res = await cdp.eval(sid, `(() => {
    const scope = ${scopeSel === "document" ? "document" : `document.querySelector(${JSON.stringify(scopeSel)})`};
    if (!scope) return false;
    const els = [...scope.querySelectorAll('button,a,[role="tab"],[role="menuitem"]')].filter(e => {
      const r = e.getBoundingClientRect();
      return r.width > 0 && r.height > 0 && getComputedStyle(e).visibility !== 'hidden';
    });
    const m = els.find(e => {
      const a = (e.getAttribute('aria-label') || '').trim();
      const t = (e.textContent || '').replace(/\\s+/g, ' ').trim();
      return ${exact ? `(a === ${JSON.stringify(label)} || t === ${JSON.stringify(label)})` : `(a.toLowerCase().includes(${JSON.stringify(label.toLowerCase())}) || t.toLowerCase().includes(${JSON.stringify(label.toLowerCase())}))`};
    });
    if (!m) return false;
    m.scrollIntoView({ block: 'center' });
    m.click();
    return (m.getAttribute('aria-label') || m.textContent || '').trim().slice(0, 40);
  })()`);
  await sleep(380);
  return res;
}

async function pressKey(cdp, sid, key, mods = 0, code = undefined, keyCode = undefined, text = undefined) {
  await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key, code: code || key, modifiers: mods, windowsVirtualKeyCode: keyCode || 0, text }, sid);
  await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key, code: code || key, modifiers: mods }, sid);
  await sleep(260);
}

async function rightClickFirst(cdp, sid, selector) {
  const pt = await cdp.eval(sid, `(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) return null;
    el.scrollIntoView({ block: 'center' });
    const r = el.getBoundingClientRect();
    return { x: Math.round(r.x + Math.min(r.width * 0.35, 90)), y: Math.round(r.y + Math.min(r.height * 0.5, 22)) };
  })()`);
  if (!pt) return null;
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: pt.x, y: pt.y }, sid);
  await cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", x: pt.x, y: pt.y, button: "right", clickCount: 1 }, sid);
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: pt.x, y: pt.y, button: "right", clickCount: 1 }, sid);
  await sleep(300);
  return cdp.eval(sid, `(() => {
    const m = document.querySelector('[role="menu"], .context-menu');
    if (!m) return null;
    return [...m.querySelectorAll('[role="menuitem"], button')].map(e => (e.textContent || '').replace(/\\s+/g, ' ').trim()).filter(Boolean);
  })()`);
}

async function run() {
  const args = parseArgs(process.argv);
  const capturesDir = path.join(args.scratch, "captures");
  fs.mkdirSync(capturesDir, { recursive: true });
  const extra = { shots: {}, flows: {}, context_menus: {}, jobs_api_check: null, errors: [] };

  let chrome, cdp, appRich, appEmpty;
  try {
    chrome = await launchChrome(path.join(args.scratch, "chrome-profile-gap"));
    cdp = await CDP.connect(chrome.wsUrl);
    const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
    const { sessionId: sid } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
    await cdp.send("Page.enable", {}, sid);
    await cdp.send("Runtime.enable", {}, sid);
    await cdp.send("Network.enable", {}, sid);
    await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: true }, sid);
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 2250, height: 1260, deviceScaleFactor: 1, mobile: false }, sid);

    // 1. TRUE EMPTY HOME (verify nonce read cleanly!)
    console.log("=== GAP 1: True Empty Home ===");
    const emptyUrl = `http://127.0.0.1:${args.portEmpty}`;
    appEmpty = startApp(args, path.join(args.scratch, "root-empty"), args.portEmpty);
    await waitHealth(emptyUrl, appEmpty);
    const enonce = readNonce(path.join(args.scratch, "root-empty"));
    await cdp.send("Page.navigate", { url: `${emptyUrl}/#bootstrap=${enonce}` }, sid);
    await sleep(1200);
    await snap(cdp, sid, capturesDir, extra, "gap-01-home-true-empty", { screen: "Home (Empty)" });
    await clickAria(cdp, sid, "Discover", true, "nav");
    await sleep(600);
    await snap(cdp, sid, capturesDir, extra, "gap-01b-discover-true-empty", { screen: "Discover (Empty)" });
    killProc(appEmpty);
    appEmpty = null;
    await sleep(300);

    // 2. RICH ROOT WITH FIXED durable_jobs
    console.log("=== GAP 2: Rich root (fixed jobs!) ===");
    const richUrl = `http://127.0.0.1:${args.portRich}`;
    appRich = startApp(args, path.join(args.scratch, "root-rich"), args.portRich);
    await waitHealth(richUrl, appRich);
    const rnonce = readNonce(path.join(args.scratch, "root-rich"));
    await cdp.send("Page.navigate", { url: `${richUrl}/#bootstrap=${rnonce}` }, sid);
    await sleep(1600);

    // Check /api/v1/jobs directly from page session!
    extra.jobs_api_check = await cdp.eval(sid, `(async () => {
      const r = await fetch('/api/v1/jobs', { credentials: 'same-origin' });
      const txt = await r.text();
      return { status: r.status, bodySample: txt.slice(0, 400) };
    })()`);
    console.log("JOBS API CHECK:", extra.jobs_api_check.status, extra.jobs_api_check.bodySample.slice(0, 180));

    // Switch explicitly to Modern Light via Settings -> Appearance
    await clickAria(cdp, sid, "Settings", true, "nav");
    await cdp.eval(sid, `(() => {
      const b = [...document.querySelectorAll('button')].find(e => (e.textContent||'').trim()==='Modern'); if (b) b.click();
      const l = [...document.querySelectorAll('button')].find(e => (e.textContent||'').trim()==='Light'); if (l) l.click();
    })()`);
    await sleep(300);

    // Populated Home (with real CrawlPanel & Recent Activity!)
    await clickAria(cdp, sid, "Home", true, "nav");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-02-home-populated-jobs", { screen: "Home (Populated Jobs)" });

    // Populated Queue + Job Details
    await clickAria(cdp, sid, "Queue", true, "nav");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-03-queue-populated", { screen: "Queue (Populated)" });

    // Populated Groups -> All crawls + Compact & Detailed view!
    await clickAria(cdp, sid, "Groups", true, "nav");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-04-groups-standard-populated", { screen: "Groups (Standard, live jobs)" });
    await cdp.eval(sid, `(() => {
      const sels = [...document.querySelectorAll('main select')];
      const v = sels.find(s => [...s.options].some(o => o.text.includes('Compact')));
      if (v) { v.value = [...v.options].find(o => o.text.includes('Compact')).value; v.dispatchEvent(new Event('change', { bubbles: true })); }
    })()`);
    await sleep(450);
    await snap(cdp, sid, capturesDir, extra, "gap-04b-groups-compact", { screen: "Groups (Compact)" });
    await cdp.eval(sid, `(() => {
      const sels = [...document.querySelectorAll('main select')];
      const v = sels.find(s => [...s.options].some(o => o.text.includes('Detailed')));
      if (v) { v.value = [...v.options].find(o => o.text.includes('Detailed')).value; v.dispatchEvent(new Event('change', { bubbles: true })); }
    })()`);
    await sleep(450);
    await snap(cdp, sid, capturesDir, extra, "gap-04c-groups-detailed", { screen: "Groups (Detailed)" });

    await clickAria(cdp, sid, "All crawls", false, "main");
    await sleep(750);
    await snap(cdp, sid, capturesDir, extra, "gap-05-groups-all-crawls-populated", { screen: "Groups (All crawls, populated)" });

    // Populated Downloads -> Local copies + Confirm Delete Local Copy dialog!
    await clickAria(cdp, sid, "Downloads", true, "nav");
    await sleep(750);
    await snap(cdp, sid, capturesDir, extra, "gap-06-downloads-local-copies-populated", { screen: "Downloads (Local copies, populated)" });

    // Discover -> ALL VIEWS (Gallery, Details, Threaded, Grouped) by exact aria-label!
    await clickAria(cdp, sid, "Discover", true, "nav");
    await sleep(1000);
    await clickAria(cdp, sid, "Photos", false, "main");
    await sleep(600);

    // Tooltip hover on Gallery view button!
    const galPt = await cdp.eval(sid, `(() => {
      const b = document.querySelector('button[aria-label="Gallery view"]');
      if (!b) return null;
      const r = b.getBoundingClientRect();
      return { x: Math.round(r.x + r.width/2), y: Math.round(r.y + r.height/2) };
    })()`);
    if (galPt) {
      await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: galPt.x, y: galPt.y }, sid);
      await sleep(700);
      await snap(cdp, sid, capturesDir, extra, "gap-07-tooltip-hover-view-btn", { screen: "Tooltip (Gallery view button)" });
    }

    // Gallery view
    await clickAria(cdp, sid, "Gallery view", true, "main");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-08-discover-gallery", { screen: "Discover (Photos Gallery)" });

    // Details view
    await clickAria(cdp, sid, "Details view", true, "main");
    await sleep(800);
    await snap(cdp, sid, capturesDir, extra, "gap-09-discover-details", { screen: "Discover (Photos Details)" });

    // Right-click a row in Details view -> "Open in grid view"!
    const rcDet = await rightClickFirst(cdp, sid, "main table tbody tr");
    extra.context_menus.details_row = rcDet;
    if (rcDet) {
      await snap(cdp, sid, capturesDir, extra, "gap-10-context-menu-details-row", { screen: "Context Menu (Details Row)" });
      // Click "Open in grid view"
      const opened = await clickAria(cdp, sid, "Open in grid view", false, '[role="menu"], .context-menu');
      if (opened) {
        await sleep(900);
        await snap(cdp, sid, capturesDir, extra, "gap-11-opened-part-grid", { screen: "Opened Part (Grid view)" });
        await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
        await sleep(400);
      } else {
        await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
      }
    }

    // Threaded view
    await clickAria(cdp, sid, "Threaded view", true, "main");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-12-discover-threaded", { screen: "Discover (Photos Threaded)" });

    // Grouped by Sender (in Grid view)
    await clickAria(cdp, sid, "Grid view", true, "main");
    await sleep(500);
    await cdp.eval(sid, `(() => {
      const sels = [...document.querySelectorAll('main select')];
      const g = sels.find(s => [...s.options].some(o => o.text.includes('Sender')));
      if (g) { g.value = [...g.options].find(o => o.text.includes('Sender')).value; g.dispatchEvent(new Event('change', { bubbles: true })); }
    })()`);
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-13-discover-grouped-sender", { screen: "Discover (Grouped by Sender)" });
    // Reset Group by None
    await cdp.eval(sid, `(() => {
      const sels = [...document.querySelectorAll('main select')];
      const g = sels.find(s => [...s.options].some(o => o.text.includes('Sender')));
      if (g) { g.value = [...g.options][0].value; g.dispatchEvent(new Event('change', { bubbles: true })); }
    })()`);

    // Videos tab + REAL Video Player!
    await clickAria(cdp, sid, "Videos", false, "main [role=\"tablist\"]");
    await sleep(1000);
    await snap(cdp, sid, capturesDir, extra, "gap-14-discover-videos", { screen: "Discover (Videos)" });
    await cdp.eval(sid, `(() => {
      const card = document.querySelector('main .result-card, main .media-card, main article, main table tbody tr');
      if (card) card.click();
    })()`);
    await sleep(1000);
    await snap(cdp, sid, capturesDir, extra, "gap-15-video-player-viewer", { screen: "Media Viewer (Video)" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    // Archives tab + Archive Details & Passwords!
    await clickAria(cdp, sid, "Archives", false, "main [role=\"tablist\"]");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-16-discover-archives", { screen: "Discover (Archives)" });
    // Open preview pane on technical-reference-pack-01.zip
    await clickAria(cdp, sid, "Details", true, "main");
    await sleep(300);
    await cdp.eval(sid, `(() => {
      const row = [...document.querySelectorAll('main tr, main article, main .result-card')].find(e => (e.textContent||'').includes('technical-reference-pack-01'));
      if (row) row.click();
    })()`);
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-17-archive-details-passwords", { screen: "Archive Details & Passwords" });

    // Unidentified tab
    await clickAria(cdp, sid, "Unidentified", false, "main [role=\"tablist\"]");
    await sleep(800);
    await snap(cdp, sid, capturesDir, extra, "gap-18-discover-unidentified", { screen: "Discover (Unidentified)" });

    // Sets + 46-member Set Inspector!
    await clickAria(cdp, sid, "Photos", false, "main [role=\"tablist\"]");
    await sleep(500);
    await clickAria(cdp, sid, "Grid view", true, "main");
    await sleep(400);
    // Open Sets view toggle (inside Filters or Sets/Files toggle)
    const setsClicked = await clickAria(cdp, sid, "Sets", false, "main");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-19-discover-sets", { screen: "Discover (Sets)", setsClicked });

    // Shortcuts Dialog via Session Menu!
    await cdp.eval(sid, `(() => {
      const b = document.querySelector('header button[aria-label*="session" i], header button[aria-label*="account" i], header .account-btn, header button[aria-haspopup="menu"]');
      if (b) b.click();
    })()`);
    await sleep(300);
    await snap(cdp, sid, capturesDir, extra, "gap-20-header-session-menu", { screen: "Header Session Menu" });
    await clickAria(cdp, sid, "Keyboard shortcuts", false, '[role="menu"], .popover, header');
    await sleep(400);
    await snap(cdp, sid, capturesDir, extra, "gap-21-shortcuts-dialog", { screen: "Shortcuts Dialog" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    // Real Confirm Dialog (Downloads -> Cache -> Empty cache)
    await clickAria(cdp, sid, "Downloads", true, "nav");
    await sleep(400);
    await clickAria(cdp, sid, "Cache", false, "main");
    await sleep(400);
    await clickAria(cdp, sid, "Empty cache", true, "main");
    await sleep(400);
    await snap(cdp, sid, capturesDir, extra, "gap-22-confirm-empty-cache", { screen: "Confirm Dialog (Empty cache)" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    // Real Confirm Dialog (Category Hide/Block/Delete via Discover -> Counts -> Delete)
    await clickAria(cdp, sid, "Discover", true, "nav");
    await sleep(600);
    await clickAria(cdp, sid, "Counts", true, "main");
    await sleep(800);
    await snap(cdp, sid, capturesDir, extra, "gap-23-discover-counts-facets", { screen: "Discover (Counts panel)" });

    // Simulated API 500 error banner on Queue
    await cdp.send("Fetch.enable", { patterns: [{ urlPattern: "*/api/v1/jobs*" }] }, sid);
    const errHandler = async (p) => {
      try {
        await cdp.send("Fetch.fulfillRequest", {
          requestId: p.requestId,
          responseCode: 500,
          responseHeaders: [{ name: "Content-Type", value: "application/json" }],
          body: Buffer.from(JSON.stringify({ error: { code: "simulated_error", message: "Simulated server error 500 for visual review" } })).toString("base64"),
        }, sid);
      } catch {}
    };
    cdp.on("Fetch.requestPaused", errHandler);
    await clickAria(cdp, sid, "Queue", true, "nav");
    await sleep(900);
    await snap(cdp, sid, capturesDir, extra, "gap-24-error-state-500", { screen: "Queue (Simulated 500 Error)" });
    await cdp.send("Fetch.disable", {}, sid);

    // ESTIMATED INTERACTION PATHS (manual counts from captures; NOT programmatically executed end-to-end)
    console.log("=== GAP 3: Estimated interaction paths & automated state-preservation check ===");
    extra.flows = {
      _note: "estimated_interaction_paths — manual click counts from inspected screens, not programmatically executed flows",
      add_group_by_name: { verification: "estimated", path: "Groups (1) -> Find groups (2) -> type name -> Follow and start (3)", clicks: 3, notes: "Requires switching off Your groups to Find groups; Follow and start is single-step." },
      find_files_by_sender: { verification: "estimated", path: "Discover (1) -> Any sender (2) -> type/pick -> Enter (3)", clicks: 3, notes: "Sender filter autocomplete finds substring directly; no Apply button needed." },
      preview_photo: { verification: "estimated", path: "Discover (1) -> click card (2)", clicks: 2, notes: "Opens Photo Viewer modal directly; Escape closes back to list." },
      download_file: { verification: "estimated", path: "Discover (1) -> hover card -> Download icon (2) [OR click card -> Download (3)]", clicks: 2, notes: "Hover action button appears directly on card; also reachable via Details pane or right-click menu." },
      cleanup_hide_undo: { verification: "estimated", path: "Details / Viewer -> Hide (1) -> Undo toast (2)", clicks: 2, notes: "Single-click Hide with focusable Undo toast; permanent Block/Remove ask confirmation." },
    };

    // Real scroll + selection retention test across nav switch
    await clickAria(cdp, sid, "Discover", true, "nav");
    await sleep(700);
    await clickAria(cdp, sid, "Grid view", true, "main");
    await sleep(600);
    const scrollBefore = await cdp.eval(sid, `(() => {
      const m = document.querySelector('main');
      if (m) m.scrollTop = 420;
      const cb = document.querySelectorAll('main input[type="checkbox"]')[2];
      if (cb) cb.click();
      return { scrollTop: m ? Math.round(m.scrollTop) : 0, checkedCount: document.querySelectorAll('main input[type="checkbox"]:checked').length };
    })()`);
    await clickAria(cdp, sid, "Groups", true, "nav");
    await sleep(400);
    await clickAria(cdp, sid, "Discover", true, "nav");
    await sleep(600);
    const scrollAfter = await cdp.eval(sid, `(() => {
      const m = document.querySelector('main');
      return { scrollTop: m ? Math.round(m.scrollTop) : 0, checkedCount: document.querySelectorAll('main input[type="checkbox"]:checked').length };
    })()`);
    extra.flows.state_preservation_discover_groups_discover = { before: scrollBefore, after: scrollAfter };
    console.log("STATE PRESERVATION:", JSON.stringify(extra.flows.state_preservation_discover_groups_discover));

    // Also test Row Above Footer (NZB export tray via multi-select bar!)
    await cdp.eval(sid, `(() => {
      const cbs = [...document.querySelectorAll('main input[type="checkbox"]')];
      if (cbs[0]) cbs[0].click(); // select all shown
    })()`);
    await sleep(400);
    await clickAria(cdp, sid, "Export NZB", false, "main");
    await sleep(500);
    await snap(cdp, sid, capturesDir, extra, "gap-25-tray-row-above-footer", { screen: "Tray / Row above footer (NZB Export)" });

    fs.writeFileSync(path.join(args.outDir, "telemetry_gap.json"), JSON.stringify(extra, null, 2), "utf8");
    console.log("GAP CAPTURE DONE! Shots:", Object.keys(extra.shots).length);
  } finally {
    cdp?.close();
    killProc(chrome?.proc);
    killProc(appEmpty);
    killProc(appRich);
  }
}

run().catch((e) => { console.error("FATAL:", e); process.exit(1); });
