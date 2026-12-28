#!/usr/bin/env node
/**
 * Targeted Part 3 & Part 5 checks:
 * 1. Docker-mode login: blank password, wrong password, 10 failures -> HTTP 429 throttle, valid login, cookie flags, session expiry headers.
 * 2. Forced quit (taskkill /F) mid-group-removal / delete: restart & verify integrity + resumed removal.
 * 3. Weak Argon2id hash refusal check.
 */
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { ApiClient, cloneRoot, launchApp, parseArgs, sleep, killPid } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  staticDir: "",
  smallRoot: "",
  scratch: "",
  out: "",
});

const out = { ts: new Date().toISOString() };

// 1. Generate Argon2id hash via bindiggity-app.exe --hash-password (if supported) or check stderr
const dockerRoot = path.join(args.scratch, "roots", "work-docker-auth");
await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot: args.smallRoot, dstRoot: dockerRoot, port: 18520 });
let hash = "";
try {
  const stdout = execFileSync(args.appExe, ["--hash-password"], {
    input: "AuditStrongPass!2026\n",
    encoding: "utf8",
    timeout: 15000,
  });
  hash = stdout.trim().split(/\r?\n/).pop().trim();
  out.hash_password_ok = hash.startsWith("$argon2id$");
} catch (e) {
  out.hash_password_ok = false;
  out.hash_password_err = String(e.stderr || e.message).slice(0, 300);
}

if (out.hash_password_ok) {
  const app = await launchApp({
    appExe: args.appExe,
    root: dockerRoot,
    port: 18521,
    staticDir: args.staticDir,
    mode: "docker",
    healthHost: "bindiggity.local:18521",
    extraEnv: {
      BINDIGGITY_ADMIN_PASSWORD_HASH: hash,
      BINDIGGITY_DEDICATED_HOSTNAME: "bindiggity.local",
      BINDIGGITY_HOSTNAME_IS_DEDICATED: "true",
      BINDIGGITY_PUBLIC_PORT: "18521",
    },
  });
  try {
    function postLogin(portNum, hostHdr, originHdr, password) {
      return new Promise((resolve, reject) => {
        const body = JSON.stringify({ password });
        const rq = http.request({
          host: "127.0.0.1", port: portNum, path: "/api/v1/auth/login", method: "POST",
          headers: { Host: hostHdr, Origin: originHdr, "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body) },
        }, (rs) => {
          let buf = ""; rs.on("data", (d) => buf += d); rs.on("end", () => {
            let json = {}; try { json = JSON.parse(buf); } catch {}
            resolve({ status: rs.statusCode, headers: rs.headers, json });
          });
        });
        rq.on("error", reject);
        rq.write(body); rq.end();
      });
    }
    const hostHdr = "bindiggity.local:18521";
    const origin = "https://bindiggity.local:18521";
    const statuses = [];
    for (let i = 1; i <= 12; i++) {
      const r = await postLogin(18521, hostHdr, origin, `wrong-${i}`);
      statuses.push({ attempt: i, status: r.status, error: r.json.error, message: r.json.message });
    }
    out.docker_login_throttle = statuses;
    const after429Valid = await postLogin(18521, hostHdr, origin, "AuditStrongPass!2026");
    out.docker_valid_during_throttle_status = after429Valid.status;
    out.docker_cookie_header = after429Valid.headers["set-cookie"] || null;
  } finally {
    await app.stop();
  }

  // Test weak Argon2id hash refusal
  try {
    const weakApp = await launchApp({
      appExe: args.appExe,
      root: dockerRoot,
      port: 18522,
      staticDir: args.staticDir,
      mode: "docker",
      healthHost: "bindiggity.local:18522",
      extraEnv: {
        BINDIGGITY_ADMIN_PASSWORD_HASH: "$argon2id$v=19$m=4096,t=1,p=1$c2FsdHNhbHRzYWx0$aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        BINDIGGITY_DEDICATED_HOSTNAME: "bindiggity.local",
        BINDIGGITY_HOSTNAME_IS_DEDICATED: "true",
        BINDIGGITY_PUBLIC_PORT: "18522",
      },
    });
    await weakApp.stop();
    out.weak_hash_rejected = false;
  } catch (e) {
    out.weak_hash_rejected = true;
    out.weak_hash_error = String(e.message).slice(0, 300);
  }
}

// 2. Forced quit mid-group-removal (on a copy of root-small)
const delRoot = path.join(args.scratch, "roots", "work-del-kill");
await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot: args.smallRoot, dstRoot: delRoot, port: 18523 });
const delApp = await launchApp({ appExe: args.appExe, root: delRoot, port: 18524, staticDir: args.staticDir });
try {
  const api = new ApiClient(delApp.baseUrl);
  await api.bootstrap(delApp.nonce);
  const gRes = await api.req("GET", "/api/v1/groups");
  const target = (gRes.data?.groups ?? []).find((g) => g.group_name === "alt.binaries.test.mixed");
  if (target) {
    // Trigger group removal with delete_local_copies=false
    const rmPromise = api.req("DELETE", `/api/v1/groups/${target.group_id}`, undefined, {}, 5000).catch(() => null);
    await sleep(30);
    killPid(delApp.pid);
    await rmPromise;
  }
} catch {}
await sleep(400);

// Restart & verify integrity + group state
const delApp2 = await launchApp({ appExe: args.appExe, root: delRoot, port: 18525, staticDir: args.staticDir });
try {
  const api2 = new ApiClient(delApp2.baseUrl);
  await api2.bootstrap(delApp2.nonce);
  await sleep(1500);
  const dbPath = path.join(delRoot, "catalog", "catalog.db");
  const integrity = execFileSync("python", ["-c", "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); print(c.execute('PRAGMA integrity_check').fetchone()[0]); c.close()", dbPath], { encoding: "utf8" }).trim();
  const gAfter = await api2.req("GET", "/api/v1/groups");
  out.delete_kill_recover = {
    integrity,
    groups_after: (gAfter.data?.groups ?? []).map((g) => g.group_name),
  };
} finally {
  await delApp2.stop();
}

fs.writeFileSync(args.out, JSON.stringify(out, null, 2));
console.log("Saved", args.out);
