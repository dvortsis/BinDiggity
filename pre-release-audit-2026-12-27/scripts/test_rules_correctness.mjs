#!/usr/bin/env node
/**
 * Part 1 — Live Small-Catalog Rules Truth Table & Compatibility Tests (root-small).
 * Executes the 12-case conflict/precedence matrix + live-count vs actual check +
 * legacy/archive->NZB migration check + download-deletion safety check.
 */
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { ApiClient, cloneRoot, launchApp, parseArgs, defaultQueryAst, sleep } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  staticDir: "",
  smallRoot: "",
  simReady: "",
  scratch: "",
  out: "",
});

const sim = JSON.parse(fs.readFileSync(args.simReady, "utf8"));
const workRoot = path.join(args.scratch, "roots", "work-rules-truth");
await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot: args.smallRoot, dstRoot: workRoot, port: 18750 });

const dbPath = path.join(workRoot, "catalog", "catalog.db");
function qsql(sql) {
  return JSON.parse(execFileSync("python", ["-c",
    "import sqlite3,json,sys; c=sqlite3.connect(sys.argv[1]); c.execute('PRAGMA busy_timeout=5000'); r=c.execute(sys.argv[2]).fetchall(); c.close(); print(json.dumps(r))",
    dbPath, sql], { encoding: "utf8" }).trim());
}

const results = { ts: new Date().toISOString(), cases: {} };
const app = await launchApp({
  appExe: args.appExe,
  root: workRoot,
  port: 18751,
  staticDir: args.staticDir,
  extraEnv: { BINDIGGITY_CA_CERT_FILE: sim.ca_pem },
});

try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);

  // Pick concrete test files from root-small
  const photos = qsql("SELECT file_id, display_filename, normalized_sender FROM files WHERE content_type='photos' AND display_filename LIKE 'photo_%' ORDER BY file_id LIMIT 5");
  const setInfo = qsql("SELECT s.set_id, m.file_id FROM sets s JOIN set_members m ON m.set_id=s.set_id WHERE s.content_type='photos' LIMIT 1");
  const f1 = String(photos[0][0]), f1Name = photos[0][1], f1Sender = photos[0][2];
  const f2 = String(photos[1][0]), f2Name = photos[1][1];
  const f3 = String(photos[2][0]);
  const f4 = String(photos[3][0]);
  const testSetId = setInfo.length ? String(setInfo[0][0]) : null;
  const setMemberId = setInfo.length ? String(setInfo[0][1]) : null;

  async function clearAllRules() {
    const res = await api.req("GET", "/api/v1/policies");
    for (const r of res.data?.rules ?? []) {
      await api.req("DELETE", `/api/v1/policies/${r.rule_id}`);
    }
  }
  async function isVisibleInBrowse(fid, ctype = "photos") {
    const r = await api.req("POST", "/api/v1/query", {
      ast: defaultQueryAst(ctype, 500),
    });
    return (r.data?.items ?? []).some((x) => String(x.file_id) === String(fid));
  }
  async function canExportNzb(fid) {
    const r = await api.req("POST", "/api/v1/nzb/export", { file_ids: [String(fid)], allow_incomplete: true });
    return { status: r.status, ok: r.ok };
  }
  async function canGetFile(fid) {
    const r = await api.req("GET", `/api/v1/files/${fid}`);
    return { status: r.status, ok: r.ok };
  }

  // Case 1: hide(predicate) -> hidden in browse, allowed in export/download
  await clearAllRules();
  const r1 = await api.req("POST", "/api/v1/policies", {
    axis: "hide", target_kind: "logical_file", target_id: f1, predicate_json: null, enabled: true,
  });
  results.cases.case1_hide = {
    create_status: r1.status,
    visible_in_browse: await isVisibleInBrowse(f1),
    export_nzb: await canExportNzb(f1),
    get_file: await canGetFile(f1),
  };

  // Case 2: block(logical_file) with auto_delete_on_block=0 -> hidden + export denied
  await clearAllRules();
  const r2 = await api.req("POST", "/api/v1/policies", {
    axis: "block", target_kind: "logical_file", target_id: f1, predicate_json: null, enabled: true,
  });
  results.cases.case2_block_no_autodel = {
    create_status: r2.status,
    visible_in_browse: await isVisibleInBrowse(f1),
    export_nzb: await canExportNzb(f1),
    get_file: await canGetFile(f1),
  };

  // Case 3: hide + block + protect overlap -> hidden, blocked, protected (purge refused)
  await clearAllRules();
  await api.req("POST", "/api/v1/policies", { axis: "hide", target_kind: "logical_file", target_id: f2, predicate_json: null, enabled: true });
  await api.req("POST", "/api/v1/policies", { axis: "block", target_kind: "logical_file", target_id: f2, predicate_json: null, enabled: true });
  await api.req("POST", "/api/v1/policies", { axis: "protect", target_kind: "logical_file", target_id: f2, predicate_json: null, enabled: true });
  const purgeRes = await api.req("DELETE", `/api/v1/files/${f2}/metadata`);
  results.cases.case3_hide_block_protect = {
    visible_in_browse: await isVisibleInBrowse(f2),
    export_nzb: await canExportNzb(f2),
    purge_metadata_status: purgeRes.status,
    purge_metadata_body: purgeRes.data,
  };

  // Case 4: block(predicate) + exception(logical_file) -> visible & export allowed!
  await clearAllRules();
  const predF3 = JSON.stringify({ node: "leaf", value: { op: "contains", field: "filename", value: f1Name } });
  const r4 = await api.req("POST", "/api/v1/policies", {
    axis: "block", target_kind: "predicate", target_id: null, predicate_json: predF3, enabled: true,
  });
  const r4Id = r4.data?.rule?.rule_id;
  await api.req("POST", `/api/v1/policies/${r4Id}/exceptions`, { target_kind: "logical_file", target_id: f1 });
  results.cases.case4_block_predicate_with_exception = {
    rule_id: r4Id,
    visible_in_browse: await isVisibleInBrowse(f1),
    export_nzb: await canExportNzb(f1),
  };

  // Case 5: Live count vs actual (planCategoryPolicy ignores exceptions!)
  const planCount = await api.req("POST", "/api/v1/categories/policy/plan", {
    action: "hide",
    predicates: [JSON.parse(predF3)],
  });
  const actualWithEx = qsql(`SELECT COUNT(*) FROM files WHERE instr(display_filename, '${f1Name}') > 0`)[0][0];
  results.cases.case5_live_count_vs_exception = {
    plan_count_status: planCount.status,
    plan_count_data: planCount.data,
    raw_sql_match: actualWithEx,
    note: "RuleBuilder sends predicates WITHOUT draft.exceptions and with hardcoded action:'hide'",
  };

  // Case 6: source_observation block vs eligible_members (read.rs:505-512 omission!)
  if (testSetId && setMemberId) {
    await clearAllRules();
    const locId = qsql(`SELECT al.location_id FROM file_segments fs JOIN article_locations al ON al.article_id=fs.article_id WHERE fs.file_id=${setMemberId} LIMIT 1`);
    if (locId.length) {
      const srcId = String(locId[0][0]);
      const rSrc = await api.req("POST", "/api/v1/policies", {
        axis: "block", target_kind: "source_observation", target_id: srcId, predicate_json: null, enabled: true,
      });
      const mems = await api.req("GET", `/api/v1/sets/${testSetId}/members?content_type=photos`);
      const stillInSet = (mems.data?.members ?? []).some((m) => String(m.file_id) === setMemberId);
      results.cases.case6_source_observation_in_set = {
        create_status: rSrc.status,
        set_id: testSetId,
        file_id: setMemberId,
        location_id: srcId,
        visible_in_browse: await isVisibleInBrowse(setMemberId),
        still_in_eligible_members: stillInSet,
      };
    }
  }

  // Case 7: auto_delete rule alone (no block, auto_delete_on_block=0) -> keeps file & metadata
  await clearAllRules();
  const r7 = await api.req("POST", "/api/v1/policies", {
    axis: "auto_delete", target_kind: "logical_file", target_id: f3, predicate_json: null, enabled: true,
  });
  results.cases.case7_auto_delete_alone = {
    create_status: r7.status,
    create_body: r7.data,
    visible_in_browse: await isVisibleInBrowse(f3),
    get_file_ok: (await canGetFile(f3)).ok,
  };

  // Case 8: Single-rule flat expression depth (>990 flat OR leaves, <64 KiB)
  await clearAllRules();
  const flatLeaves = Array.from({ length: 1005 }, (_, i) => ({
    node: "leaf", value: { op: "eq", field: "extension", value: `z${i}` },
  }));
  const flatJson = JSON.stringify({ node: "or", value: flatLeaves });
  const r8 = await api.req("POST", "/api/v1/policies", {
    axis: "hide", target_kind: "predicate", target_id: null, predicate_json: flatJson, enabled: true,
  });
  const qAfterFlat = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 25) });
  results.cases.case8_single_rule_flat_depth = {
    payload_bytes: Buffer.byteLength(flatJson),
    save_status: r8.status,
    save_body: r8.status >= 400 ? r8.data : { rule_id: r8.data?.rule?.rule_id },
    query_after_status: qAfterFlat.status,
    query_after_body: qAfterFlat.status >= 400 ? qAfterFlat.data : { items: qAfterFlat.data?.items?.length },
  };
  await clearAllRules();

  // Case 9: Structural hide/block rule with same-target exception allowed by backend
  if (testSetId) {
    const r9 = await api.req("POST", "/api/v1/policies", {
      axis: "hide", target_kind: "real_set", target_id: testSetId, predicate_json: null, enabled: true,
    });
    const r9Id = r9.data?.rule?.rule_id;
    const ex9 = r9Id ? await api.req("POST", `/api/v1/policies/${r9Id}/exceptions`, { target_kind: "real_set", target_id: testSetId }) : null;
    results.cases.case9_structural_hide_with_exception = {
      rule_id: r9Id,
      exception_add_status: ex9?.status,
      exception_add_body: ex9?.data,
    };
  }

  // Case 10: or(archives, nzb) predicate rule creation & match count
  await clearAllRules();
  const archNzbJson = JSON.stringify({
    node: "or",
    value: [
      { node: "leaf", value: { op: "eq", field: "content_type", value: "archives" } },
      { node: "leaf", value: { op: "eq", field: "content_type", value: "nzb" } },
    ],
  });
  const r10 = await api.req("POST", "/api/v1/policies", {
    axis: "hide", target_kind: "predicate", target_id: null, predicate_json: archNzbJson, enabled: true,
  });
  const archQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("archives", 25) });
  const nzbQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("nzb", 25) });
  results.cases.case10_or_archives_nzb = {
    save_status: r10.status,
    archives_items_visible: archQ.data?.items?.length ?? null,
    nzb_items_visible: nzbQ.data?.items?.length ?? null,
  };

  // Case 11: Real-file download safety with block + auto_delete_on_block=0 vs protect
  await clearAllRules();
  const dlFile = String(photos[4][0]);
  const dlRes = await api.req("POST", "/api/v1/downloads", { file_id: dlFile });
  await sleep(1500);
  const copiesBefore = (await api.req("GET", "/api/v1/downloads")).data?.local_copies?.length ?? 0;
  await api.req("POST", "/api/v1/policies", { axis: "block", target_kind: "logical_file", target_id: dlFile, predicate_json: null, enabled: true });
  await sleep(600);
  const copiesAfter = (await api.req("GET", "/api/v1/downloads")).data?.local_copies?.length ?? 0;
  results.cases.case11_block_keeps_local_copy_when_switch_off = {
    download_status: dlRes.status,
    copies_before: copiesBefore,
    copies_after: copiesAfter,
  };

  // Case 12: Protect prevents category delete when include_protected=false
  await clearAllRules();
  await api.req("POST", "/api/v1/policies", { axis: "protect", target_kind: "logical_file", target_id: f4, predicate_json: null, enabled: true });
  const swRes = await api.req("GET", "/api/v1/automation/switches");
  results.cases.case12_switches_default = swRes.data;

  await clearAllRules();
} finally {
  await app.stop();
}

fs.writeFileSync(args.out, JSON.stringify(results, null, 2));
console.log("Saved", args.out);
