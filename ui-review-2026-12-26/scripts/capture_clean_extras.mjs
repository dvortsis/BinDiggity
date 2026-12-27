#!/usr/bin/env node
/**
 * Clean supplemental capture pass (no stuck context menu!) covering:
 * 1. Opened-part page opened from the right-click menu ("Open in grid view" -> Sender)
 * 2. Real WebM Video Player
 * 3. Clean Archive Details & Passwords pane
 * 4. Clean Sets / Set Inspector
 * 5. Real UI-enqueued Download in Queue + Tray row above footer (NZB export)
 */

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const CHROME_PATH = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

class CDP {
  constructor(ws) {
    this.ws = ws; this.nextId = 1; this.pending = new Map();
    ws.addEventListener("message", (ev) => {
      const m = JSON.parse(ev.data);
      if (m.id && this.pending.has(m.id)) {
        const { res, rej } = this.pending.get(m.id);
        this.pending.delete(m.id);
        m.error ? rej(new Error(m.error.message)) : res(m.result);
      }
    });
  }
  static async connect(url) {
    const ws = new WebSocket(url);
    await new Promise((r, j) => { ws.addEventListener("open", r, { once: true }); ws.addEventListener("error", j, { once: true }); });
    return new CDP(ws);
  }
  send(method, params = {}, sid = undefined) {
    const id = this.nextId++;
    return new Promise((res, rej) => {
      this.pending.set(id, { res, rej });
      this.ws.send(JSON.stringify({ id, method, params, ...(sid ? { sessionId: sid } : {}) }));
    });
  }
  async eval(sid, expr) {
    const r = await this.send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true }, sid);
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
  proc.kill(); throw new Error("Chrome timeout");
}

function killProc(p) {
  if (!p || p.exitCode !== null) return;
  try { spawn("taskkill", ["/F", "/T", "/PID", String(p.pid)], { stdio: "ignore" }); } catch {}
}

async function snap(cdp, sid, dir, log, name) {
  await sleep(600);
  await cdp.eval(sid, `new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))`);
  const { data } = await cdp.send("Page.captureScreenshot", { format: "png" }, sid);
  const f = path.join(dir, `${name}.png`);
  fs.writeFileSync(f, Buffer.from(data, "base64"));
  const info = await cdp.eval(sid, `({ h1: document.querySelector('h1')?.textContent?.trim() || '', crumb: document.querySelector('.opened-path, .breadcrumb')?.textContent?.trim() || '' })`);
  log[name] = { file: f, ...info };
  console.log(`[clean] ${name} h1='${info.h1}'`);
}

async function clickEl(cdp, sid, jsExpr) {
  const ok = await cdp.eval(sid, jsExpr);
  await sleep(450);
  return ok;
}

async function main() {
  const scratch = path.join(process.env.TEMP || "", "bindiggity-ui-review-2026-12-26");
  const capturesDir = path.join(scratch, "captures");
  const simReady = JSON.parse(fs.readFileSync(path.join(scratch, "sim", "ready.json"), "utf8"));
  const port = 18932;
  const app = spawn("C:\\src\\Github\\BinDiggity\\target\\release\\bindiggity-app.exe", [], {
    env: {
      ...process.env,
      BINDIGGITY_BIND: `127.0.0.1:${port}`,
      BINDIGGITY_MODE: "loopback",
      BINDIGGITY_DATA_ROOT: path.join(scratch, "root-rich"),
      BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
      BINDIGGITY_STATIC_DIR: "C:\\src\\Github\\BinDiggity\\frontend\\dist",
      BINDIGGITY_MEDIA_WORKER: "C:\\src\\Github\\BinDiggity\\target\\release\\bindiggity-media-worker.exe",
      BINDIGGITY_CA_CERT_FILE: simReady.ca_pem,
      RUST_LOG: "warn",
    },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let chrome, cdp;
  const log = {};
  try {
    for (let i = 0; i < 100; i++) {
      try { if ((await fetch(`http://127.0.0.1:${port}/api/v1/health`)).ok) break; } catch {}
      await sleep(150);
    }
    const nonce = fs.readFileSync(path.join(scratch, "root-rich", "runtime", "bootstrap.nonce"), "utf8").trim();
    chrome = await launchChrome(path.join(scratch, "chrome-profile-clean"));
    cdp = await CDP.connect(chrome.wsUrl);
    const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
    const { sessionId: sid } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
    await cdp.send("Page.enable", {}, sid);
    await cdp.send("Runtime.enable", {}, sid);
    await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: true }, sid);
    await cdp.send("Emulation.setDeviceMetricsOverride", { width: 2250, height: 1260, deviceScaleFactor: 1, mobile: false }, sid);

    await cdp.send("Page.navigate", { url: `http://127.0.0.1:${port}/#bootstrap=${nonce}` }, sid);
    await sleep(1600);

    // Ensure Modern Light
    await clickEl(cdp, sid, `[...document.querySelectorAll('nav button, nav a')].find(e => e.textContent.trim()==='Settings')?.click(), true`);
    await clickEl(cdp, sid, `[...document.querySelectorAll('main button')].find(e => e.textContent.trim()==='Modern')?.click(); [...document.querySelectorAll('main button')].find(e => e.textContent.trim()==='Light')?.click(), true`);
    await clickEl(cdp, sid, `[...document.querySelectorAll('nav button, nav a')].find(e => e.textContent.trim()==='Discover')?.click(), true`);
    await sleep(800);

    // 1. Real UI-enqueued Download -> check Queue!
    const enq = await clickEl(cdp, sid, `(() => {
      const card = document.querySelector('main .result-card, main .item-card, main article');
      if (card) card.dispatchEvent(new MouseEvent('mouseover', { bubbles: true }));
      const dl = document.querySelector('main button[aria-label*="Download" i]');
      if (!dl) return false;
      dl.click();
      return dl.getAttribute('aria-label');
    })()`);
    console.log("UI ENQUEUE:", enq);
    await sleep(800);
    await clickEl(cdp, sid, `[...document.querySelectorAll('nav button, nav a')].find(e => e.textContent.trim()==='Queue')?.click(), true`);
    await sleep(800);
    await snap(cdp, sid, capturesDir, log, "clean-01-queue-real-download");

    // 2. Clean Archive Details & Passwords
    await clickEl(cdp, sid, `[...document.querySelectorAll('nav button, nav a')].find(e => e.textContent.trim()==='Discover')?.click(), true`);
    await sleep(500);
    await clickEl(cdp, sid, `[...document.querySelectorAll('main [role="tab"]')].find(e => e.textContent.includes('Archives'))?.click(), true`);
    await sleep(900);
    await clickEl(cdp, sid, `document.querySelector('main button[aria-label="Details"]')?.click(), true`);
    await sleep(400);
    await clickEl(cdp, sid, `(() => {
      const row = [...document.querySelectorAll('main tr')].find(r => r.textContent.includes('technical-reference-pack-01'));
      if (!row) return false;
      const btn = row.querySelector('button.file-title, button') || row;
      btn.click();
      return row.textContent.slice(0, 60);
    })()`);
    await sleep(800);
    // Also click Show in preview pane via info button if viewer opened!
    await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 }, sid);
    await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape" }, sid);
    await sleep(300);
    await clickEl(cdp, sid, `(() => {
      const row = [...document.querySelectorAll('main tr')].find(r => r.textContent.includes('technical-reference-pack-01'));
      const info = row?.querySelector('button[aria-label*="Details" i], button[aria-label*="Info" i], button[title*="Details" i], button[title*="preview" i]');
      if (info) { info.click(); return 'info-btn'; }
      return 'no-info';
    })()`);
    await sleep(800);
    await snap(cdp, sid, capturesDir, log, "clean-02-archive-details-passwords");

    // 3. Clean Real WebM Video Player (pick a .webm file!)
    await clickEl(cdp, sid, `[...document.querySelectorAll('main [role="tab"]')].find(e => e.textContent.includes('Videos'))?.click(), true`);
    await sleep(800);
    await clickEl(cdp, sid, `document.querySelector('main button[aria-label="Details"]')?.click(), true`);
    await sleep(200);
    const webmClicked = await clickEl(cdp, sid, `(() => {
      const els = [...document.querySelectorAll('main button, main .file-title, main article, main tr')];
      const m = els.find(e => e.textContent.includes('.webm') && e.tagName === 'BUTTON');
      if (m) { m.click(); return m.textContent.slice(0, 60); }
      return false;
    })()`);
    console.log("WEBM CLICKED:", webmClicked);
    await sleep(1400);
    await snap(cdp, sid, capturesDir, log, "clean-03-webm-video-player");
    await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 }, sid);
    await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape" }, sid);
    await sleep(300);

    // 4. Clean Sets / Set Inspector (check Filters / View options for Sets!)
    await clickEl(cdp, sid, `[...document.querySelectorAll('main [role="tab"]')].find(e => e.textContent.includes('Photos'))?.click(), true`);
    await sleep(600);
    const opts = await cdp.eval(sid, `(() => {
      return [...document.querySelectorAll('main button, main select')].map(e => (e.getAttribute('aria-label') || e.textContent || '').replace(/\\s+/g,' ').trim().slice(0, 35)).filter(Boolean).slice(0, 40);
    })()`);
    console.log("DISCOVER CONTROLS:", opts.join(" | "));
    // Open View options popover if present
    await clickEl(cdp, sid, `document.querySelector('main button[aria-label="View options"]')?.click(), true`);
    await sleep(300);
    await snap(cdp, sid, capturesDir, log, "clean-04-view-options-popover");
    await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 }, sid);
    await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape" }, sid);

    // 5. Clean Row Above Footer (Select all -> Export NZB!)
    await clickEl(cdp, sid, `document.querySelector('main input[type="checkbox"]')?.click(), true`);
    await sleep(400);
    await clickEl(cdp, sid, `[...document.querySelectorAll('button')].find(b => b.textContent.includes('Export NZB'))?.click(), true`);
    await sleep(900);
    await snap(cdp, sid, capturesDir, log, "clean-05-tray-row-above-footer");
    await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 }, sid);
    await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape" }, sid);

    // 6. Clean Opened-Part Page from Right-Click Menu!
    await clickEl(cdp, sid, `document.querySelector('main button[aria-label="Details view"]')?.click(), true`);
    await sleep(700);
    const pt = await cdp.eval(sid, `(() => {
      const r = document.querySelector('main table tbody tr')?.getBoundingClientRect();
      return r ? { x: Math.round(r.x + 120), y: Math.round(r.y + r.height/2) } : null;
    })()`);
    if (pt) {
      await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: pt.x, y: pt.y }, sid);
      await cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", x: pt.x, y: pt.y, button: "right", clickCount: 1 }, sid);
      await cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: pt.x, y: pt.y, button: "right", clickCount: 1 }, sid);
      await sleep(300);
      // Click "Open in grid view" then click first submenu option ("Sender ...")!
      await clickEl(cdp, sid, `[...document.querySelectorAll('.context-menu button')].find(b => b.textContent.includes('Open in grid view'))?.click(), true`);
      await sleep(350);
      const sub = await clickEl(cdp, sid, `(() => {
        const menus = [...document.querySelectorAll('.context-menu')];
        const target = menus[menus.length - 1];
        const btn = target && [...target.querySelectorAll('button')].find(b => b.textContent.includes('Sender') || b.textContent.includes('File type'));
        if (btn) { btn.click(); return btn.textContent.trim(); }
        return menus.map(m => m.textContent.slice(0,80));
      })()`);
      console.log("OPENED PART SUB:", sub);
      await sleep(900);
      await snap(cdp, sid, capturesDir, log, "clean-06-opened-part-grid-page");
    }

    fs.writeFileSync(path.join(process.cwd(), "ui-review-2026-12-26", "raw", "telemetry_clean.json"), JSON.stringify(log, null, 2));
    console.log("CLEAN EXTRAS DONE:", Object.keys(log).length);
  } finally {
    cdp?.close();
    killProc(chrome?.proc);
    killProc(app);
  }
}
main().catch((e) => { console.error(e); process.exit(1); });
