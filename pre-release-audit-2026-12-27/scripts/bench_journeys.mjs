#!/usr/bin/env node
/**
 * Part 3 — Main journey benchmarks & targets + loading-signs audit on root-100m (85% in massive group).
 * Targets: visible reaction <= 100 ms, usable first screen <= 1000 ms, no freeze > 200 ms, zero layout jump (CLS).
 * Runs >= 3 iterations per measurement and reports median, p95, and worst (max).
 *
 * Usage:
 *   node bench_journeys.mjs --app-exe <exe> --root <root-100m> --sim-ready <ready.json>
 *     --static-dir <dist> --label fast|slow --reps 3 --out <out.json>
 */
import fs from "node:fs";
import path from "node:path";
import { ApiClient, launchApp, launchChrome, parseArgs, sleep, defaultQueryAst, summarize, snapshotDisk, samplePidStats } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  root: "",
  simReady: "",
  staticDir: "",
  port: 18600,
  chromePort: 19600,
  label: "fast",
  reps: 3,
  out: "",
});
args.port = Number(args.port);
args.chromePort = Number(args.chromePort);
args.reps = Math.max(3, Number(args.reps));

const sim = JSON.parse(fs.readFileSync(args.simReady, "utf8"));

async function ensureProvidersAndCrawlGroup(api) {
  const provRes = await api.req("GET", "/api/v1/providers");
  const provs = provRes.data?.providers ?? provRes.data ?? [];
  for (const [name, port, role, conns] of [["sim-primary", sim.primary_port, "primary", 8], ["sim-fill", sim.fill_port, "fill", 4]]) {
    const existing = provs.find((p) => p.name === name);
    if (existing) {
      await api.req("PUT", `/api/v1/providers/${existing.endpoint_id}`, {
        name, host: "127.0.0.1", port, tls_mode: "implicit_tls", role, max_connections: conns,
        username: "audituser", password: "auditpass",
      });
    } else {
      await api.req("POST", "/api/v1/providers", {
        name, host: "127.0.0.1", port, tls_mode: "implicit_tls", role, max_connections: conns,
        username: "audituser", password: "auditpass",
      });
    }
  }
  const provRes2 = await api.req("GET", "/api/v1/providers");
  const primaryId = (provRes2.data?.providers ?? []).find((p) => p.name === "sim-primary")?.endpoint_id;
  const gRes = await api.req("GET", "/api/v1/groups");
  const groups = gRes.data?.groups ?? [];
  const massive = groups.find((g) => g.group_name === "alt.binaries.test.massive");
  let crawlGroup = groups.find((g) => g.group_name === "alt.binaries.test.crawltarget");
  let crawlEpochId = null;
  if (!crawlGroup && primaryId) {
    const cr = await api.req("POST", "/api/v1/groups", {
      endpoint_id: String(primaryId), group_name: "alt.binaries.test.crawltarget", followed: true,
    });
    crawlGroup = cr.data?.group;
    crawlEpochId = cr.data?.epoch_id;
  }
  if (crawlGroup && !crawlEpochId) {
    const cov = await api.req("GET", `/api/v1/groups/${crawlGroup.group_id}/coverage`);
    const p = (cov.data?.providers ?? [])[0];
    if (p?.epoch_id) crawlEpochId = String(p.epoch_id);
  }
  return { massiveId: massive ? String(massive.group_id) : "1", crawlGroupId: crawlGroup ? String(crawlGroup.group_id) : null, crawlEpochId: crawlEpochId ? String(crawlEpochId) : null };
}

async function runApiSuite(api, massiveId, reps) {
  const cases = {
    photos_default_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100) }),
    videos_default_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("videos", 100) }),
    archives_default_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("archives", 100) }),
    nzb_default_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("nzb", 100) }),
    massive_group_photos_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { scope: { scope: "group", value: massiveId } }) }),
    massive_group_videos_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("videos", 100, { scope: { scope: "group", value: massiveId } }) }),
    massive_group_archives_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("archives", 100, { scope: { scope: "group", value: massiveId } }) }),
    sort_size_desc: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { sort_keys: [{ field: "size_bytes", direction: "desc", null_ordering: "unknown_last" }] }) }),
    sort_filename_asc: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { sort_keys: [{ field: "filename", direction: "asc", null_ordering: "unknown_last" }] }) }),
    sort_sender_asc: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { sort_keys: [{ field: "sender", direction: "asc", null_ordering: "unknown_last" }] }) }),
    filter_sender_eq: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { member_selector: { node: "leaf", value: { op: "eq", field: "sender", value: "poster001@test.invalid" } } }) }),
    filter_sender_contains: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { member_selector: { node: "leaf", value: { op: "contains", field: "sender", value: "user01" } } }) }),
    filter_ext_jpg: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { member_selector: { node: "leaf", value: { op: "eq", field: "extension", value: "jpg" } } }) }),
    search_common_landscape: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100), search_phrase: "landscape" }),
    search_rare_token: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100), search_phrase: "massive_00050000" }),
    summary_photos: () => api.req("POST", "/api/v1/query/summary", { ast: defaultQueryAst("photos", 100) }),
    facets_photos: () => api.req("POST", "/api/v1/query/facets", {
      scope: { scope: "followed_groups" },
      content_type: "photos",
      member_selector: null,
      search_phrase: null,
      hide_known_incomplete: false,
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
      timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
      dimensions: ["sender", "extension"],
      limit: 50,
    }),
    grouped_sender_photos: () => api.req("POST", "/api/v1/query/grouped", {
      query: { ast: defaultQueryAst("photos", 100), search_phrase: null, branch: null },
      levels: [{ key: "sender", sort_by: "count", direction: "desc" }],
      within: [],
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
      timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
    }),
    grouped_subject_photos: () => api.req("POST", "/api/v1/query/grouped", {
      query: { ast: defaultQueryAst("photos", 100), search_phrase: null, branch: null },
      levels: [{ key: "subject_pattern", sort_by: "count", direction: "desc" }],
      within: [],
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
      timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
    }),
    grouped_date_photos: () => api.req("POST", "/api/v1/query/grouped", {
      query: { ast: defaultQueryAst("photos", 100), search_phrase: null, branch: null },
      levels: [{ key: "date_day", sort_by: "latest_date", direction: "desc" }],
      within: [],
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
      timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
    }),
    thread_nodes_videos: () => api.req("POST", "/api/v1/query/thread-nodes", {
      scope: { scope: "followed_groups" },
      content_type: "videos",
      member_selector: null,
      search_phrase: null,
      hide_known_incomplete: false,
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
      timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
      levels: [
        { key: "group_name", sort_by: "count", direction: "desc" },
        { key: "sender", sort_by: "count", direction: "desc" },
      ],
      path: [],
      leaf_sort_keys: [{ field: "post_date_utc", direction: "desc", null_ordering: "unknown_last" }],
      page_size: 100,
    }),
    sets_projection_photos: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { projection: "sets" }) }),
    list_groups: () => api.req("GET", "/api/v1/groups"),
    list_jobs: () => api.req("GET", "/api/v1/jobs"),
    download_queue: () => api.req("GET", "/api/v1/downloads/queue"),
    storage_diagnostics: () => api.req("GET", "/api/v1/storage/diagnostics", undefined, {}, 60000),
  };

  // Pre-fetch 100 photo file_ids for preview, queue, and delete-many planning journeys
  const sampleRes = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100) });
  const sampleIds = (sampleRes.data?.items ?? []).map((x) => String(x.file_id)).filter(Boolean);
  if (sampleIds.length >= 2) {
    cases.preview_thumbnail_cold = () => api.req("GET", `/api/v1/media/${sampleIds[0]}/thumbnail?edge=256`, undefined, {}, 15000);
    cases.delete_many_manifest_100 = () => api.req("POST", "/api/v1/selections", { action_kind: "delete_local_copy", file_ids: sampleIds.slice(0, 100) });
    cases.delete_many_plan_sender = () => api.req("POST", "/api/v1/categories/delete/plan", {
      scope: { scope: "group", value: massiveId },
      content_type: "photos",
      predicates: [{ node: "leaf", value: { op: "eq", field: "sender", value: "poster001@test.invalid" } }],
      delete_local_copies: false,
      include_protected: false,
    }, {}, 60000);
  }

  const out = {};
  for (const [name, fn] of Object.entries(cases)) {
    const times = [];
    let lastStatus = null, lastPending = null, lastTotal = null, lastItems = null;
    for (let i = 0; i < reps; i++) {
      const r = await fn();
      times.push(r.totalMs);
      lastStatus = r.status;
      lastPending = r.data?.meta?.pending ?? r.data?.pending ?? null;
      lastTotal = r.data?.total_distinct ?? r.data?.total_matching ?? r.data?.work?.id ?? null;
      lastItems = r.data?.items?.length ?? r.data?.branches?.length ?? r.data?.groups?.length ?? r.data?.facets?.length ?? r.data?.headings?.length ?? null;
      await sleep(50);
    }
    out[name] = { ...summarize(times), status: lastStatus, pending: lastPending, total: lastTotal, items: lastItems };
  }

  // Queue round-trip: enqueue 2 files, move second to "first", cancel both (reps)
  if (sampleIds.length >= 2) {
    const qEnq = [], qMove = [], qCancel = [];
    let lastStatuses = {};
    for (let i = 0; i < reps; i++) {
      const e1 = await api.req("POST", "/api/v1/downloads", { file_id: sampleIds[i * 2] ?? sampleIds[0] });
      const e2 = await api.req("POST", "/api/v1/downloads", { file_id: sampleIds[i * 2 + 1] ?? sampleIds[1] });
      qEnq.push(e1.totalMs);
      const id1 = e1.data?.jobs?.[0]?.job_id ?? e1.data?.job?.job_id ?? e1.data?.job_id;
      const id2 = e2.data?.jobs?.[0]?.job_id ?? e2.data?.job?.job_id ?? e2.data?.job_id;
      let mStatus = null, cStatus = null;
      if (id2) {
        const mv = await api.req("POST", "/api/v1/downloads/queue/move", { job_ids: [String(id2)], to: "first" });
        qMove.push(mv.totalMs);
        mStatus = mv.status;
      }
      const cancelIds = [id1, id2].filter(Boolean).map(String);
      if (cancelIds.length) {
        const cn = await api.req("POST", "/api/v1/downloads/queue/change", { job_ids: cancelIds, action: "cancel" });
        qCancel.push(cn.totalMs);
        cStatus = cn.status;
      }
      lastStatuses = { enqueue1: e1.status, enqueue2: e2.status, move: mStatus, cancel: cStatus };
      await sleep(50);
    }
    out.queue_enqueue = { ...summarize(qEnq), status: lastStatuses.enqueue1 };
    out.queue_reorder = { ...summarize(qMove), status: lastStatuses.move };
    out.queue_cancel = { ...summarize(qCancel), status: lastStatuses.cancel };
  }
  return out;
}

async function runUiJourneys(chrome, api, baseUrl) {
  const cdp = chrome.cdp;
  const [ckName, ckVal] = api.cookie.split("=");
  await cdp.send("Network.setCookie", { name: ckName, value: ckVal, url: baseUrl, httpOnly: true, sameSite: "Strict" });

  // Measure cold first-screen render & CLS
  const tNav = performance.now();
  await cdp.send("Page.navigate", { url: baseUrl });
  await cdp.eval(`new Promise(r => {
    window.__cls = 0; window.__longTasks = [];
    try { new PerformanceObserver(l => { for (const e of l.getEntries()) if (!e.hadRecentInput) window.__cls += e.value; }).observe({type:'layout-shift', buffered:true}); } catch {}
    try { new PerformanceObserver(l => { for (const e of l.getEntries()) window.__longTasks.push({dur: Math.round(e.duration), start: Math.round(e.startTime)}); }).observe({type:'longtask', buffered:true}); } catch {}
    const check = () => { if (document.querySelector('h1') && document.querySelectorAll('main').length) r(true); else setTimeout(check, 25); };
    check();
  })`);
  const firstScreenMs = performance.now() - tNav;
  await sleep(1500);

  // Navigate to Discover and measure scroll frame gaps + Grid/Gallery/Details/Threaded switching
  await cdp.eval(`Array.from(document.querySelectorAll('nav a, nav button')).find(e => /discover/i.test(e.innerText))?.click()`);
  await sleep(1500);

  const viewSwitches = {};
  for (const label of ["Gallery", "Details", "Threaded", "Grid"]) {
    const t0 = performance.now();
    const clicked = await cdp.eval(`(() => {
      const b = Array.from(document.querySelectorAll('button')).find(e => (e.innerText.trim() === '${label}' || e.getAttribute('aria-label')?.startsWith('${label}')));
      if (!b) return false; b.click(); return true;
    })()`);
    await cdp.eval(`new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))`);
    const reactMs = performance.now() - t0;
    await sleep(600);
    viewSwitches[label] = { clicked, react_ms: Number(reactMs.toFixed(2)) };
  }

  // Fast scroll sweep measuring rAF gaps & empty frames
  const scrollMetrics = await cdp.eval(`new Promise(resolve => {
    const scroller = document.querySelector('main#main-results') || document.scrollingElement;
    const gaps = [];
    let last = performance.now();
    let maxScroll = scroller.scrollHeight;
    let step = 0;
    const tick = (now) => {
      gaps.push(now - last);
      last = now;
      step++;
      if (step <= 25) {
        scroller.scrollTop = (step / 25) * Math.min(maxScroll, 8000);
        requestAnimationFrame(tick);
      } else {
        scroller.scrollTop = 0;
        const maxGap = Math.max(...gaps);
        const freezes = gaps.filter(g => g > 200).length;
        resolve({ scrollHeight: scroller.scrollHeight, frames: gaps.length, maxGapMs: Number(maxGap.toFixed(2)), freezesOver200ms: freezes });
      }
    };
    requestAnimationFrame(tick);
  })`);

  const cls = await cdp.eval(`Number((window.__cls || 0).toFixed(4))`);
  const longTasks = await cdp.eval(`window.__longTasks || []`);
  const maxLongTask = longTasks.length ? Math.max(...longTasks.map((t) => t.dur)) : 0;

  return {
    first_screen_ms: Number(firstScreenMs.toFixed(2)),
    cls,
    long_tasks_count: longTasks.length,
    max_long_task_ms: maxLongTask,
    freezes_over_200ms: longTasks.filter((t) => t.dur > 200).length,
    view_switches: viewSwitches,
    scroll_metrics: scrollMetrics,
  };
}

const result = { label: args.label, reps: args.reps, ts: new Date().toISOString(), disk_before: snapshotDisk(args.root) };
const app = await launchApp({
  appExe: args.appExe,
  root: args.root,
  port: args.port,
  staticDir: args.staticDir,
  extraEnv: { BINDIGGITY_CA_CERT_FILE: sim.ca_pem },
});
result.startup_health_ms = Number(app.healthMs.toFixed(2));
const chrome = await launchChrome({ port: args.chromePort, width: 1440, height: 900 });

try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);
  const { massiveId, crawlGroupId, crawlEpochId } = await ensureProvidersAndCrawlGroup(api);
  result.massive_group_id = massiveId;

  // Phase A: IDLE
  console.log(`[journeys:${args.label}] Running IDLE suite (${args.reps} reps)...`);
  result.idle_api = await runApiSuite(api, massiveId, args.reps);
  result.idle_ui = await runUiJourneys(chrome, api, app.baseUrl);
  result.idle_proc = samplePidStats(app.pid);

  // Phase B: DURING CRAWL
  if (crawlGroupId && crawlEpochId) {
    console.log(`[journeys:${args.label}] Starting crawl on crawltarget and running DURING-CRAWL suite...`);
    const cr = await api.req("POST", "/api/v1/jobs", {
      kind: "header_crawl",
      payload: {
        group_id: crawlGroupId,
        group_name: "alt.binaries.test.crawltarget",
        epoch_id: crawlEpochId,
        range_start: 1,
        range_end: 500000,
      },
    });
    result.crawl_job_id = cr.data?.job?.job_id ?? cr.data?.job_id ?? null;
    await sleep(1500);
    result.crawl_api = await runApiSuite(api, massiveId, args.reps);
    result.crawl_ui = await runUiJourneys(chrome, api, app.baseUrl);
    result.crawl_proc = samplePidStats(app.pid);
    // Cancel crawl cleanly after measurement
    if (result.crawl_job_id) {
      await api.req("POST", `/api/v1/jobs/${result.crawl_job_id}/cancel`);
    }
  }

  result.disk_after = snapshotDisk(args.root);
  // Quit & reopen timing
  result.graceful_stop = await app.gracefulStop(30000);
  const reopen = await launchApp({
    appExe: args.appExe,
    root: args.root,
    port: args.port + 1,
    staticDir: args.staticDir,
    extraEnv: { BINDIGGITY_CA_CERT_FILE: sim.ca_pem },
  });
  result.reopen_health_ms = Number(reopen.healthMs.toFixed(2));
  await reopen.gracefulStop(20000);
} finally {
  await chrome.close();
  await app.stop();
}

fs.writeFileSync(args.out, JSON.stringify(result, null, 2));
console.log(`[journeys:${args.label}] Saved ${args.out}`);
