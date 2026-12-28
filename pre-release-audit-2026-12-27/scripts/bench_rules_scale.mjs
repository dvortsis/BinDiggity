#!/usr/bin/env node
/**
 * Part 1 — Rules engine scaling benchmark at 1, 10, 100, and 1,000 rules.
 * Measures (idle & during crawl, >=3 reps each, median & worst):
 *   - Save rule time
 *   - Live count / query impact time
 *   - Browse latency under rules (broad text match, many senders, many exceptions, nested OR, overlapping Hide/Block/Protect)
 *   - Toggle / undo (delete) rule time
 *   - Crawl ingest speed with active rule set
 */
import fs from "node:fs";
import { ApiClient, launchApp, parseArgs, sleep, defaultQueryAst, summarize } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  root: "",
  simReady: "",
  staticDir: "",
  port: 18700,
  label: "fast",
  reps: 3,
  out: "",
});
args.port = Number(args.port);
args.reps = Math.max(3, Number(args.reps));

const sim = JSON.parse(fs.readFileSync(args.simReady, "utf8"));

function makeRules(count) {
  const rules = [];
  for (let i = 0; i < count; i++) {
    const bucket = i % 5;
    if (bucket === 0) {
      // Broad text match
      rules.push({
        axis: i % 3 === 0 ? "hide" : (i % 3 === 1 ? "block" : "protect"),
        target_kind: "predicate",
        target_id: null,
        predicate_json: JSON.stringify({ node: "leaf", value: { op: "contains", field: "subject", value: i < 5 ? "a" : `202${i % 6}` } }),
        enabled: true,
      });
    } else if (bucket === 1) {
      // Many senders (OR list of 10 senders)
      const orList = [];
      for (let s = 0; s < 10; s++) {
        const sid = ((i * 7 + s * 13) % 4900) + 51;
        orList.push({ node: "leaf", value: { op: "eq", field: "sender", value: `user${String(sid).padStart(4, "0")}@test.invalid` } });
      }
      rules.push({
        axis: i % 2 === 0 ? "hide" : "block",
        target_kind: "predicate",
        target_id: null,
        predicate_json: JSON.stringify({ node: "or", value: orList }),
        enabled: true,
      });
    } else if (bucket === 2) {
      // Deeply nested OR/AND
      const inner = {
        node: "or",
        value: [
          { node: "and", value: [
            { node: "leaf", value: { op: "contains", field: "filename", value: "sample" } },
            { node: "leaf", value: { op: "gte_i64", field: "size_bytes", value: 100000 } },
          ]},
          { node: "leaf", value: { op: "eq", field: "extension", value: i % 2 === 0 ? "rar" : "jpg" } },
        ],
      };
      rules.push({
        axis: "protect",
        target_kind: "predicate",
        target_id: null,
        predicate_json: JSON.stringify(inner),
        enabled: true,
      });
    } else if (bucket === 3) {
      // Archive / NZB overlap rule
      rules.push({
        axis: i % 2 === 0 ? "hide" : "block",
        target_kind: "predicate",
        target_id: null,
        predicate_json: JSON.stringify({
          node: "or",
          value: [
            { node: "leaf", value: { op: "eq", field: "content_type", value: "archives" } },
            { node: "leaf", value: { op: "eq", field: "content_type", value: "nzb" } },
          ],
        }),
        enabled: true,
      });
    } else {
      // Simple sender rule (targeted for exceptions too)
      const sid = (i % 4900) + 51;
      rules.push({
        axis: i % 3 === 0 ? "protect" : "hide",
        target_kind: "predicate",
        target_id: null,
        predicate_json: JSON.stringify({ node: "leaf", value: { op: "eq", field: "sender", value: `user${String(sid).padStart(4, "0")}@test.invalid` } }),
        enabled: true,
      });
    }
  }
  return rules;
}

const results = { label: args.label, reps: args.reps, ts: new Date().toISOString(), levels: {} };
const app = await launchApp({
  appExe: args.appExe,
  root: args.root,
  port: args.port,
  staticDir: args.staticDir,
  extraEnv: { BINDIGGITY_CA_CERT_FILE: sim.ca_pem },
});

try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);

  // Clean any leftover rules from prior runs
  const existing = await api.req("GET", "/api/v1/policies");
  for (const r of existing.data?.rules ?? []) {
    await api.req("DELETE", `/api/v1/policies/${r.rule_id}`);
  }

  // Pick a sample file ID for exception testing
  const sampleQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 25) });
  const sampleFileIds = (sampleQ.data?.items ?? []).map((x) => x.file_id).filter(Boolean).slice(0, 100);

  // Ensure provider + crawltarget exist for crawl-speed comparison
  const provRes = await api.req("GET", "/api/v1/providers");
  const primary = (provRes.data?.providers ?? []).find((p) => p.name === "sim-primary");
  if (primary) {
    await api.req("PUT", `/api/v1/providers/${primary.endpoint_id}`, {
      name: "sim-primary", host: "127.0.0.1", port: sim.primary_port, tls_mode: "implicit_tls", role: "primary",
      max_connections: 8, username: "audituser", password: "auditpass",
    });
  }
  const gRes = await api.req("GET", "/api/v1/groups");
  let crawlGroup = (gRes.data?.groups ?? []).find((g) => g.group_name === "alt.binaries.test.crawltarget");
  let crawlEpochId = null;
  if (!crawlGroup && primary) {
    const cg = await api.req("POST", "/api/v1/groups", {
      endpoint_id: String(primary.endpoint_id), group_name: "alt.binaries.test.crawltarget", followed: true,
    });
    crawlGroup = cg.data?.group;
    crawlEpochId = cg.data?.epoch_id;
  }
  if (crawlGroup && !crawlEpochId) {
    const cov = await api.req("GET", `/api/v1/groups/${crawlGroup.group_id}/coverage`);
    const p = (cov.data?.providers ?? [])[0];
    if (p?.epoch_id) crawlEpochId = String(p.epoch_id);
  }

  const levels = [1, 10, 100, 1000];
  let createdRuleIds = [];

  for (const level of levels) {
    console.log(`[rules-scale:${args.label}] Preparing ${level} rules...`);
    const needed = level - createdRuleIds.length;
    const payloads = makeRules(level).slice(createdRuleIds.length);
    const bulkSaveTimes = [];
    for (let i = 0; i < payloads.length; i++) {
      const r = await api.req("POST", "/api/v1/policies", payloads[i], {}, 60000);
      if (r.ok) {
        createdRuleIds.push(r.data?.rule?.rule_id ?? r.data?.rule_id);
        bulkSaveTimes.push(r.totalMs);
      } else {
        console.log(`  WARN rule save failed at #${createdRuleIds.length + 1}: ${r.status} ${JSON.stringify(r.data).slice(0, 160)}`);
        if (i > 5) break;
      }
    }

    // Add up to 25 exceptions on first rule when level >= 100
    if (level === 100 && createdRuleIds.length && sampleFileIds.length) {
      for (const fid of sampleFileIds.slice(0, 25)) {
        await api.req("POST", `/api/v1/policies/${createdRuleIds[0]}/exceptions`, {
          target_kind: "logical_file", target_id: String(fid),
        });
      }
    }

    // Measure save/toggle/browse/live-count/delete idle
    const browseTimes = [], saveOneTimes = [], toggleTimes = [], deleteTimes = [], liveCountTimes = [];
    for (let rep = 0; rep < args.reps; rep++) {
      // Browse page 1 with active rule set
      const br = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100) }, {}, 60000);
      browseTimes.push(br.totalMs);

      // Save one extra rule (broad text match)
      const sr = await api.req("POST", "/api/v1/policies", {
        axis: "hide",
        target_kind: "predicate",
        target_id: null,
        predicate_json: JSON.stringify({ node: "leaf", value: { op: "contains", field: "subject", value: "sample" } }),
        enabled: true,
      }, {}, 60000);
      saveOneTimes.push(sr.totalMs);
      const tmpId = sr.data?.rule?.rule_id ?? sr.data?.rule_id;

      // Live count / summary estimate for that predicate
      const lc = await api.req("POST", "/api/v1/query/summary", {
        ast: defaultQueryAst("photos", 100, {
          member_selector: { node: "leaf", value: { op: "contains", field: "subject", value: "sample" } },
        }),
      }, {}, 60000);
      liveCountTimes.push(lc.totalMs);

      if (tmpId !== undefined) {
        const tg = await api.req("POST", `/api/v1/policies/${tmpId}/toggle`, { enabled: false }, {}, 60000);
        toggleTimes.push(tg.totalMs);
        const dl = await api.req("DELETE", `/api/v1/policies/${tmpId}`, undefined, {}, 60000);
        deleteTimes.push(dl.totalMs);
      }
    }

    // Also measure during a small crawl slice (5000 articles)
    let crawlBrowseTimes = [];
    let crawlSpeedAps = null;
    if (crawlGroup && crawlEpochId) {
      const baseRange = args.label === "slow" ? 450000 : 400000;
      const startNum = baseRange + (levels.indexOf(level) * 5000);
      const cj = await api.req("POST", "/api/v1/jobs", {
        kind: "header_crawl",
        payload: {
          group_id: String(crawlGroup.group_id),
          group_name: "alt.binaries.test.crawltarget",
          epoch_id: String(crawlEpochId),
          range_start: startNum,
          range_end: startNum + 4999,
          recrawl: true,
        },
      });
      const jid = cj.data?.job?.job_id ?? cj.data?.job_id;
      const tCrawl = performance.now();
      await sleep(800);
      for (let rep = 0; rep < args.reps; rep++) {
        const br = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 100) }, {}, 60000);
        crawlBrowseTimes.push(br.totalMs);
      }
      // Poll briefly for crawl finish
      for (let k = 0; k < 25; k++) {
        const jl = await api.req("GET", "/api/v1/jobs");
        const j = (jl.data?.jobs ?? []).find((x) => String(x.job_id) === String(jid));
        if (!j || ["succeeded", "failed", "cancelled"].includes(j.state)) {
          const secs = (performance.now() - tCrawl) / 1000;
          crawlSpeedAps = Number((5000 / Math.max(0.1, secs)).toFixed(1));
          break;
        }
        await sleep(500);
      }
      if (jid) await api.req("POST", `/api/v1/jobs/${jid}/cancel`);
    }

    results.levels[String(level)] = {
      active_rules: createdRuleIds.length,
      bulk_save: summarize(bulkSaveTimes),
      idle_browse: summarize(browseTimes),
      idle_save_one: summarize(saveOneTimes),
      idle_live_count: summarize(liveCountTimes),
      idle_toggle: summarize(toggleTimes),
      idle_undo_delete: summarize(deleteTimes),
      crawl_browse: summarize(crawlBrowseTimes),
      crawl_approx_articles_per_sec: crawlSpeedAps,
    };
    console.log(`  level=${level}: active=${createdRuleIds.length} browse_med=${results.levels[String(level)].idle_browse.median_ms}ms save_med=${results.levels[String(level)].idle_save_one.median_ms}ms live_count_med=${results.levels[String(level)].idle_live_count.median_ms}ms`);
  }

  // Cleanup rules created by benchmark so root stays clean
  for (const id of createdRuleIds) {
    await api.req("DELETE", `/api/v1/policies/${id}`);
  }
} finally {
  await app.stop();
}

fs.writeFileSync(args.out, JSON.stringify(results, null, 2));
console.log(`[rules-scale:${args.label}] Saved ${args.out}`);
