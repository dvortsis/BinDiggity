#!/usr/bin/env node
/**
 * Part 5 — Schema upgrades (v18, v20, v21-large -> v22), .nzb category migration timing,
 * legacy archive rule migration, interrupted upgrade safety, and Tier B backup restore.
 */
import fs from "node:fs";
import path from "node:path";
import { execFileSync, execSync } from "node:child_process";
import { ApiClient, cloneRoot, defaultQueryAst, launchApp, parseArgs, sleep, killPid } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  staticDir: "",
  scratch: "",
  out: "",
});

function copyDir(src, dst) {
  if (fs.existsSync(dst)) fs.rmSync(dst, { recursive: true, force: true });
  fs.cpSync(src, dst, { recursive: true });
}

function querySqlite(dbPath, sql) {
  const py = `import sqlite3, json, sys
c = sqlite3.connect(sys.argv[1])
c.execute("PRAGMA busy_timeout=5000")
rows = c.execute(sys.argv[2]).fetchall()
c.close()
print(json.dumps(rows))`;
  const out = execFileSync("python", ["-c", py, dbPath, sql], {
    encoding: "utf8",
    timeout: 60000,
  });
  return JSON.parse(out.trim());
}

function queryBefore(root) {
  const db = path.join(root, "catalog", "catalog.db");
  const ver = querySqlite(db, "SELECT MAX(version) FROM schema_migrations")[0][0];
  const nzbInArch = querySqlite(db, "SELECT COUNT(*) FROM files WHERE extension='nzb' AND content_type='archives'")[0][0];
  const nzbInNzb = querySqlite(db, "SELECT COUNT(*) FROM files WHERE content_type='nzb'")[0][0];
  const totalFiles = querySqlite(db, "SELECT COUNT(*) FROM files")[0][0];
  const totalArts = querySqlite(db, "SELECT COUNT(*) FROM articles")[0][0];
  const rules = querySqlite(db, "SELECT rule_id, axis, target_kind, predicate_json, enabled FROM policy_rules ORDER BY rule_id");
  return { ver, nzbInArch, nzbInNzb, totalFiles, totalArts, rules };
}

async function waitForNzbMigration(api, dbPath, maxWaitMs = 180000) {
  const t0 = performance.now();
  let remaining = -1;
  while (performance.now() - t0 < maxWaitMs) {
    remaining = querySqlite(dbPath, "SELECT COUNT(*) FROM files WHERE extension='nzb' AND content_type='archives'")[0][0];
    if (remaining === 0) {
      return { finished: true, elapsed_ms: Number((performance.now() - t0).toFixed(2)), remaining: 0 };
    }
    await sleep(500);
  }
  return { finished: false, elapsed_ms: Number((performance.now() - t0).toFixed(2)), remaining };
}

async function testUpgrade(name, srcRoot, port) {
  const workRoot = path.join(args.scratch, "roots", `work-${name}`);
  await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot, dstRoot: workRoot, port });
  const dbPath = path.join(workRoot, "catalog", "catalog.db");
  const before = queryBefore(workRoot);

  // Take a Tier B backup of v21-large before upgrading via sqlite3 backup API so we can test restore later
  let preBackupPath = null;
  if (name === "v21-large") {
    preBackupPath = path.join(args.scratch, "roots", "pre-upgrade-v21.db");
    execSync(`python -c "import sqlite3,sys; s=sqlite3.connect(sys.argv[1]); d=sqlite3.connect(sys.argv[2]); s.backup(d); d.close(); s.close()" "${dbPath}" "${preBackupPath}"`);
  }

  const app = await launchApp({ appExe: args.appExe, root: workRoot, port, staticDir: args.staticDir });
  try {
    const api = new ApiClient(app.baseUrl);
    await api.bootstrap(app.nonce);
    const nzbMove = await waitForNzbMigration(api, dbPath, name === "v21-large" ? 300000 : 60000);
    const after = queryBefore(workRoot);
    const integrity = querySqlite(dbPath, "PRAGMA integrity_check")[0][0];
    const groupsCount = querySqlite(dbPath, "SELECT COUNT(*) FROM newsgroups")[0][0];
    const groupCountsTable = querySqlite(dbPath, "SELECT kind, SUM(file_count) FROM group_file_counts GROUP BY kind ORDER BY kind");
    const actualCounts = querySqlite(dbPath, "SELECT content_type, COUNT(*) FROM files GROUP BY content_type ORDER BY content_type");

    // Verify API sees NZB files under content_type='nzb'
    const nzbQ = await api.req("POST", "/api/v1/query", {
      ast: defaultQueryAst("nzb", 25),
    });
    const policyRes = await api.req("GET", "/api/v1/policies");

    return {
      name,
      startup_health_ms: Number(app.healthMs.toFixed(2)),
      before,
      after,
      nzb_migration: nzbMove,
      integrity,
      groups_count: groupsCount,
      group_file_counts_by_kind: groupCountsTable,
      actual_files_by_type: actualCounts,
      api_nzb_status: nzbQ.status,
      api_nzb_total: nzbQ.data?.total_distinct ?? null,
      api_nzb_items: nzbQ.data?.items?.length ?? null,
      api_policies_after: policyRes.data?.rules ?? [],
    };
  } finally {
    await app.stop();
  }
}

async function testInterruptedUpgradeAndRestore(srcRoot, port) {
  const workRoot = path.join(args.scratch, "roots", "work-interrupted-v21");
  await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot, dstRoot: workRoot, port });
  const dbPath = path.join(workRoot, "catalog", "catalog.db");
  const before = queryBefore(workRoot);

  // Start app and kill it aggressively after ~300ms (mid-migration or mid-NZB step)
  const { spawn } = await import("node:child_process");
  const env = {
    ...process.env,
    BINDIGGITY_BIND: `127.0.0.1:${port}`,
    BINDIGGITY_MODE: "loopback",
    BINDIGGITY_DATA_ROOT: workRoot,
    BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
    BINDIGGITY_STATIC_DIR: args.staticDir,
  };
  const proc = spawn(args.appExe, [], { env, stdio: "ignore" });
  await sleep(350);
  killPid(proc.pid);
  await sleep(500);

  const midCheck = (() => {
    try {
      return {
        integrity: querySqlite(dbPath, "PRAGMA integrity_check")[0][0],
        state: queryBefore(workRoot),
      };
    } catch (e) {
      return { error: String(e) };
    }
  })();

  // Restart and let it recover / finish
  const app2 = await launchApp({ appExe: args.appExe, root: workRoot, port, staticDir: args.staticDir });
  let afterRecovery = null;
  let backupReceipt = null;
  let restoreResult = null;
  try {
    const api = new ApiClient(app2.baseUrl);
    await api.bootstrap(app2.nonce);
    const nzbMove = await waitForNzbMigration(api, dbPath, 180000);
    const after = queryBefore(dbPath ? workRoot : workRoot);
    const integrity = querySqlite(dbPath, "PRAGMA integrity_check")[0][0];
    afterRecovery = { nzb_migration: nzbMove, after, integrity };

    // Also test Tier B backup on the upgraded root (small v20 root for speed, or v21-large)
    const bkRes = await api.req("POST", "/api/v1/backups", { tier: "tier_b" }, {}, 180000);
    backupReceipt = { status: bkRes.status, ms: Number(bkRes.totalMs.toFixed(2)), data: bkRes.data };
  } finally {
    await app2.stop();
  }

  // Test CLI --restore-tier-b if backup succeeded
  const receiptFile = backupReceipt?.data?.receipt?.relative_path || backupReceipt?.data?.relative_path;
  if (receiptFile) {
    const fullBk = path.join(workRoot, receiptFile);
    const restoreRoot = path.join(args.scratch, "roots", "work-restore-check");
    await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot: workRoot, dstRoot: restoreRoot, port: port + 1 });
    try {
      const t0 = performance.now();
      const out = execSync(
        `"${args.appExe}" --restore-tier-b "${fullBk}"`,
        {
          env: {
            ...process.env,
            BINDIGGITY_DATA_ROOT: restoreRoot,
            BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
          },
          encoding: "utf8",
          timeout: 180000,
        }
      );
      const ms = Number((performance.now() - t0).toFixed(2));
      const rIntegrity = querySqlite(path.join(restoreRoot, "catalog", "catalog.db"), "PRAGMA integrity_check")[0][0];
      const rFiles = querySqlite(path.join(restoreRoot, "catalog", "catalog.db"), "SELECT COUNT(*) FROM files")[0][0];
      restoreResult = { ok: true, ms, integrity: rIntegrity, files: rFiles, out: out.slice(-500) };
    } catch (e) {
      restoreResult = { ok: false, error: String(e).slice(0, 800) };
    }
  }

  return { before, midCheck, afterRecovery, backupReceipt, restoreResult };
}

const results = { ts: new Date().toISOString(), upgrades: {}, interrupted_and_restore: null };
for (const [name, port] of [["v18", 18210], ["v20", 18211], ["v21-large", 18212]]) {
  const src = path.join(args.scratch, "roots", `root-upgrade-${name}`);
  if (fs.existsSync(src)) {
    console.log(`Testing upgrade ${name}...`);
    results.upgrades[name] = await testUpgrade(name, src, port);
    console.log(`  done: v${results.upgrades[name].before.ver} -> v${results.upgrades[name].after.ver}, nzb moved in ${results.upgrades[name].nzb_migration.elapsed_ms}ms, remaining=${results.upgrades[name].nzb_migration.remaining}`);
  }
}
const v21Src = path.join(args.scratch, "roots", "root-upgrade-v21-large");
if (fs.existsSync(v21Src)) {
  console.log("Testing interrupted v21 upgrade + recovery + Tier B backup/restore...");
  results.interrupted_and_restore = await testInterruptedUpgradeAndRestore(v21Src, 18213);
}
fs.writeFileSync(args.out, JSON.stringify(results, null, 2));
console.log("Saved", args.out);
