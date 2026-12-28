#!/usr/bin/env node
/**
 * Part 3 — 4+ hour soak test against bindiggity-app.exe + dual-provider TLS nntp_sim.py.
 * Runs continuous/periodic crawls, downloads (with periodic local-copy cleanup so disk stays bounded),
 * and browsing/search/filter/sort/preview requests while sampling memory, handles, threads,
 * open TCP connections, disk/WAL/log sizes, and response latency every 60s.
 *
 * Usage:
 *   node soak_test.mjs --app-exe <exe> --root <root> --sim-ready <ready.json>
 *     --static-dir <dist> --duration-min 245 --out-jsonl <metrics.jsonl> --out-summary <summary.json>
 */
import fs from "node:fs";
import path from "node:path";
import { execSync } from "node:child_process";
import { ApiClient, launchApp, parseArgs, sleep, snapshotDisk, samplePidStats, defaultQueryAst, median, p95, maxVal } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  root: "",
  simReady: "",
  staticDir: "",
  port: 18500,
  durationMin: 245,
  sampleSec: 60,
  outJsonl: "",
  outSummary: "",
  logFile: "",
});
args.port = Number(args.port);
args.durationMin = Number(args.durationMin);
args.sampleSec = Number(args.sampleSec);

const sim = JSON.parse(fs.readFileSync(args.simReady, "utf8"));
const durationMs = args.durationMin * 60 * 1000;
const startedAt = Date.now();
const endAt = startedAt + durationMs;

function countRunningWorkerPids() {
  try {
    const out = execSync(
      `pwsh -NoProfile -Command "$p = Get-Process -Name bindiggity-media-worker -ErrorAction SilentlyContinue; if ($p) { [pscustomobject]@{count=@($p).Count; ws_mb=[math]::Round((($p | Measure-Object WorkingSet64 -Sum).Sum)/1MB,2)} | ConvertTo-Json -Compress } else { '{\\\"count\\\":0,\\\"ws_mb\\\":0}' }"`,
      { encoding: "utf8", timeout: 8000 }
    ).trim();
    return JSON.parse(out);
  } catch {
    return { count: 0, ws_mb: 0 };
  }
}

console.log(`[soak] Starting ${args.durationMin}m soak test on ${args.root} (port ${args.port})`);
const app = await launchApp({
  appExe: args.appExe,
  root: args.root,
  port: args.port,
  staticDir: args.staticDir,
  extraEnv: { BINDIGGITY_CA_CERT_FILE: sim.ca_pem },
  logFile: args.logFile || path.join(path.dirname(args.outJsonl), "soak-server.log"),
});

fs.mkdirSync(path.dirname(args.outJsonl), { recursive: true });
const jsonl = fs.createWriteStream(args.outJsonl, { flags: "w" });

const errors = [];
const buckets = new Map(); // 15-min bucket -> arrays of latencies
const recordLat = (kind, ms, status) => {
  const b = Math.floor((Date.now() - startedAt) / (15 * 60 * 1000));
  if (!buckets.has(b)) buckets.set(b, { browse: [], search: [], health: [], thumb: [], statusErr: 0 });
  const entry = buckets.get(b);
  entry[kind].push(ms);
  if (status >= 400 || status === 0) entry.statusErr++;
};

let totalBrowse = 0, totalSearch = 0, totalDownloads = 0, totalCrawls = 0, totalThumbs = 0, totalCleaned = 0;

try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);

  // Configure simulated providers & crawltarget group if not already present
  const provRes = await api.req("GET", "/api/v1/providers");
  const provs = provRes.data?.providers ?? provRes.data ?? [];
  let primaryId = provs.find((p) => p.name === "sim-primary")?.endpoint_id;
  if (!primaryId) {
    const cr = await api.req("POST", "/api/v1/providers", {
      name: "sim-primary",
      host: "127.0.0.1",
      port: sim.primary_port,
      tls_mode: "implicit_tls",
      role: "primary",
      max_connections: 4,
      username: "audituser",
      password: "auditpass",
    });
    primaryId = cr.data?.provider?.endpoint_id ?? cr.data?.endpoint_id;
  } else {
    await api.req("PUT", `/api/v1/providers/${primaryId}`, {
      name: "sim-primary",
      host: "127.0.0.1",
      port: sim.primary_port,
      tls_mode: "implicit_tls",
      role: "primary",
      max_connections: 4,
      username: "audituser",
      password: "auditpass",
    });
  }

  // Ensure crawltarget group exists
  const groupsRes = await api.req("GET", "/api/v1/groups");
  const groups = groupsRes.data?.groups ?? groupsRes.data ?? [];
  let crawlGroup = groups.find((g) => g.group_name === "alt.binaries.test.crawltarget");
  let crawlEpochId = null;
  if (!crawlGroup && primaryId) {
    const cg = await api.req("POST", "/api/v1/groups", {
      endpoint_id: String(primaryId),
      group_name: "alt.binaries.test.crawltarget",
      followed: true,
    });
    crawlGroup = cg.data?.group;
    crawlEpochId = cg.data?.epoch_id;
  }
  if (crawlGroup && !crawlEpochId) {
    const cov = await api.req("GET", `/api/v1/groups/${crawlGroup.group_id}/coverage`);
    const p = (cov.data?.providers ?? [])[0];
    if (p?.epoch_id) crawlEpochId = String(p.epoch_id);
  }

  // Pick photo/archive IDs from crawltarget first so thumbnails & downloads hit real yEnc articles served by nntp_sim.py
  const pickScope = crawlGroup ? { scope: "group", value: String(crawlGroup.group_id) } : { scope: "followed_groups" };
  let photoQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 25, { scope: pickScope }) });
  if (!(photoQ.data?.items ?? []).length && crawlGroup) {
    photoQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 25) });
  }
  const photoIds = (photoQ.data?.items ?? []).map((x) => x.file_id).filter(Boolean).slice(0, 12);
  let archQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("archives", 10, { scope: pickScope }) });
  if (!(archQ.data?.items ?? []).length && crawlGroup) {
    archQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("archives", 10) });
  }
  const archIds = (archQ.data?.items ?? []).map((x) => x.file_id).filter(Boolean).slice(0, 4);

  let cycle = 0;
  let lastSample = 0;
  let lastCrawlEnqueue = 0;
  let lastDlEnqueue = 0;

  // Main soak loop (every 20s do browse/search/thumb; every 5m trigger crawl check; every 3m download+cleanup)
  while (Date.now() < endAt) {
    cycle++;
    const now = Date.now();

    // 1. Health check
    const h = await api.req("GET", "/api/v1/health");
    recordLat("health", h.totalMs, h.status);
    if (!h.ok) errors.push({ ts: now, op: "health", status: h.status, err: h.data });

    // 2. Browse rotation (photos, videos, archives, nzb, massive group)
    const types = ["photos", "videos", "archives", "nzb", "unidentified"];
    const ct = types[cycle % types.length];
    const bAst = defaultQueryAst(ct, 100);
    if (cycle % 3 === 0) {
      bAst.sort_keys = [{ field: cycle % 6 === 0 ? "size_bytes" : "filename", direction: "asc", null_ordering: "unknown_last" }];
    }
    const br = await api.req("POST", "/api/v1/query", { ast: bAst });
    recordLat("browse", br.totalMs, br.status);
    totalBrowse++;
    if (!br.ok && br.status !== 409) errors.push({ ts: now, op: `browse_${ct}`, status: br.status });

    // 3. Search rotation
    const terms = ["landscape", "mountain", "sample", "archive", "wildlife", "documentary"];
    const sAst = defaultQueryAst("photos", 50);
    const sr = await api.req("POST", "/api/v1/query", { ast: sAst, search_phrase: terms[cycle % terms.length] });
    recordLat("search", sr.totalMs, sr.status);
    totalSearch++;
    if (!sr.ok && sr.status !== 409) errors.push({ ts: now, op: "search", status: sr.status });

    // 4. Thumbnail check
    if (photoIds.length) {
      const fid = photoIds[cycle % photoIds.length];
      const tr = await api.req("GET", `/api/v1/media/${fid}/thumbnail?edge=256`);
      recordLat("thumb", tr.totalMs, tr.status);
      totalThumbs++;
    }

    // 5. Periodic crawl every 5 minutes (small range slices to keep continuous crawl activity)
    if (crawlGroup && crawlEpochId && now - lastCrawlEnqueue > 5 * 60 * 1000) {
      lastCrawlEnqueue = now;
      const rangeStart = 1 + ((totalCrawls * 5000) % 200000);
      const rangeEnd = rangeStart + 4999;
      const cr = await api.req("POST", "/api/v1/jobs", {
        kind: "header_crawl",
        payload: {
          group_id: String(crawlGroup.group_id),
          group_name: "alt.binaries.test.crawltarget",
          epoch_id: String(crawlEpochId),
          range_start: rangeStart,
          range_end: rangeEnd,
          recrawl: true,
        },
      });
      if (cr.ok) totalCrawls++;
    }

    // 6. Periodic downloads every 3 minutes + clean old local copies so disk stays bounded
    if (now - lastDlEnqueue > 3 * 60 * 1000) {
      lastDlEnqueue = now;
      const pick = (photoIds.length && cycle % 2 === 0) ? photoIds[cycle % photoIds.length] : archIds[cycle % Math.max(1, archIds.length)];
      if (pick) {
        const dr = await api.req("POST", "/api/v1/downloads", { file_id: String(pick) });
        if (dr.ok) totalDownloads++;
      }
      // Keep local copies list small (delete older than 5 copies)
      const dlList = await api.req("GET", "/api/v1/downloads");
      const copies = dlList.data?.local_copies ?? [];
      if (copies.length > 5) {
        for (const c of copies.slice(0, copies.length - 5)) {
          const del = await api.req("DELETE", `/api/v1/downloads/${c.local_copy_id}`);
          if (del.ok) totalCleaned++;
        }
      }
      // Occasionally fetch queue/home endpoints
      await api.req("GET", "/api/v1/downloads/queue");
      await api.req("GET", "/api/v1/jobs");
    }

    // 7. Sample telemetry every sampleSec
    if (now - lastSample >= args.sampleSec * 1000) {
      lastSample = now;
      const proc = samplePidStats(app.pid);
      const worker = countRunningWorkerPids();
      const disk = snapshotDisk(args.root);
      const row = {
        elapsed_min: Number(((now - startedAt) / 60000).toFixed(2)),
        iso: new Date(now).toISOString(),
        proc,
        worker,
        disk,
        totals: { totalBrowse, totalSearch, totalThumbs, totalCrawls, totalDownloads, totalCleaned, errors: errors.length },
      };
      jsonl.write(JSON.stringify(row) + "\n");
      if (Math.round(row.elapsed_min) % 15 === 0) {
        console.log(`[soak] ${row.elapsed_min}m ws=${proc?.ws_mb}MB priv=${proc?.priv_mb}MB handles=${proc?.handles} tcp=${proc?.tcp_conns} wal=${(disk.catalog_wal_bytes / 1048576).toFixed(1)}MB logs=${(disk.logs_bytes / 1048576).toFixed(2)}MB errs=${errors.length}`);
      }
    }

    await sleep(20000);
  }

  // Final sample + graceful shutdown timing
  const finalDisk = snapshotDisk(args.root);
  const finalProc = samplePidStats(app.pid);
  const stopRes = await app.gracefulStop(30000);
  jsonl.end();

  // Check SQLite quick_check after soak (35.78 GB DB: quick_check finishes well within 600s)
  const dbPath = path.join(args.root, "catalog", "catalog.db");
  const integrity = execSync(
    `python -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute('PRAGMA quick_check').fetchone()[0]); c.close()" "${dbPath}"`,
    { encoding: "utf8", timeout: 600000 }
  ).trim();

  const bucketSummary = [];
  for (const [b, v] of [...buckets.entries()].sort((a, b) => a[0] - b[0])) {
    bucketSummary.push({
      bucket_15m: b,
      browse_med_ms: median(v.browse),
      browse_p95_ms: p95(v.browse),
      browse_max_ms: maxVal(v.browse),
      search_med_ms: median(v.search),
      search_max_ms: maxVal(v.search),
      health_med_ms: median(v.health),
      thumb_med_ms: median(v.thumb),
      status_errors: v.statusErr,
    });
  }

  const summary = {
    started_at: new Date(startedAt).toISOString(),
    finished_at: new Date().toISOString(),
    actual_duration_min: Number(((Date.now() - startedAt) / 60000).toFixed(2)),
    totals: { totalBrowse, totalSearch, totalThumbs, totalCrawls, totalDownloads, totalCleaned, errors_count: errors.length },
    errors_sample: errors.slice(0, 30),
    final_proc: finalProc,
    final_disk: finalDisk,
    graceful_stop: stopRes,
    integrity_check: integrity,
    buckets_15m: bucketSummary,
  };
  fs.writeFileSync(args.outSummary, JSON.stringify(summary, null, 2));
  console.log(`[soak] COMPLETE: ${summary.actual_duration_min}m, integrity=${integrity}, errors=${errors.length}`);
} catch (err) {
  jsonl.end();
  await app.stop();
  console.error("[soak] FAILED:", err);
  process.exit(1);
}
