/**
 * Shared helpers for BinDiggity 2026-12-27 pre-release audit scripts.
 * Zero external dependencies (Node 22+ built-in fetch + WebSocket).
 */
import { spawn, execSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import http from "node:http";
import os from "node:os";

export const CHROME_PATH = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export function median(arr) {
  if (!arr.length) return null;
  const s = [...arr].sort((a, b) => a - b);
  const m = Math.floor(s.length / 2);
  return Number((s.length % 2 ? s[m] : (s[m - 1] + s[m]) / 2).toFixed(2));
}

export function p95(arr) {
  if (!arr.length) return null;
  const s = [...arr].sort((a, b) => a - b);
  const idx = Math.min(s.length - 1, Math.floor(s.length * 0.95));
  return Number(s[idx].toFixed(2));
}

export function maxVal(arr) {
  return arr.length ? Number(Math.max(...arr).toFixed(2)) : null;
}

export function summarize(arr) {
  return {
    n: arr.length,
    median_ms: median(arr),
    p95_ms: p95(arr),
    worst_ms: maxVal(arr),
    samples_ms: arr.map((v) => Number(v.toFixed(2))),
  };
}

export function parseArgs(argv, defaults = {}) {
  const out = { ...defaults };
  for (let i = 2; i < argv.length; i++) {
    const k = argv[i];
    if (k.startsWith("--")) {
      const name = k.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      const next = argv[i + 1];
      if (next === undefined || next.startsWith("--")) {
        out[name] = true;
      } else {
        out[name] = next;
        i++;
      }
    }
  }
  return out;
}

export function fileSize(p) {
  try { return fs.statSync(p).size; } catch { return 0; }
}

export function dirSize(dir) {
  let total = 0;
  if (!fs.existsSync(dir)) return 0;
  const stack = [dir];
  while (stack.length) {
    const cur = stack.pop();
    let entries;
    try { entries = fs.readdirSync(cur, { withFileTypes: true }); } catch { continue; }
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

export function snapshotDisk(root) {
  const cat = path.join(root, "catalog");
  return {
    ts: Date.now(),
    iso: new Date().toISOString(),
    catalog_db_bytes: fileSize(path.join(cat, "catalog.db")),
    catalog_wal_bytes: fileSize(path.join(cat, "catalog.db-wal")),
    catalog_shm_bytes: fileSize(path.join(cat, "catalog.db-shm")),
    message_index_bytes: dirSize(path.join(cat, "message-index")),
    logs_bytes: dirSize(path.join(root, "logs")),
    downloads_bytes: dirSize(path.join(root, "downloads")),
    cache_bytes: dirSize(path.join(root, "cache")),
    backups_bytes: dirSize(path.join(root, "backups")),
    staging_bytes: dirSize(path.join(root, "staging")),
  };
}

export function samplePidStats(pid) {
  if (!pid) return null;
  try {
    const ps = `$p = Get-Process -Id ${pid} -ErrorAction Stop; $conns = @(Get-NetTCPConnection -OwningProcess ${pid} -ErrorAction SilentlyContinue).Count; [pscustomobject]@{ws_mb=[math]::Round($p.WorkingSet64/1MB,2); priv_mb=[math]::Round($p.PrivateMemorySize64/1MB,2); handles=$p.HandleCount; threads=$p.Threads.Count; cpu_s=[math]::Round($p.CPU,2); tcp_conns=$conns} | ConvertTo-Json -Compress`;
    const out = execSync(`pwsh -NoProfile -Command "${ps}"`, { encoding: "utf8", timeout: 10000 }).trim();
    return JSON.parse(out);
  } catch {
    return null;
  }
}

export function killPid(pid) {
  if (!pid) return;
  try {
    execSync(`taskkill /F /T /PID ${pid}`, { stdio: "ignore", timeout: 10000 });
  } catch {}
}

export class ApiClient {
  constructor(baseUrl) {
    this.baseUrl = baseUrl.replace(/\/$/, "");
    this.cookie = "";
    this.csrf = "";
    this.cookieName = "";
  }

  async bootstrap(nonce) {
    const t0 = performance.now();
    const res = await fetch(`${this.baseUrl}/api/v1/auth/bootstrap`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: this.baseUrl },
      body: JSON.stringify({ nonce: nonce.trim() }),
    });
    const ms = performance.now() - t0;
    if (!res.ok) throw new Error(`bootstrap failed: ${res.status} ${await res.text()}`);
    const sc = res.headers.get("set-cookie") || "";
    this.cookie = sc.split(";")[0];
    const body = await res.json();
    this.csrf = body.csrf_token;
    this.cookieName = body.cookie_name;
    return { ms, body };
  }

  async req(method, urlPath, body, extraHeaders = {}, timeoutMs = 60000) {
    const headers = {
      Origin: this.baseUrl,
      Cookie: this.cookie,
      ...(this.csrf ? { "X-CSRF-Token": this.csrf } : {}),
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
      if (res.status === 204) data = null;
      else if (ct.includes("application/json")) data = await res.json();
      else if (ct.startsWith("text/") || ct.includes("xml")) data = await res.text();
      else data = await res.arrayBuffer();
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

export async function cloneRoot({ appExe, staticDir, srcRoot, dstRoot, port = 18199 }) {
  if (fs.existsSync(dstRoot)) fs.rmSync(dstRoot, { recursive: true, force: true });
  // Let bindiggity-app create the Windows private DACL + marker file identically to first launch
  const init = await launchApp({ appExe, root: dstRoot, port, staticDir });
  await init.stop();
  for (const sub of ["catalog", "downloads", "cache", "backups", "config"]) {
    const s = path.join(srcRoot, sub);
    const d = path.join(dstRoot, sub);
    if (fs.existsSync(s)) {
      if (fs.existsSync(d)) fs.rmSync(d, { recursive: true, force: true });
      fs.cpSync(s, d, { recursive: true });
    }
  }
}

export async function launchApp({ appExe, root, port, staticDir, mode = "loopback", extraEnv = {}, logFile = null, healthHost = null }) {
  const env = {
    ...process.env,
    BINDIGGITY_BIND: `127.0.0.1:${port}`,
    BINDIGGITY_MODE: mode,
    BINDIGGITY_DATA_ROOT: root,
    BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
    BINDIGGITY_STATIC_DIR: staticDir,
    BINDIGGITY_LOG: "info",
    ...extraEnv,
  };
  let outStream = null;
  const stderrChunks = [];
  const t0 = performance.now();
  const proc = spawn(appExe, [], { env, stdio: ["ignore", "pipe", "pipe"] });
  if (logFile) {
    fs.mkdirSync(path.dirname(logFile), { recursive: true });
    outStream = fs.createWriteStream(logFile, { flags: "a" });
  }
  proc.stdout.on("data", (d) => { if (outStream) outStream.write(d); });
  proc.stderr.on("data", (d) => {
    if (outStream) outStream.write(d);
    if (stderrChunks.length < 200) stderrChunks.push(d.toString("utf8"));
  });

  const baseUrl = `http://127.0.0.1:${port}`;
  let healthMs = null;
  const deadline = Date.now() + 120000;
  while (Date.now() < deadline) {
    if (proc.exitCode !== null) {
      throw new Error(`bindiggity-app exited early (${proc.exitCode}): ${stderrChunks.join("")}`);
    }
    try {
      const status = healthHost
        ? await new Promise((resolve) => {
            const rq = http.request({ host: "127.0.0.1", port, path: "/api/v1/health", headers: { Host: healthHost }, timeout: 1000 }, (rs) => { rs.resume(); resolve(rs.statusCode); });
            rq.on("error", () => resolve(0));
            rq.on("timeout", () => { rq.destroy(); resolve(0); });
            rq.end();
          })
        : (await fetch(`${baseUrl}/api/v1/health`, { signal: AbortSignal.timeout(1000) })).status;
      if (status === 200) {
        healthMs = performance.now() - t0;
        break;
      }
    } catch {}
    await sleep(100);
  }
  if (healthMs === null) {
    killPid(proc.pid);
    throw new Error(`bindiggity-app health check timed out after 120s`);
  }

  let nonce = "";
  const noncePath = path.join(root, "runtime", "bootstrap.nonce");
  if (fs.existsSync(noncePath)) {
    nonce = fs.readFileSync(noncePath, "utf8").trim();
  }
  return {
    proc,
    pid: proc.pid,
    baseUrl,
    healthMs,
    nonce,
    stderrTail: () => stderrChunks.join("").slice(-8000),
    stop: async () => {
      if (outStream) outStream.end();
      killPid(proc.pid);
      await sleep(300);
    },
    gracefulStop: async (timeoutMs = 30000) => {
      const st0 = performance.now();
      proc.kill("SIGTERM");
      const exited = await new Promise((resolve) => {
        const timer = setTimeout(() => resolve(false), timeoutMs);
        proc.once("exit", () => { clearTimeout(timer); resolve(true); });
      });
      if (!exited) killPid(proc.pid);
      if (outStream) outStream.end();
      return { exited, ms: performance.now() - st0 };
    },
  };
}

export class CdpClient {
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
  send(method, params = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expr, awaitPromise = true) {
    const res = await this.send("Runtime.evaluate", {
      expression: expr,
      awaitPromise,
      returnByValue: true,
    });
    if (res.exceptionDetails) {
      throw new Error(`CDP eval error: ${res.exceptionDetails.text} ${res.exceptionDetails.exception?.description || ""}`);
    }
    return res.result?.value;
  }
  close() {
    try { this.ws.close(); } catch {}
  }
}

export async function launchChrome({ port = 19222, width = 1440, height = 900, userDataDir = null, headed = false } = {}) {
  const udd = userDataDir || fs.mkdtempSync(path.join(os.tmpdir(), "bd-chrome-"));
  const args = [
    ...(headed ? [] : ["--headless=new"]),
    `--remote-debugging-port=${port}`,
    `--user-data-dir=${udd}`,
    `--window-size=${width},${height}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-gpu-sandbox",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-features=Translate,MediaRouter",
    "about:blank",
  ];
  const proc = spawn(CHROME_PATH, args, { stdio: "ignore" });
  const deadline = Date.now() + 20000;
  let wsUrl = null;
  while (Date.now() < deadline) {
    try {
      const r = await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(1000) });
      const pages = await r.json();
      const page = pages.find((p) => p.type === "page") || pages[0];
      if (page?.webSocketDebuggerUrl) {
        wsUrl = page.webSocketDebuggerUrl;
        break;
      }
    } catch {}
    await sleep(150);
  }
  if (!wsUrl) {
    killPid(proc.pid);
    throw new Error("Chrome CDP endpoint did not start");
  }
  const cdp = new CdpClient(wsUrl);
  await cdp.open();
  await cdp.send("Page.enable");
  await cdp.send("Runtime.enable");
  await cdp.send("DOM.enable");
  await cdp.send("Network.enable");
  await cdp.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: width < 600 });
  return {
    cdp,
    proc,
    pid: proc.pid,
    userDataDir: udd,
    close: async () => {
      cdp.close();
      killPid(proc.pid);
      await sleep(200);
      if (!userDataDir) {
        try { fs.rmSync(udd, { recursive: true, force: true }); } catch {}
      }
    },
  };
}

export function defaultQueryAst(contentType = "photos", pageSize = 100, overrides = {}) {
  return {
    semantic_version: 1,
    content_type: contentType,
    projection: "files",
    scope: { scope: "followed_groups" },
    set_gate: null,
    member_selector: null,
    hierarchy_keys: ["sender", "extension", "completeness"],
    sort_keys: [
      {
        field: "post_date_utc",
        direction: "desc",
        null_ordering: "unknown_last",
      },
    ],
    include_singletons_in_sets: true,
    hide_known_incomplete: false,
    evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
    timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
    page_size: pageSize,
    ...overrides,
  };
}
