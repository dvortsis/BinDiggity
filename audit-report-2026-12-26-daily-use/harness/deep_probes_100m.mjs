#!/usr/bin/env node
/**
 * Targeted follow-up probes on the 100M-post catalog:
 *  - Exact response shapes for FTS, facets, threaded, playback plan
 *  - Uncached J4 previews DURING active crawl + 2-connection starvation
 *  - Deep Chrome UI scroll (Load more -> multiple pages) + blink/jump/freeze
 *  - 100M-scale Tier A & Tier B backup timing, WAL growth & concurrent browse
 */

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const CHROME_PATH = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const median = (a) => {
  if (!a.length) return null;
  const s = [...a].sort((x, y) => x - y);
  const m = Math.floor(s.length / 2);
  return Number((s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2).toFixed(2));
};

function parseArgs(argv) {
  const out = { root: "", simReady: "", appExe: "", staticDir: "", ffmpeg: "", port: 18082, out: "" };
  for (let i = 2; i < argv.length; i++) {
    const k = argv[i];
    if (k.startsWith("--")) {
      const n = k.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      out[n] = argv[++i];
    }
  }
  out.port = Number(out.port);
  return out;
}

class Api {
  constructor(baseUrl) { this.baseUrl = baseUrl; this.cookie = ""; this.csrf = ""; }
  async bootstrap(nonce) {
    const r = await fetch(`${this.baseUrl}/api/v1/auth/bootstrap`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: this.baseUrl },
      body: JSON.stringify({ nonce }),
    });
    this.cookie = (r.headers.get("set-cookie") || "").split(";")[0];
    const b = await r.json();
    this.csrf = b.csrf_token;
  }
  async req(method, route, body, timeoutMs = 60000) {
    const headers = { Origin: this.baseUrl, Cookie: this.cookie, "X-CSRF-Token": this.csrf };
    if (body !== undefined) headers["Content-Type"] = "application/json";
    const t0 = performance.now();
    try {
      const r = await fetch(`${this.baseUrl}${route}`, {
        method, headers,
        body: body !== undefined ? JSON.stringify(body) : undefined,
        signal: AbortSignal.timeout(timeoutMs),
      });
      const ct = r.headers.get("content-type") || "";
      const data = ct.includes("application/json") ? await r.json() : await r.arrayBuffer();
      return { ok: r.ok, status: r.status, ms: Number((performance.now() - t0).toFixed(1)), data };
    } catch (e) {
      return { ok: false, status: 0, ms: Number((performance.now() - t0).toFixed(1)), error: String(e) };
    }
  }
}

function defaultAst(overrides = {}) {
  return {
    semantic_version: 1,
    content_type: "photos",
    projection: "files",
    scope: { scope: "followed_groups" },
    set_gate: null,
    member_selector: null,
    hierarchy_keys: [],
    sort_keys: [{ field: "post_date_utc", direction: "desc", null_ordering: "unknown_last" }],
    include_singletons_in_sets: true,
    hide_known_incomplete: false,
    evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
    timezone_offset_secs: 0,
    page_size: 100,
    ...overrides,
  };
}

function fileSize(p) { try { return fs.statSync(p).size; } catch { return 0; } }

class Cdp {
  constructor(url) { this.ws = new WebSocket(url); this.id = 1; this.p = new Map(); }
  async open() {
    await new Promise((res, rej) => {
      this.ws.addEventListener("open", res, { once: true });
      this.ws.addEventListener("error", rej, { once: true });
    });
    this.ws.addEventListener("message", (ev) => {
      const m = JSON.parse(ev.data);
      if (m.id && this.p.has(m.id)) {
        const { res, rej } = this.p.get(m.id);
        this.p.delete(m.id);
        if (m.error) rej(new Error(JSON.stringify(m.error)));
        else res(m.result);
      }
    });
  }
  send(method, params = {}, sessionId) {
    const id = this.id++;
    return new Promise((res, rej) => {
      this.p.set(id, { res, rej });
      this.ws.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  }
  async eval(sid, expr) {
    const r = await this.send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true }, sid);
    if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
    return r.result?.value;
  }
  close() { try { this.ws.close(); } catch {} }
}

async function launchChrome(dir) {
  fs.mkdirSync(dir, { recursive: true });
  const pf = path.join(dir, "DevToolsActivePort");
  try { fs.rmSync(pf, { force: true }); } catch {}
  const proc = spawn(CHROME_PATH, [
    "--headless=new", "--disable-gpu", "--no-sandbox", "--disable-dev-shm-usage",
    "--window-size=1440,900", "--remote-debugging-port=0", `--user-data-dir=${dir}`, "about:blank",
  ], { stdio: "ignore" });
  const end = Date.now() + 15000;
  while (Date.now() < end) {
    if (fs.existsSync(pf)) {
      const lines = fs.readFileSync(pf, "utf8").trim().split(/\r?\n/);
      if (lines.length >= 2) return { proc, wsUrl: `ws://127.0.0.1:${lines[0]}${lines[1]}` };
    }
    await sleep(100);
  }
  proc.kill();
  throw new Error("chrome timeout");
}

async function main() {
  const args = parseArgs(process.argv);
  const sim = JSON.parse(fs.readFileSync(args.simReady, "utf8"));
  const baseUrl = `http://127.0.0.1:${args.port}`;
  const out = { started_at: new Date().toISOString(), probes: {} };

  const env = {
    ...process.env,
    BINDIGGITY_BIND: `127.0.0.1:${args.port}`,
    BINDIGGITY_MODE: "loopback",
    BINDIGGITY_DATA_ROOT: args.root,
    BINDIGGITY_CA_CERT_FILE: sim.ca_pem,
    BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
    BINDIGGITY_STATIC_DIR: args.staticDir,
    ...(args.ffmpeg ? { BINDIGGITY_FFMPEG: args.ffmpeg } : {}),
    RUST_LOG: "info",
  };
  const appLogs = [];
  const app = spawn(args.appExe, [], { env, stdio: ["ignore", "pipe", "pipe"] });
  app.stderr.on("data", (d) => appLogs.push(d.toString()));
  app.stdout.on("data", (d) => appLogs.push(d.toString()));

  let chrome, cdp;
  try {
    // Wait for health
    for (let i = 0; i < 120; i++) {
      try {
        const r = await fetch(`${baseUrl}/api/v1/health`);
        if (r.ok) break;
      } catch {}
      await sleep(200);
    }
    const nonce = fs.readFileSync(path.join(args.root, "runtime", "bootstrap.nonce"), "utf8").trim();
    const api = new Api(baseUrl);
    await api.bootstrap(nonce);

    // Ensure providers use current sim ports (and 2 connections for starvation probe)
    await api.req("PUT", "/api/v1/providers/1", {
      name: "sim-primary", host: "127.0.0.1", port: sim.primary_port,
      tls_mode: "implicit_tls", role: "primary", max_connections: 2,
      username: sim.username, password: sim.password,
    });
    await api.req("PUT", "/api/v1/providers/2", {
      name: "sim-fill", host: "127.0.0.1", port: sim.fill_port,
      tls_mode: "implicit_tls", role: "fill", max_connections: 2,
      username: sim.username, password: sim.password,
    });

    // 1. Inspect exact shapes for FTS, facets, threaded, playback/66
    console.error("[deep] 1. query shape & FTS pending probe");
    const fts1 = await api.req("POST", "/api/v1/query", {
      ast: defaultAst({ content_type: "photos", page_size: 100 }),
      search_phrase: "landscape",
    });
    // Poll up to 10s if pending
    let ftsFinal = fts1;
    let ftsPolls = 0;
    const ftsT0 = performance.now();
    while (ftsFinal.ok && ftsFinal.data?.pending && performance.now() - ftsT0 < 15000) {
      await sleep(500);
      ftsPolls++;
      ftsFinal = await api.req("POST", "/api/v1/query", {
        ast: defaultAst({ content_type: "photos", page_size: 100 }),
        search_phrase: "landscape",
      });
    }
    out.probes.fts_landscape = {
      first_ms: fts1.ms,
      first_keys: fts1.ok ? Object.keys(fts1.data || {}) : null,
      first_pending: fts1.data?.pending ?? null,
      first_items: fts1.data?.items?.length ?? null,
      first_total: fts1.data?.total_distinct ?? null,
      polls_until_ready: ftsPolls,
      total_wait_ms: Number((performance.now() - ftsT0).toFixed(1)),
      final_pending: ftsFinal.data?.pending ?? null,
      final_items: ftsFinal.data?.items?.length ?? null,
      final_total: ftsFinal.data?.total_distinct ?? null,
      final_is_exact: ftsFinal.data?.total_is_exact ?? null,
    };

    const fac1 = await api.req("POST", "/api/v1/query/facets", {
      scope: { scope: "followed_groups" },
      content_type: "photos",
      member_selector: null, search_phrase: null, hide_known_incomplete: false,
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000), timezone_offset_secs: 0,
      dimensions: ["sender", "extension"], limit: 50,
    });
    out.probes.facets_sample = {
      status: fac1.status, ms: fac1.ms,
      keys: fac1.ok ? Object.keys(fac1.data || {}) : null,
      pending: fac1.data?.pending ?? null,
      counts: fac1.ok ? Object.fromEntries(Object.entries(fac1.data).map(([k, v]) => [k, Array.isArray(v) ? v.length : v])) : null,
    };

    const thr1 = await api.req("POST", "/api/v1/query/thread-nodes", {
      scope: { scope: "group", value: "2" },
      content_type: "videos",
      member_selector: null, search_phrase: null, hide_known_incomplete: false,
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000), timezone_offset_secs: 0,
      levels: [{ key: "sender", sort_by: "label", direction: "asc" }],
      path: [], within: [],
      leaf_sort_keys: [{ field: "post_date_utc", direction: "desc", null_ordering: "unknown_last" }],
      cursor: null, page_size: 50,
    });
    out.probes.threaded_sample = {
      status: thr1.status, ms: thr1.ms,
      keys: thr1.ok ? Object.keys(thr1.data || {}) : null,
      pending: thr1.data?.pending ?? null,
      branches_len: thr1.data?.branches?.length ?? null,
      leaves_len: thr1.data?.leaves?.length ?? null,
    };

    const pbAvi = await api.req("GET", "/api/v1/playback/66");
    const pbWebm = await api.req("GET", "/api/v1/playback/65");
    out.probes.playback_avi_66 = { status: pbAvi.status, ms: pbAvi.ms, body: pbAvi.data };
    out.probes.playback_webm_65 = { status: pbWebm.status, ms: pbWebm.ms, body: pbWebm.data };

    // 2. Uncached J4 previews DURING active 2-connection crawl
    console.error("[deep] 2. uncached J4 previews under 2-conn crawl");
    await fetch(`http://127.0.0.1:${sim.control_port}/fault`, {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ over_latency_ms: 300 }),
    });
    const jCrawl = await api.req("POST", "/api/v1/jobs", {
      kind: "header_crawl",
      payload: {
        group_name: "alt.binaries.test.crawltarget",
        group_id: "6", epoch_id: "19",
        range_start: 250001, range_end: 290000, confirmed_headers: 40000, chunk_size: 2000,
      },
    });
    await sleep(1500);
    const photoUncached = [];
    for (let id = 13; id <= 24; id++) {
      const r = await api.req("GET", `/api/v1/media/${id}/thumbnail`);
      photoUncached.push({ id, status: r.status, ms: r.ms });
    }
    const vidUncached = [];
    for (let id = 71; id <= 76; id++) {
      const r = await api.req("GET", `/api/v1/media/${id}/thumbnail`);
      vidUncached.push({ id, kind: id % 2 === 0 ? "avi" : "webm", status: r.status, ms: r.ms });
    }
    out.probes.uncached_during_2conn_crawl = {
      crawl_enqueue_status: jCrawl.status,
      photo_thumb_median_ms: median(photoUncached.map((x) => x.ms)),
      photo_thumb_worst_ms: Math.max(...photoUncached.map((x) => x.ms)),
      photo_thumbs: photoUncached,
      video_thumb_median_ms: median(vidUncached.map((x) => x.ms)),
      video_thumb_worst_ms: Math.max(...vidUncached.map((x) => x.ms)),
      video_thumbs: vidUncached,
    };
    await fetch(`http://127.0.0.1:${sim.control_port}/reset`, { method: "POST" });
    if (jCrawl.data?.job_id) await api.req("POST", `/api/v1/jobs/${jCrawl.data.job_id}/pause`);

    // 3. Real Chrome UI deep scroll (Load more) + UI inventory
    console.error("[deep] 3. Chrome deep scroll + UX inventory");
    const chromeDir = path.join(path.dirname(args.root), "chrome-deep");
    chrome = await launchChrome(chromeDir);
    cdp = new Cdp(chrome.wsUrl);
    await cdp.open();
    const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
    await cdp.send("Page.enable", {}, sessionId);
    await cdp.send("Network.enable", {}, sessionId);
    await cdp.send("Runtime.enable", {}, sessionId);
    const [cn, cv] = api.cookie.split("=");
    await cdp.send("Network.setCookie", { name: cn, value: cv, domain: "127.0.0.1", path: "/", httpOnly: true }, sessionId);
    await cdp.send("Page.navigate", { url: baseUrl }, sessionId);
    await sleep(2000);
    await cdp.eval(sessionId, `(() => {
      const btn = [...document.querySelectorAll('button,a,[role="tab"]')].find(e => (e.textContent||'').trim() === 'Photos');
      if (btn) btn.click();
      return !!btn;
    })()`);
    await sleep(2500);
    const deepScroll = await cdp.eval(sessionId, `(async () => {
      let maxRaf = 0, last = performance.now();
      const rafs = [];
      let go = true;
      const tick = (n) => { if (!go) return; const d = n - last; last = n; if (d > maxRaf) maxRaf = d; if (d > 50) rafs.push(Math.round(d)); requestAnimationFrame(tick); };
      requestAnimationFrame(tick);

      const loadMoreClicks = [];
      for (let k = 0; k < 4; k++) {
        const lm = [...document.querySelectorAll('button')].find(b => /Load more|Show more/i.test(b.textContent || ''));
        if (!lm) break;
        const t0 = performance.now();
        lm.click();
        await new Promise(r => setTimeout(r, 1200));
        loadMoreClicks.push(Math.round(performance.now() - t0));
      }

      const scroller = [...document.querySelectorAll('*')].filter(el => {
        const cs = getComputedStyle(el);
        return (cs.overflowY === 'auto' || cs.overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 200;
      }).sort((a,b) => (b.scrollHeight-b.clientHeight)-(a.scrollHeight-a.clientHeight))[0] || document.scrollingElement;

      const startRows = document.querySelectorAll('[role="row"], [role="listitem"], article, .grid-card, .file-row').length;
      const maxScroll = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
      let blank = 0, jumps = 0, muts = 0, lastTop = scroller.scrollTop;
      const obs = new MutationObserver(l => { muts += l.length; });
      obs.observe(scroller, { childList: true, subtree: true });
      for (let i = 0; i <= 30; i++) {
        const frac = i <= 15 ? i / 15 : (30 - i) / 15;
        scroller.scrollTop = Math.round(maxScroll * frac);
        await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)));
        const cur = scroller.scrollTop;
        if (i <= 15 && cur < lastTop - 20) jumps++;
        if (i > 15 && cur > lastTop + 20) jumps++;
        lastTop = cur;
        if ((scroller.innerText || '').trim().length === 0) blank++;
      }
      obs.disconnect();
      go = false;
      const buttons = [...document.querySelectorAll('button')].map(b => (b.textContent||'').trim()).filter(Boolean).slice(0, 60);
      return {
        startRows,
        scrollHeight: scroller.scrollHeight,
        clientHeight: scroller.clientHeight,
        loadMoreClicks,
        mutations: muts,
        blankFrames: blank,
        unexpectedJumps: jumps,
        maxRafGapMs: Math.round(maxRaf),
        rafGapsOver50: rafs.slice(0, 20),
        sampleButtons: buttons,
        bodySnippet: (document.body.innerText || '').slice(0, 600),
      };
    })()`);
    out.probes.deep_ui_scroll = deepScroll;

    // 4. 100M-scale Tier A & Tier B backup (measure WAL + concurrent browse, then delete backup!)
    console.error("[deep] 4. 100M Tier A & Tier B backup");
    const catDb = path.join(args.root, "catalog", "catalog.db");
    const catWal = path.join(args.root, "catalog", "catalog.db-wal");
    const walBefore = fileSize(catWal);
    const tierA = await api.req("POST", "/api/v1/backups", { tier: "tier_a" }, 60000);
    const tierBT0 = performance.now();
    const tierBP = api.req("POST", "/api/v1/backups", { tier: "tier_b" }, 600000);
    const browseDuringBackup = [];
    let backupSettled = false;
    tierBP.finally(() => { backupSettled = true; });
    while (!backupSettled && browseDuringBackup.length < 30) {
      await sleep(2000);
      const b = await api.req("POST", "/api/v1/query", { ast: defaultAst({ content_type: "photos", page_size: 50 }) }, 30000);
      browseDuringBackup.push({ status: b.status, ms: b.ms, wal_mb: Number((fileSize(catWal) / 1e6).toFixed(1)) });
    }
    const tierB = await tierBP;
    const tierBMs = Number((performance.now() - tierBT0).toFixed(1));
    out.probes.backup_100m = {
      tier_a: { status: tierA.status, ms: tierA.ms },
      tier_b: {
        status: tierB.status,
        ms: tierBMs,
        receipt: tierB.ok ? tierB.data?.receipt : tierB.data || tierB.error,
        wal_before_mb: Number((walBefore / 1e6).toFixed(1)),
        wal_after_mb: Number((fileSize(catWal) / 1e6).toFixed(1)),
        db_mb: Number((fileSize(catDb) / 1e6).toFixed(1)),
      },
      browse_during_backup: {
        count: browseDuringBackup.length,
        median_ms: median(browseDuringBackup.map((x) => x.ms)),
        worst_ms: browseDuringBackup.length ? Math.max(...browseDuringBackup.map((x) => x.ms)) : null,
        max_wal_mb: browseDuringBackup.length ? Math.max(...browseDuringBackup.map((x) => x.wal_mb)) : null,
        samples: browseDuringBackup.slice(0, 15),
      },
    };
    // Delete the huge backup file right after measuring
    const rel = tierB.data?.receipt?.rel_path;
    if (rel) {
      try { fs.rmSync(path.join(args.root, "backups", rel), { force: true }); } catch {}
    }

    out.app_log_tail = appLogs.join("").slice(-4000);
  } finally {
    if (cdp) cdp.close();
    if (chrome?.proc) try { chrome.proc.kill(); } catch {}
    try { app.kill(); } catch {}
    fs.writeFileSync(args.out, JSON.stringify(out, null, 2) + "\n", "utf8");
    console.log(JSON.stringify({ ok: true, out: args.out }));
  }
}

main().catch((e) => { console.error(e); process.exit(1); });
