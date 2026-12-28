#!/usr/bin/env node
/**
 * Part 4 — Massive groups scale curve (small / ~1M files / ~18.5M files & 100M posts)
 * plus EXPLAIN QUERY PLAN attribution (Database vs Server vs Page vs Design).
 */
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { ApiClient, launchApp, parseArgs, defaultQueryAst, summarize, sleep } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  staticDir: "",
  root: "",
  label: "100m",
  port: 18800,
  reps: 3,
  out: "",
});
args.port = Number(args.port);
args.reps = Math.max(3, Number(args.reps));

const dbPath = path.join(args.root, "catalog", "catalog.db");
const explainQueries = {
  files_massive_date_desc: `SELECT file_id, post_date_utc FROM file_groups WHERE group_id=1 AND kind=0 ORDER BY post_date_utc DESC, file_id DESC LIMIT 100`,
  files_deep_offset_100k: `SELECT file_id FROM file_groups WHERE group_id=1 AND kind=0 ORDER BY post_date_utc DESC, file_id DESC LIMIT 100 OFFSET 100000`,
  count_all_photos: `SELECT COUNT(*) FROM files WHERE content_type='photos'`,
  count_group_file_counts: `SELECT SUM(file_count) FROM group_file_counts WHERE kind=0`,
  filter_sender_eq_photos: `SELECT file_id FROM files WHERE content_type='photos' AND normalized_sender='poster001@test.invalid' LIMIT 100`,
  filter_sender_like_unid: `SELECT file_id FROM files WHERE content_type='unidentified' AND normalized_sender LIKE '%user01%' LIMIT 100`,
  fts_common_landscape: `SELECT rowid FROM files_fts WHERE files_fts MATCH 'landscape' LIMIT 100`,
  sort_size_desc_photos: `SELECT file_id FROM files WHERE content_type='photos' ORDER BY known_bytes DESC, file_id DESC LIMIT 100`,
  sort_filename_asc_photos: `SELECT file_id FROM files WHERE content_type='photos' ORDER BY display_filename ASC, file_id ASC LIMIT 100`,
};

function runExplains(db) {
  const py = `import sqlite3, json, sys, time
c = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True)
c.execute("PRAGMA busy_timeout=5000")
qs = json.loads(sys.argv[2])
out = {}
for name, sql in qs.items():
    plan = [" | ".join(str(x) for x in r) for r in c.execute("EXPLAIN QUERY PLAN " + sql).fetchall()]
    t0 = time.perf_counter()
    try:
        c.execute(sql).fetchall()
        ms = round((time.perf_counter() - t0) * 1000, 2)
        err = None
    except Exception as e:
        ms = None
        err = str(e)
    out[name] = {"plan": plan, "ro_sqlite_ms": ms, "error": err}
# Also grab row counts
out["_counts"] = {
    "posts": c.execute("SELECT COUNT(*) FROM articles").fetchone()[0] if len(sys.argv) < 4 else None,
}
c.close()
print(json.dumps(out))`;
  return JSON.parse(execFileSync("python", ["-c", py, db, JSON.stringify(explainQueries), "skip-art-count"], { encoding: "utf8", timeout: 180000 }).trim());
}

const out = { label: args.label, ts: new Date().toISOString(), explains: null, api: {} };
console.log(`[scale:${args.label}] Running EXPLAIN QUERY PLAN & direct read-only SQLite timings...`);
out.explains = runExplains(dbPath);

const app = await launchApp({ appExe: args.appExe, root: args.root, port: args.port, staticDir: args.staticDir });
try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);
  const gRes = await api.req("GET", "/api/v1/groups");
  const massive = (gRes.data?.groups ?? []).find((g) => g.group_name === "alt.binaries.test.massive");
  const gid = massive ? String(massive.group_id) : "1";

  const cases = {
    browse_massive_p1: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { scope: { scope: "group", value: gid } }) }),
    browse_unlimited_400: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 400, { scope: { scope: "group", value: gid } }) }),
    browse_5000: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 5000, { scope: { scope: "group", value: gid } }) }),
    summary_massive: () => api.req("POST", "/api/v1/query/summary", { ast: defaultQueryAst("photos", 100, { scope: { scope: "group", value: gid } }) }),
    facets_massive: () => api.req("POST", "/api/v1/query/facets", {
      scope: { scope: "group", value: gid },
      content_type: "photos",
      member_selector: null,
      search_phrase: null,
      hide_known_incomplete: false,
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
      timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
      dimensions: ["sender", "extension"],
      limit: 50,
    }),
    grouped_sender_massive: () => api.req("POST", "/api/v1/query/grouped", {
      query: { ast: defaultQueryAst("photos", 100, { scope: { scope: "group", value: gid } }), search_phrase: null, branch: null },
      levels: [{ key: "sender", sort_by: "count", direction: "desc" }],
      within: [],
      evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
      timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
    }),
    sort_size_massive: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { scope: { scope: "group", value: gid }, sort_keys: [{ field: "size_bytes", direction: "desc", null_ordering: "unknown_last" }] }) }),
    search_common_massive: () => api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100, { scope: { scope: "group", value: gid } }), search_phrase: "landscape" }),
  };

  for (const [k, fn] of Object.entries(cases)) {
    const times = [];
    let meta = {};
    for (let i = 0; i < args.reps; i++) {
      const r = await fn();
      times.push(r.totalMs);
      meta = { status: r.status, pending: r.data?.meta?.pending ?? r.data?.pending ?? null, total: r.data?.total_distinct ?? r.data?.total_matching ?? null, items: r.data?.items?.length ?? r.data?.groups?.length ?? r.data?.facets?.length ?? r.data?.headings?.length ?? null };
      await sleep(50);
    }
    out.api[k] = { ...summarize(times), ...meta };
  }
} finally {
  await app.stop();
}

fs.writeFileSync(args.out, JSON.stringify(out, null, 2));
console.log(`[scale:${args.label}] Saved ${args.out}`);
