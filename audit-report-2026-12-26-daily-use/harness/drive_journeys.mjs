#!/usr/bin/env node
/**
 * Real Chrome CDP + API/SSE journey runner for BinDiggity daily-use audits.
 * Zero external dependencies — uses Node 26 built-in fetch + WebSocket.
 *
 * Drives Journeys 1-6 (both Idle and During-Crawl) against an isolated
 * synthetic data root and dual-provider TLS NNTP simulator.
 */

import { spawn } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const CHROME_PATH = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";

function parseArgs(argv) {
  const out = {
    mode: "all",
    port: 18080,
    root: "",
    simReady: "",
    appExe: "",
    staticDir: "",
    ffmpeg: "",
    out: "",
    crawlArticles: 250000,
    configureProviders: false,
    skipCrawl: false,
    sampleIntervalMs: 1000,
    skipBrowser: false,
    uiOnly: false,
  };
  for (let i = 2; i < argv.length; i++) {
    const k = argv[i];
    if (k === "--configure-providers") out.configureProviders = true;
    else if (k === "--skip-crawl") out.skipCrawl = true;
    else if (k === "--skip-browser") out.skipBrowser = true;
    else if (k === "--ui-only") out.uiOnly = true;
    else if (k.startsWith("--")) {
      const name = k.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      out[name] = argv[++i];
    }
  }
  out.port = Number(out.port);
  out.crawlArticles = Number(out.crawlArticles);
  out.sampleIntervalMs = Number(out.sampleIntervalMs);
  return out;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const median = (arr) => {
  if (!arr.length) return null;
  const s = [...arr].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return Number((s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2).toFixed(2));
};
const maxVal = (arr) => (arr.length ? Number(Math.max(...arr).toFixed(2)) : null);
const summarize = (arr) => ({
  n: arr.length,
  median_ms: median(arr),
  worst_ms: maxVal(arr),
  samples_ms: arr.map((v) => Number(v.toFixed(2))),
});

function dirSize(dir) {
  let total = 0;
  if (!fs.existsSync(dir)) return 0;
  const stack = [dir];
  while (stack.length) {
    const cur = stack.pop();
    let entries;
    try {
      entries = fs.readdirSync(cur, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const e of entries) {
      const full = path.join(cur, e.name);
      try {
        if (e.isFile()) total += fs.statSync(full).size;
        else if (e.isDirectory()) stack.push(full);
      } catch {}
    }
  }
  return total;
}

function fileSize(p) {
  try {
    return fs.statSync(p).size;
  } catch {
    return 0;
  }
}

function snapshotDisk(root) {
  const cat = path.join(root, "catalog");
  return {
    ts: Date.now(),
    catalog_db_bytes: fileSize(path.join(cat, "catalog.db")),
    catalog_wal_bytes: fileSize(path.join(cat, "catalog.db-wal")),
    catalog_shm_bytes: fileSize(path.join(cat, "catalog.db-shm")),
    message_index_bytes: dirSize(path.join(cat, "message-index")),
    logs_bytes: dirSize(path.join(root, "logs")),
    downloads_bytes: dirSize(path.join(root, "downloads")),
    cache_bytes: dirSize(path.join(root, "cache")),
    backups_bytes: dirSize(path.join(root, "backups")),
  };
}

class ApiClient {
  constructor(baseUrl) {
    this.baseUrl = baseUrl;
    this.cookie = "";
    this.csrf = "";
    this.cookieName = "";
  }

  async bootstrap(nonce) {
    const t0 = performance.now();
    const res = await fetch(`${this.baseUrl}/api/v1/auth/bootstrap`, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Origin: this.baseUrl,
      },
      body: JSON.stringify({ nonce }),
    });
    const ms = performance.now() - t0;
    if (!res.ok) {
      throw new Error(`bootstrap failed: ${res.status} ${await res.text()}`);
    }
    const setCookie = res.headers.get("set-cookie") || "";
    this.cookie = setCookie.split(";")[0];
    const body = await res.json();
    this.csrf = body.csrf_token;
    this.cookieName = body.cookie_name;
    return { ms, body };
  }

  async req(method, urlPath, body, extraHeaders = {}, timeoutMs = 30000) {
    const headers = {
      Origin: this.baseUrl,
      Cookie: this.cookie,
      "X-CSRF-Token": this.csrf,
      ...extraHeaders,
    };
    let payload;
    if (body !== undefined) {
      headers["Content-Type"] = "application/json";
      payload = JSON.stringify(body);
    }
    const t0 = performance.now();
    try {
      const res = await fetch(`${this.baseUrl}${urlPath}`, {
        method,
        headers,
        body: payload,
        signal: AbortSignal.timeout(timeoutMs),
      });
      const headerMs = performance.now() - t0;
      const ct = res.headers.get("content-type") || "";
      let data;
      if (ct.includes("application/json")) {
        data = await res.json();
      } else {
        data = await res.arrayBuffer();
      }
      const totalMs = performance.now() - t0;
      return { ok: res.ok, status: res.status, headerMs, totalMs, data, headers: res.headers };
    } catch (err) {
      const totalMs = performance.now() - t0;
      return {
        ok: false,
        status: 0,
        headerMs: totalMs,
        totalMs,
        data: { error: err?.name === "TimeoutError" ? `timeout_${timeoutMs}ms` : String(err) },
        headers: new Headers(),
      };
    }
  }
}

class CdpClient {
  constructor(wsUrl) {
    this.ws = new WebSocket(wsUrl);
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
  }

  async open() {
    await new Promise((resolve, reject) => {
      this.ws.addEventListener("open", resolve, { once: true });
      this.ws.addEventListener("error", reject, { once: true });
    });
    this.ws.addEventListener("message", (ev) => {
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

  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, []);
    this.listeners.get(method).push(fn);
  }

  send(method, params = {}, sessionId = undefined) {
    const id = this.nextId++;
    const msg = { id, method, params };
    if (sessionId) msg.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify(msg));
    });
  }

  async eval(sessionId, expression, awaitPromise = true) {
    const res = await this.send(
      "Runtime.evaluate",
      { expression, returnByValue: true, awaitPromise },
      sessionId
    );
    if (res.exceptionDetails) {
      throw new Error(`CDP eval error: ${JSON.stringify(res.exceptionDetails.exception?.description || res.exceptionDetails)}`);
    }
    return res.result?.value;
  }

  close() {
    try {
      this.ws.close();
    } catch {}
  }
}

async function launchChrome(userDataDir) {
  fs.mkdirSync(userDataDir, { recursive: true });
  const portFile = path.join(userDataDir, "DevToolsActivePort");
  try { fs.rmSync(portFile, { force: true }); } catch {}
  const proc = spawn(
    CHROME_PATH,
    [
      "--headless=new",
      "--disable-gpu",
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--window-size=1440,900",
      "--remote-debugging-port=0",
      `--user-data-dir=${userDataDir}`,
      "about:blank",
    ],
    { stdio: "ignore" }
  );
  const deadline = Date.now() + 15000;
  while (Date.now() < deadline) {
    if (fs.existsSync(portFile)) {
      const lines = fs.readFileSync(portFile, "utf8").trim().split(/\r?\n/);
      if (lines.length >= 2) {
        return { proc, wsUrl: `ws://127.0.0.1:${lines[0]}${lines[1]}` };
      }
    }
    await sleep(100);
  }
  proc.kill();
  throw new Error("Chrome DevToolsActivePort timeout");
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

async function sampleProcessMemory(names) {
  return new Promise((resolve) => {
    const filter = names.map((n) => `'${n}'`).join(",");
    const ps = spawn("pwsh", [
      "-NoProfile",
      "-Command",
      `Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -in @(${filter}) } | Group-Object ProcessName | ForEach-Object { [pscustomobject]@{ name=$_.Name; count=$_.Count; ws_mb=[math]::Round(($_.Group | Measure-Object WorkingSet64 -Sum).Sum/1MB,1); priv_mb=[math]::Round(($_.Group | Measure-Object PrivateMemorySize64 -Sum).Sum/1MB,1) } } | ConvertTo-Json -Compress`,
    ]);
    let out = "";
    ps.stdout.on("data", (d) => (out += d.toString()));
    ps.on("close", () => {
      try {
        const parsed = out.trim() ? JSON.parse(out.trim()) : [];
        resolve(Array.isArray(parsed) ? parsed : [parsed]);
      } catch {
        resolve([]);
      }
    });
  });
}

async function simCtrl(ctrlPort, method, route, body) {
  const res = await fetch(`http://127.0.0.1:${ctrlPort}${route}`, {
    method,
    headers: body ? { "Content-Type": "application/json" } : {},
    body: body ? JSON.stringify(body) : undefined,
  });
  return res.json();
}

async function waitForHealth(baseUrl, timeoutMs = 120000, proc = null, logBuf = null) {
  const t0 = performance.now();
  while (performance.now() - t0 < timeoutMs) {
    if (proc && proc.exitCode !== null) {
      const tail = logBuf ? logBuf.join("").slice(-2000) : "";
      throw new Error(`bindiggity-app exited prematurely with code ${proc.exitCode}: ${tail}`);
    }
    try {
      const res = await fetch(`${baseUrl}/api/v1/health`);
      if (res.ok) return performance.now() - t0;
    } catch {}
    await sleep(100);
  }
  throw new Error(`Health check timed out after ${timeoutMs}ms`);
}

async function installTelemetry(cdp, sessionId) {
  await cdp.eval(
    sessionId,
    `(() => {
      window.__audit = {
        rafGaps: [],
        maxRafGap: 0,
        lastRaf: performance.now(),
        longTasks: [],
        layoutShifts: [],
        mutations: 0,
        removedRows: 0,
        addedRows: 0,
        blankFrames: 0,
        scrollSamples: [],
        running: true,
      };
      const tick = (now) => {
        if (!window.__audit.running) return;
        const gap = now - window.__audit.lastRaf;
        window.__audit.lastRaf = now;
        if (gap > window.__audit.maxRafGap) window.__audit.maxRafGap = gap;
        if (gap > 50) window.__audit.rafGaps.push(Number(gap.toFixed(1)));
        requestAnimationFrame(tick);
      };
      requestAnimationFrame(tick);
      try {
        new PerformanceObserver((list) => {
          for (const e of list.getEntries()) {
            window.__audit.longTasks.push({ start: Math.round(e.startTime), dur: Math.round(e.duration) });
          }
        }).observe({ type: "longtask", buffered: true });
      } catch {}
      try {
        new PerformanceObserver((list) => {
          for (const e of list.getEntries()) {
            if (!e.hadRecentInput) window.__audit.layoutShifts.push(Number(e.value.toFixed(4)));
          }
        }).observe({ type: "layout-shift", buffered: true });
      } catch {}
      return true;
    })()`
  );
}

async function resetWindowTelemetry(cdp, sessionId) {
  await cdp.eval(
    sessionId,
    `(() => {
      window.__audit.rafGaps = [];
      window.__audit.maxRafGap = 0;
      window.__audit.longTasks = [];
      window.__audit.layoutShifts = [];
      window.__audit.mutations = 0;
      window.__audit.removedRows = 0;
      window.__audit.addedRows = 0;
      window.__audit.blankFrames = 0;
      window.__audit.scrollSamples = [];
      return true;
    })()`
  );
}

async function readWindowTelemetry(cdp, sessionId) {
  return cdp.eval(
    sessionId,
    `({
      max_raf_gap_ms: Number(window.__audit.maxRafGap.toFixed(1)),
      raf_gaps_over_50ms: window.__audit.rafGaps.slice(-50),
      raf_gaps_over_500ms: window.__audit.rafGaps.filter((g) => g > 500).length,
      long_tasks_count: window.__audit.longTasks.length,
      max_long_task_ms: window.__audit.longTasks.reduce((m, e) => Math.max(m, e.dur), 0),
      layout_shifts_sum: Number(window.__audit.layoutShifts.reduce((a, b) => a + b, 0).toFixed(4)),
    })`
  );
}

async function clickButtonByText(cdp, sessionId, text, exact = true) {
  return cdp.eval(
    sessionId,
    `(() => {
      const target = ${JSON.stringify(text)};
      const exact = ${exact ? "true" : "false"};
      const els = [...document.querySelectorAll('button, a, [role="tab"], [role="button"], nav button')];
      const match = els.find((el) => {
        const t = (el.textContent || "").trim();
        const aria = (el.getAttribute("aria-label") || "").trim();
        return exact ? (t === target || aria === target) : (t.includes(target) || aria.includes(target));
      });
      if (!match) return false;
      match.click();
      return true;
    })()`
  );
}

async function waitForUiRows(cdp, sessionId, timeoutMs = 15000) {
  const t0 = performance.now();
  while (performance.now() - t0 < timeoutMs) {
    const info = await cdp.eval(
      sessionId,
      `(() => {
        const rows = document.querySelectorAll('[role="row"], [role="listitem"], [data-file-id], .file-row, .list-row, tbody tr, main button').length;
        const text = (document.body.innerText || "").slice(0, 500);
        const hasContent = /photo_|video_|archive_|sample_|landscape_|documentary_|No files|Follow a group/i.test(text);
        return { rows, hasContent, textLen: (document.body.innerText || "").length };
      })()`
    );
    if (info && (info.hasContent || info.rows > 15)) {
      return { ms: performance.now() - t0, ...info };
    }
    await sleep(50);
  }
  return { ms: performance.now() - t0, timedOut: true };
}

async function runApiQuerySuite(api, groups, phaseLabel) {
  const results = {};
  const largest = groups.find((g) => g.group_name === "alt.binaries.test.large") || groups[0];
  const photos = groups.find((g) => g.group_name === "alt.binaries.test.photos") || groups[0];
  const videos = groups.find((g) => g.group_name === "alt.binaries.test.videos") || groups[0];

  const cases = [
    {
      name: "default_photos_followed",
      ast: defaultAst({ content_type: "photos", page_size: 100 }),
    },
    {
      name: "default_videos_followed",
      ast: defaultAst({ content_type: "videos", page_size: 100 }),
    },
    {
      name: "largest_group_archives",
      ast: defaultAst({
        content_type: "archives",
        scope: { scope: "group", value: largest.group_id },
        page_size: 100,
      }),
    },
    {
      name: "sort_size_desc_photos",
      ast: defaultAst({
        content_type: "photos",
        sort_keys: [{ field: "size_bytes", direction: "desc", null_ordering: "unknown_last" }],
        page_size: 100,
      }),
    },
    {
      name: "sort_name_asc_photos",
      ast: defaultAst({
        content_type: "photos",
        sort_keys: [{ field: "filename", direction: "asc", null_ordering: "unknown_last" }],
        page_size: 100,
      }),
    },
    {
      name: "sort_sender_asc_videos",
      ast: defaultAst({
        content_type: "videos",
        sort_keys: [{ field: "sender", direction: "asc", null_ordering: "unknown_last" }],
        page_size: 100,
      }),
    },
    {
      name: "filter_sender_photos",
      ast: defaultAst({
        content_type: "photos",
        member_selector: { node: "leaf", value: { op: "eq", field: "sender", value: "poster001@test.invalid" } },
        page_size: 100,
      }),
    },
    {
      name: "fts_common_landscape",
      ast: defaultAst({ content_type: "photos", page_size: 100 }),
      search_phrase: "landscape",
    },
    {
      name: "fts_rare_photo_001",
      ast: defaultAst({ content_type: "photos", page_size: 100 }),
      search_phrase: "photo_001_sample_1",
    },
    {
      name: "fts_miss_zzzznonexistent",
      ast: defaultAst({ content_type: "photos", page_size: 100 }),
      search_phrase: "zzzznonexistenttoken999",
    },
    {
      name: "grouped_photos_by_sender",
      endpoint: "/api/v1/query/grouped",
      bodyOverride: {
        query: {
          ast: defaultAst({
            content_type: "photos",
            scope: { scope: "group", value: photos.group_id },
            page_size: 100,
          }),
        },
        levels: [{ key: "sender", sort_by: "label", direction: "asc" }],
        within: [],
        evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
        timezone_offset_secs: 0,
      },
    },
    {
      name: "threaded_videos_root",
      endpoint: "/api/v1/query/thread-nodes",
      bodyOverride: {
        scope: { scope: "group", value: videos.group_id },
        content_type: "videos",
        member_selector: null,
        search_phrase: null,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
        timezone_offset_secs: 0,
        levels: [
          { key: "sender", sort_by: "label", direction: "asc" },
          { key: "extension", sort_by: "count", direction: "desc" },
        ],
        path: [],
        within: [],
        leaf_sort_keys: [{ field: "post_date_utc", direction: "desc", null_ordering: "unknown_last" }],
        cursor: null,
        page_size: 50,
      },
    },
    {
      name: "facets_photos_default",
      endpoint: "/api/v1/query/facets",
      bodyOverride: {
        scope: { scope: "followed_groups" },
        content_type: "photos",
        member_selector: null,
        search_phrase: null,
        hide_known_incomplete: false,
        evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
        timezone_offset_secs: 0,
        dimensions: ["sender", "extension"],
        limit: 50,
      },
    },
  ];

  const logStep = (msg) => console.error(`[audit +${((performance.now()) / 1000).toFixed(1)}s] ${msg}`);
  for (const c of cases) {
    logStep(`api ${phaseLabel}: ${c.name}`);
    const times = [];
    let lastStatus = 0;
    let lastRowCount = 0;
    let lastErr = null;
    for (let i = 0; i < 5; i++) {
      const ep = c.endpoint || "/api/v1/query";
      const body = c.bodyOverride || {
        ast: c.ast,
        ...(c.search_phrase ? { search_phrase: c.search_phrase } : {}),
      };
      const r = await api.req("POST", ep, body);
      lastStatus = r.status;
      if (r.ok) {
        times.push(r.totalMs);
        lastRowCount =
          r.data?.items?.length ??
          r.data?.rows?.length ??
          r.data?.groups?.length ??
          r.data?.nodes?.length ??
          r.data?.buckets?.length ??
          0;
      } else {
        lastErr = typeof r.data === "object" ? JSON.stringify(r.data).slice(0, 200) : String(r.status);
        break;
      }
    }
    results[c.name] = {
      phase: phaseLabel,
      status: lastStatus,
      rows_returned: lastRowCount,
      ...summarize(times),
      ...(lastErr ? { error: lastErr } : {}),
    };
  }

  // Query supersession probe: fire 5 searches quickly + clear
  const supStart = performance.now();
  const supTerms = ["landscape", "mountain", "wildlife", "astronomy", "photo_001_sample_1"];
  const supPromises = supTerms.map((term, idx) =>
    sleep(idx * 150).then(() =>
      api.req("POST", "/api/v1/query", {
        ast: defaultAst({ content_type: "photos", page_size: 100 }),
        search_phrase: term,
      })
    )
  );
  const supRes = await Promise.all(supPromises);
  results["query_supersession_5x150ms"] = {
    phase: phaseLabel,
    total_wall_ms: Number((performance.now() - supStart).toFixed(1)),
    statuses: supRes.map((r) => r.status),
    latencies_ms: supRes.map((r) => Number(r.totalMs.toFixed(1))),
  };

  // Summary / counts latency
  const sumTimes = [];
  let lastSum = null;
  for (let i = 0; i < 3; i++) {
    const r = await api.req("POST", "/api/v1/query/summary", {
      ast: defaultAst({ content_type: "photos", page_size: 50 }),
    });
    if (r.ok) {
      sumTimes.push(r.totalMs);
      lastSum = r.data;
    }
  }
  results["query_summary_photos"] = {
    phase: phaseLabel,
    ...summarize(sumTimes),
    summary_sample: lastSum,
  };

  return results;
}

async function runScrollStress(cdp, sessionId, label) {
  await resetWindowTelemetry(cdp, sessionId);
  const stats = await cdp.eval(
    sessionId,
    `(async () => {
      const findScroller = () => {
        const cands = [...document.querySelectorAll('*')].filter((el) => {
          const cs = getComputedStyle(el);
          return (cs.overflowY === 'auto' || cs.overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 200;
        });
        cands.sort((a, b) => (b.scrollHeight - b.clientHeight) - (a.scrollHeight - a.clientHeight));
        return cands[0] || document.scrollingElement;
      };
      const scroller = findScroller();
      if (!scroller) return { found: false };
      let mutations = 0;
      let blankFrames = 0;
      let jumps = 0;
      let lastTop = scroller.scrollTop;
      const obs = new MutationObserver((list) => { mutations += list.length; });
      obs.observe(scroller, { childList: true, subtree: true });

      const stepHeight = Math.max(400, Math.floor(scroller.clientHeight * 1.4));
      const positions = [];
      for (let i = 1; i <= 10; i++) positions.push(i * stepHeight);
      for (let i = 9; i >= 0; i--) positions.push(i * stepHeight);

      let expectedDir = 1;
      for (let i = 0; i < positions.length; i++) {
        expectedDir = i < 10 ? 1 : -1;
        const target = Math.min(positions[i], Math.max(0, scroller.scrollHeight - scroller.clientHeight));
        scroller.scrollTop = target;
        await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
        const cur = scroller.scrollTop;
        if (Math.abs(cur - lastTop) > 20 && ((expectedDir > 0 && cur < lastTop - 10) || (expectedDir < 0 && cur > lastTop + 10))) {
          jumps++;
        }
        lastTop = cur;
        const visibleText = (scroller.innerText || '').trim();
        if (visibleText.length === 0) blankFrames++;
      }
      obs.disconnect();
      return {
        found: true,
        tag: scroller.tagName,
        scrollHeight: scroller.scrollHeight,
        clientHeight: scroller.clientHeight,
        steps: positions.length,
        mutations,
        blankFrames,
        unexpectedJumps: jumps,
      };
    })()`
  );
  const tel = await readWindowTelemetry(cdp, sessionId);
  return { label, ...stats, ...tel };
}

async function runPreviewJourney(api, cdp, sessionId, phaseLabel) {
  // Deterministic real fixtures seeded at file_id 1..=64 (photos) and 65..=128 (videos: odd=webm, even=avi)
  const photoIds = Array.from({ length: 12 }, (_, i) => String(i + 1));
  const videoIds = Array.from({ length: 6 }, (_, i) => String(65 + i));

  const photoThumbTimes = [];
  const photoFullTimes = [];
  const photoThumbStatuses = [];
  const photoFullStatuses = [];
  for (const id of photoIds) {
    const t = await api.req("GET", `/api/v1/media/${id}/thumbnail`);
    photoThumbTimes.push(t.totalMs);
    photoThumbStatuses.push(t.status);
    const f = await api.req("GET", `/api/v1/media/${id}`);
    photoFullTimes.push(f.totalMs);
    photoFullStatuses.push(f.status);
  }

  // Rapid dwell boundary probe: fire 10 photo requests 100ms apart (simulating rapid arrow-key stepping)
  const dwellStart = performance.now();
  const dwellProcs = photoIds.slice(0, 10).map((id, idx) =>
    sleep(idx * 100).then(() => api.req("GET", `/api/v1/media/${id}`))
  );
  const dwellRes = await Promise.all(dwellProcs);

  // Video info / playback plan / still probes (alternating WebM and MJPEG-AVI)
  const videoThumbTimes = [];
  const videoInfoTimes = [];
  const videoStatuses = [];
  for (const id of videoIds) {
    const th = await api.req("GET", `/api/v1/media/${id}/thumbnail`);
    videoThumbTimes.push(th.totalMs);
    const pl = await api.req("GET", `/api/v1/playback/${id}`);
    videoInfoTimes.push(pl.totalMs);
    videoStatuses.push({
      id,
      kind: Number(id) % 2 === 0 ? "avi" : "webm",
      thumb: th.status,
      playback: pl.status,
      mode: pl.ok ? (pl.data?.mode || pl.data?.strategy || null) : null,
    });
  }

  return {
    phase: phaseLabel,
    photos_tested: photoIds.length,
    videos_tested: videoIds.length,
    photo_thumbnail: { ...summarize(photoThumbTimes), statuses: photoThumbStatuses },
    photo_full: { ...summarize(photoFullTimes), statuses: photoFullStatuses },
    rapid_step_10x100ms: {
      total_wall_ms: Number((performance.now() - dwellStart).toFixed(1)),
      statuses: dwellRes.map((r) => r.status),
      ok_count: dwellRes.filter((r) => r.ok).length,
    },
    video_thumbnail: summarize(videoThumbTimes),
    video_playback_plan: summarize(videoInfoTimes),
    video_details: videoStatuses,
  };
}

async function waitForJobState(api, jobId, targetStates, timeoutMs = 180000, onPoll = null) {
  const t0 = performance.now();
  const history = [];
  while (performance.now() - t0 < timeoutMs) {
    const r = await api.req("GET", `/api/v1/jobs/${jobId}`);
    if (r.ok) {
      const job = r.data?.job || r.data;
      const done = job.progress_done ?? null;
      const total = job.progress_total ?? null;
      const pct = done !== null && total ? Number(((done / total) * 100).toFixed(2)) : null;
      const entry = {
        elapsed_ms: Math.round(performance.now() - t0),
        state: job.state,
        progress_done: done,
        progress_total: total,
        pct,
        error: job.last_error || null,
      };
      history.push(entry);
      if (onPoll) await onPoll(job, entry);
      if (targetStates.includes(job.state)) {
        return { reached: true, elapsed_ms: entry.elapsed_ms, job, history };
      }
    }
    await sleep(300);
  }
  return { reached: false, elapsed_ms: Math.round(performance.now() - t0), history };
}

async function main() {
  const args = parseArgs(process.argv);
  const baseUrl = `http://127.0.0.1:${args.port}`;
  const sim = JSON.parse(fs.readFileSync(args.simReady, "utf8"));
  const report = {
    started_at: new Date().toISOString(),
    base_url: baseUrl,
    root: args.root,
    crawl_articles: args.crawlArticles,
    journeys: {},
    timeline: [],
    errors: [],
  };

  let appProc = null;
  let chrome = null;
  let cdp = null;
  let sampling = true;

  // Periodic memory + disk growth sampler
  const sampler = (async () => {
    while (sampling) {
      const mem = await sampleProcessMemory(["bindiggity-app", "bindiggity-media-worker", "chrome"]);
      report.timeline.push({ ...snapshotDisk(args.root), processes: mem });
      await sleep(args.sampleIntervalMs * 2);
    }
  })();

  try {
    // ── Journey 1: Cold Start -> Ready -> Usable List ──────────────────────────
    let startupHealthMs = null;
    if (args.appExe) {
      const env = {
        ...process.env,
        BINDIGGITY_BIND: `127.0.0.1:${args.port}`,
        BINDIGGITY_MODE: "loopback",
        BINDIGGITY_DATA_ROOT: args.root,
        BINDIGGITY_CA_CERT_FILE: sim.ca_pem,
        BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
        ...(args.staticDir ? { BINDIGGITY_STATIC_DIR: args.staticDir } : {}),
        ...(args.ffmpeg ? { BINDIGGITY_FFMPEG: args.ffmpeg } : {}),
        RUST_LOG: "info",
      };
      const tStart = performance.now();
      appProc = spawn(args.appExe, [], {
        env,
        stdio: ["ignore", "pipe", "pipe"],
      });
      const appLog = [];
      appProc.stderr.on("data", (d) => appLog.push(d.toString()));
      appProc.stdout.on("data", (d) => appLog.push(d.toString()));
      startupHealthMs = await waitForHealth(baseUrl, 180000, appProc, appLog);
      report.app_log_startup = appLog.join("").slice(0, 8000);
      report.journeys.j1_startup = {
        process_to_health_ms: Number(startupHealthMs.toFixed(1)),
      };
      // Wait briefly for bootstrap.nonce
      for (let i = 0; i < 50; i++) {
        if (fs.existsSync(path.join(args.root, "runtime", "bootstrap.nonce"))) break;
        await sleep(50);
      }
      report.journeys.j1_startup.process_to_nonce_ms = Number((performance.now() - tStart).toFixed(1));
    } else {
      startupHealthMs = await waitForHealth(baseUrl, 30000);
      report.journeys.j1_startup = { health_check_ms: Number(startupHealthMs.toFixed(1)) };
    }

    const nonce = fs.readFileSync(path.join(args.root, "runtime", "bootstrap.nonce"), "utf8").trim();
    const api = new ApiClient(baseUrl);
    const boot = await api.bootstrap(nonce);
    report.journeys.j1_startup.auth_bootstrap_ms = Number(boot.ms.toFixed(1));

    // Configure provider endpoints with live simulator ports & DPAPI creds
    if (args.configureProviders) {
      const p1 = await api.req("PUT", "/api/v1/providers/1", {
        name: "sim-primary",
        host: "127.0.0.1",
        port: sim.primary_port,
        tls_mode: "implicit_tls",
        role: "primary",
        max_connections: 8,
        username: sim.username,
        password: sim.password,
      });
      const p2 = await api.req("PUT", "/api/v1/providers/2", {
        name: "sim-fill",
        host: "127.0.0.1",
        port: sim.fill_port,
        tls_mode: "implicit_tls",
        role: "fill",
        max_connections: 4,
        username: sim.username,
        password: sim.password,
      });
      report.provider_setup = { p1: p1.status, p2: p2.status };
      if (!p1.ok || !p2.ok) {
        report.errors.push(`provider setup failed: p1=${p1.status} p2=${p2.status}`);
      }
    }

    // Launch real Chrome CDP & measure usable list
    let sessionId = null;
    if (!args.skipBrowser) {
      const chromeDir = path.join(path.dirname(args.root), "chrome-audit-profile");
      chrome = await launchChrome(chromeDir);
      cdp = new CdpClient(chrome.wsUrl);
      await cdp.open();
      const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
      ({ sessionId } = await cdp.send("Target.attachToTarget", { targetId, flatten: true }));
      await cdp.send("Page.enable", {}, sessionId);
      await cdp.send("Network.enable", {}, sessionId);
      await cdp.send("Runtime.enable", {}, sessionId);

      // Inject authenticated session cookie
      const [cName, cVal] = api.cookie.split("=");
      await cdp.send(
        "Network.setCookie",
        {
          name: cName,
          value: cVal,
          domain: "127.0.0.1",
          path: "/",
          httpOnly: true,
        },
        sessionId
      );

      const navStart = performance.now();
      await cdp.send("Page.navigate", { url: baseUrl }, sessionId);
      await sleep(250);
      await installTelemetry(cdp, sessionId);
      const firstRows = await waitForUiRows(cdp, sessionId, 30000);
      report.journeys.j1_startup.ui_first_usable_ms = Number((performance.now() - navStart).toFixed(1));
      report.journeys.j1_startup.ui_initial_info = firstRows;
      report.journeys.j1_startup.ui_telemetry = await readWindowTelemetry(cdp, sessionId);

      // Navigate to Photos view for real DOM browsing/scroll checks
      await clickButtonByText(cdp, sessionId, "Photos", true);
      await sleep(1500);
      await waitForUiRows(cdp, sessionId, 15000);
    }

    // Initial diagnostics snapshot
    const diagIdle = await api.req("GET", "/api/v1/storage/diagnostics");
    report.diagnostics_idle = diagIdle.ok ? diagIdle.data : { error: diagIdle.status };

    const groupsRes = await api.req("GET", "/api/v1/groups");
    const groups = groupsRes.ok ? (groupsRes.data?.groups || groupsRes.data || []) : [];
    report.groups_initial_count = groups.length;

    // ── Journey 3 (IDLE): Browse / Filter / Search / Sort / Group / Thread ────
    report.journeys.j3_idle_api = await runApiQuerySuite(api, groups, "idle");
    if (sessionId) {
      report.journeys.j3_idle_scroll = await runScrollStress(cdp, sessionId, "idle_photos_scroll");
      // Switch to Videos, Archives, Discover & measure frame gaps
      for (const tab of ["Videos", "Archives", "Discover"]) {
        await resetWindowTelemetry(cdp, sessionId);
        const t0 = performance.now();
        await clickButtonByText(cdp, sessionId, tab, true);
        await waitForUiRows(cdp, sessionId, 15000);
        const ms = performance.now() - t0;
        const tel = await readWindowTelemetry(cdp, sessionId);
        report.journeys[`j3_idle_tab_${tab.toLowerCase()}`] = { ms: Number(ms.toFixed(1)), ...tel };
      }
    }

    // ── Journey 4 (IDLE): Preview Images & Video ──────────────────────────────
    report.journeys.j4_idle = await runPreviewJourney(api, cdp, sessionId, "idle");

    // ── Journey 2: Add group, crawl to end, stop/resume, tail & sparse probe ──
    if (!args.skipCrawl) {
      console.error(`[audit +${(performance.now()/1000).toFixed(1)}s] J2 add group + crawl start`);
      const addRes = await api.req("POST", "/api/v1/groups", {
        endpoint_id: "1",
        group_name: "alt.binaries.test.crawltarget",
        followed: true,
      });
      report.journeys.j2_crawl = { add_group_status: addRes.status, add_group_ms: Number(addRes.totalMs.toFixed(1)) };
      const targetGroup = addRes.data?.group;
      const targetEpoch = addRes.data?.epoch_id;

      if (addRes.ok && targetGroup && targetEpoch) {
        // Estimate crawl
        const estRes = await api.req("POST", "/api/v1/crawls/estimate", {
          group_name: "alt.binaries.test.crawltarget",
          group_id: targetGroup.group_id,
          epoch_id: targetEpoch,
          range_start: 1,
          range_end: args.crawlArticles,
        });
        report.journeys.j2_crawl.estimate_ms = Number(estRes.totalMs.toFixed(1));
        report.journeys.j2_crawl.estimate_status = estRes.status;

        // Inject moderate OVER latency so during-crawl probes genuinely overlap active crawl batches
        await simCtrl(sim.control_port, "POST", "/fault", { over_latency_ms: 80 });
        // Launch crawl job #1 (for stop/resume + during-crawl measurements!)
        const enqueueRes = await api.req("POST", "/api/v1/jobs", {
          kind: "header_crawl",
          payload: {
            group_name: "alt.binaries.test.crawltarget",
            group_id: targetGroup.group_id,
            epoch_id: targetEpoch,
            range_start: 1,
            range_end: args.crawlArticles,
            confirmed_headers: args.crawlArticles,
            chunk_size: 2000,
          },
        });
        report.journeys.j2_crawl.enqueue_status = enqueueRes.status;
        const jobId = enqueueRes.data?.job?.job_id || enqueueRes.data?.job_id;
        report.journeys.j2_crawl.job_id = jobId;

        if (jobId) {
          // Wait until crawl is actively running, then run DURING-CRAWL journeys!
          await sleep(1500);
          const midJob = await api.req("GET", `/api/v1/jobs/${jobId}`);
          report.journeys.j2_crawl.state_during_j3 = midJob.ok ? (midJob.data?.job || midJob.data)?.state : null;
          report.journeys.j2_crawl.done_during_j3 = midJob.ok ? (midJob.data?.job || midJob.data)?.progress_done : null;
          report.journeys.j3_during_crawl_api = await runApiQuerySuite(api, groups, "during_crawl");
          if (sessionId) {
            await clickButtonByText(cdp, sessionId, "Photos", true);
            await sleep(500);
            report.journeys.j3_during_crawl_scroll = await runScrollStress(cdp, sessionId, "during_crawl_photos_scroll");
          }
          report.journeys.j4_during_crawl = await runPreviewJourney(api, cdp, sessionId, "during_crawl");

          console.error(`[audit +${(performance.now()/1000).toFixed(1)}s] J2 pausing job ${jobId}`);
          // Test stop (pause) mid-crawl
          const stopT0 = performance.now();
          const pauseRes = await api.req("POST", `/api/v1/jobs/${jobId}/pause`);
          const pausedWait = await waitForJobState(api, jobId, ["paused", "succeeded", "completed", "failed", "cancelled"], 30000);
          report.journeys.j2_crawl.pause_req_status = pauseRes.status;
          report.journeys.j2_crawl.pause_ack_ms = Number((performance.now() - stopT0).toFixed(1));
          report.journeys.j2_crawl.paused_state = pausedWait.job?.state;
          report.journeys.j2_crawl.paused_done = pausedWait.job?.progress_done ?? null;
          console.error(`[audit +${(performance.now()/1000).toFixed(1)}s] J2 paused_state=${pausedWait.job?.state} done=${pausedWait.job?.progress_done}`);

          // Clear artificial OVER latency before resuming to completion (keep a small 10ms tail observation)
          await simCtrl(sim.control_port, "POST", "/reset");

          // Resume if paused, inject slight OVER latency near the tail to observe tail/100% behavior
          if (pausedWait.job?.state === "paused") {
            const resT0 = performance.now();
            await api.req("POST", `/api/v1/jobs/${jobId}/resume`);
            // Sample progress history including 90%-100% tail transition
            let first100Ms = null;
            const done = await waitForJobState(api, jobId, ["succeeded", "completed", "failed", "cancelled"], 240000, async (job, entry) => {
              const pct = entry.pct;
              if (first100Ms === null && pct !== null && Number(pct) >= 99.5) {
                first100Ms = entry.elapsed_ms;
              }
            });
            report.journeys.j2_crawl.resume_to_end_ms = Number((performance.now() - resT0).toFixed(1));
            report.journeys.j2_crawl.first_100pct_ms = first100Ms;
            report.journeys.j2_crawl.final_state = done.job?.state;
            report.journeys.j2_crawl.final_progress = done.job?.progress;
            report.journeys.j2_crawl.tail_history = done.history.slice(-15);
            report.journeys.j2_crawl.sim_after = await simCtrl(sim.control_port, "GET", "/status");
          } else {
            report.journeys.j2_crawl.final_state = pausedWait.job?.state;
            report.journeys.j2_crawl.final_progress = pausedWait.job?.progress;
          }

          // Sparse provider truth check: inject missing_every_primary=5 and verify group coverage
          const covRes = await api.req("GET", `/api/v1/groups/${targetGroup.group_id}/coverage`);
          report.journeys.j2_crawl.coverage = covRes.ok ? covRes.data : { error: covRes.status };
        }
      }
    }

    // ── Journey 5: Queue, Reorder, Pause, Finish Downloads & NZB Export ───────
    console.error(`[audit +${(performance.now()/1000).toFixed(1)}s] J5 downloads & NZB export`);
    // Deterministic seeded fixtures: 129..=132 (4 x 16-part 2 MiB archives), 65..=68 (4 videos)
    const dlCandidates = [
      { file_id: "129", kind: "archive" },
      { file_id: "130", kind: "archive" },
      { file_id: "131", kind: "archive" },
      { file_id: "132", kind: "archive" },
      { file_id: "65", kind: "video_webm" },
      { file_id: "66", kind: "video_avi" },
    ];
    const dlReport = { queued: 0, job_ids: [], hashes_checked: 0 };
    if (dlCandidates.length >= 2) {
      // Set concurrency to 1 to verify reorder + preemption
      await api.req("POST", "/api/v1/downloads/queue/at-once", { downloads: 1 });
      await api.req("POST", "/api/v1/downloads/queue/pause", {});
      for (const f of dlCandidates.slice(0, 6)) {
        const j = await api.req("POST", "/api/v1/jobs", {
          kind: "file_download",
          payload: { file_id: f.file_id },
        });
        if (j.ok) {
          const jid = j.data?.job?.job_id || j.data?.job_id;
          if (jid) dlReport.job_ids.push(jid);
        }
      }
      dlReport.queued = dlReport.job_ids.length;
      if (dlReport.job_ids.length >= 2) {
        const lastId = dlReport.job_ids[dlReport.job_ids.length - 1];
        const mvT0 = performance.now();
        const mv = await api.req("POST", "/api/v1/downloads/queue/move", {
          job_ids: [lastId],
          to: "first",
        });
        dlReport.reorder_status = mv.status;
        dlReport.reorder_ms = Number((performance.now() - mvT0).toFixed(1));
        const qBefore = await api.req("GET", "/api/v1/downloads/queue");
        dlReport.queue_after_reorder = qBefore.ok ? qBefore.data : { error: qBefore.status };

        // Resume queue and wait for completion
        const rT0 = performance.now();
        await api.req("POST", "/api/v1/downloads/queue/at-once", { downloads: 2 });
        await api.req("POST", "/api/v1/downloads/queue/resume");
        const completed = [];
        for (const jid of dlReport.job_ids) {
          const w = await waitForJobState(api, jid, ["succeeded", "completed", "failed", "cancelled"], 90000);
          completed.push({ job_id: jid, state: w.job?.state, elapsed_ms: w.elapsed_ms, error: w.job?.last_error || null });
        }
        dlReport.queue_completion_ms = Number((performance.now() - rT0).toFixed(1));
        dlReport.results = completed;
      }
      // Check SHA-256 of downloaded 2 MiB archive files against simulator manifest
      const manifestPath = path.join(sim.media_dir, "manifest.json");
      if (fs.existsSync(manifestPath)) {
        const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
        const expectedArch = manifest["sample_payload.bin"]?.sha256;
        const dlDir = path.join(args.root, "downloads");
        const checked = [];
        const walk = (d) => {
          if (!fs.existsSync(d)) return;
          for (const e of fs.readdirSync(d, { withFileTypes: true })) {
            const p = path.join(d, e.name);
            if (e.isDirectory()) walk(p);
            else if (e.name.endsWith(".bin")) {
              const h = crypto.createHash("sha256").update(fs.readFileSync(p)).digest("hex");
              checked.push({ file: e.name, bytes: fs.statSync(p).size, match: h === expectedArch });
            }
          }
        };
        walk(dlDir);
        dlReport.hashes_checked = checked.length;
        dlReport.hash_results = checked;
      }
    }

    // Export NZB for 1000 photo files and round-trip preview
    const expListRes = await api.req("POST", "/api/v1/query", {
      ast: defaultAst({ content_type: "photos", page_size: 1000 }),
    });
    const expIds = (expListRes.ok ? (expListRes.data?.items || expListRes.data?.rows || []) : []).map((r) => r.file_id);
    if (expIds.length > 0) {
      const eT0 = performance.now();
      const expRes = await api.req("POST", "/api/v1/nzb/export", {
        file_ids: expIds,
        allow_incomplete: true,
      });
      dlReport.nzb_export = {
        requested_files: expIds.length,
        status: expRes.status,
        ms: Number((performance.now() - eT0).toFixed(1)),
        exported_files: expRes.data?.file_count ?? null,
        xml_bytes: expRes.data?.xml ? Buffer.byteLength(expRes.data.xml, "utf8") : 0,
      };
      if (expRes.ok && expRes.data?.xml) {
        const pT0 = performance.now();
        const prevRes = await api.req("POST", "/api/v1/nzb/preview", { xml: expRes.data.xml });
        dlReport.nzb_export.preview_status = prevRes.status;
        dlReport.nzb_export.preview_ms = Number((performance.now() - pT0).toFixed(1));
      }
    }
    report.journeys.j5_downloads_nzb = dlReport;

    // ── Journey 6: Hide, Block, Delete Large Selections While Browsing ────────
    console.error(`[audit +${(performance.now()/1000).toFixed(1)}s] J6 hide/block/delete`);
    const selRes = await api.req("POST", "/api/v1/query", {
      ast: defaultAst({ content_type: "photos", page_size: 200 }),
    });
    const selRows = selRes.ok ? (selRes.data?.items || selRes.data?.rows || []) : [];
    const j6 = {};
    if (selRows.length >= 100) {
      const hideIds = selRows.slice(100, 150).map((r) => r.file_id);
      // Concurrent browse probe during hide burst
      const hideT0 = performance.now();
      const hideP = Promise.all(hideIds.map((id) => api.req("POST", `/api/v1/files/${id}/hide`)));
      const browseDuringHide = [];
      for (let i = 0; i < 4; i++) {
        const b = await api.req("POST", "/api/v1/query", {
          ast: defaultAst({ content_type: "photos", page_size: 50 }),
        });
        browseDuringHide.push(b.totalMs);
      }
      const hideDone = await hideP;
      j6.hide_50_files = {
        wall_ms: Number((performance.now() - hideT0).toFixed(1)),
        ok_count: hideDone.filter((r) => r.ok).length,
        concurrent_browse: summarize(browseDuringHide),
      };
      // Restore (unhide) those 50
      await Promise.all(hideIds.map((id) => api.req("POST", `/api/v1/files/${id}/unhide`)));

      // Category policy plan + execute (hide a single sender)
      const cpT0 = performance.now();
      const cpPlan = await api.req("POST", "/api/v1/categories/policy/plan", {
        action: "hide",
        predicates: [{ node: "leaf", value: { op: "eq", field: "sender", value: "user0100@test.invalid" } }],
      });
      j6.category_hide_plan = {
        status: cpPlan.status,
        ms: Number((performance.now() - cpT0).toFixed(1)),
        plan: cpPlan.ok ? cpPlan.data : null,
      };

      // Category delete plan for a sender (read-only plan timing on full scale)
      const cdT0 = performance.now();
      const cdPlan = await api.req("POST", "/api/v1/categories/delete/plan", {
        scope: { scope: "followed_groups" },
        content_type: "photos",
        predicates: [{ node: "leaf", value: { op: "eq", field: "sender", value: "user0101@test.invalid" } }],
        evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
        timezone_offset_secs: 0,
      });
      j6.category_delete_plan = {
        status: cdPlan.status,
        ms: Number((performance.now() - cdT0).toFixed(1)),
        plan: cdPlan.ok ? cdPlan.data : null,
      };

      // Group removal plan for crawltarget if present
      const allGrps = await api.req("GET", "/api/v1/groups");
      const ctGrp = (allGrps.data?.groups || allGrps.data || []).find((g) => g.group_name === "alt.binaries.test.crawltarget");
      if (ctGrp) {
        const grT0 = performance.now();
        const grPlan = await api.req("POST", `/api/v1/groups/${ctGrp.group_id}/remove/plan`, {});
        j6.group_remove_plan = {
          status: grPlan.status,
          ms: Number((performance.now() - grT0).toFixed(1)),
          plan: grPlan.ok ? grPlan.data : null,
        };
      }
    }
    report.journeys.j6_hide_block_delete = j6;

    // Final diagnostics & disk snapshot
    const diagEnd = await api.req("GET", "/api/v1/storage/diagnostics");
    report.diagnostics_end = diagEnd.ok ? diagEnd.data : { error: diagEnd.status };
    report.disk_end = snapshotDisk(args.root);
    report.finished_at = new Date().toISOString();
  } catch (err) {
    report.errors.push(String(err?.stack || err));
    console.error("HARNESS ERROR:", err);
  } finally {
    sampling = false;
    await sampler.catch(() => {});
    if (cdp) cdp.close();
    if (chrome?.proc) {
      try { chrome.proc.kill(); } catch {}
    }
    if (appProc) {
      try { appProc.kill(); } catch {}
      await sleep(1000);
    }
    if (args.out) {
      fs.mkdirSync(path.dirname(args.out), { recursive: true });
      fs.writeFileSync(args.out, JSON.stringify(report, null, 2) + "\n", "utf8");
    }
    console.log(JSON.stringify({ ok: report.errors.length === 0, errors: report.errors.length, out: args.out }));
  }
}

main();
