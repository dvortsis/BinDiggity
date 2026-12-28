#!/usr/bin/env node
/**
 * Part 5 — Live checks: first-use walkthrough, privacy/outbound requests, security/auth/CSRF/headers,
 * log secret scrubbing, hostile filenames, accuracy cross-check vs SQLite, accessibility (AX tree,
 * keyboard, 200% zoom, prefers-reduced-motion).
 */
import fs from "node:fs";
import path from "node:path";
import { execFileSync, execSync } from "node:child_process";
import { ApiClient, cloneRoot, launchApp, launchChrome, parseArgs, sleep, defaultQueryAst } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  staticDir: "",
  smallRoot: "",
  simReady: "",
  scratch: "",
  out: "",
});

function querySqlite(dbPath, sql) {
  const py = `import sqlite3, json, sys
c = sqlite3.connect(sys.argv[1])
rows = c.execute(sys.argv[2]).fetchall()
c.close()
print(json.dumps(rows))`;
  return JSON.parse(execFileSync("python", ["-c", py, dbPath, sql], { encoding: "utf8" }).trim());
}

const report = { ts: new Date().toISOString() };

// 1. Clean empty root first-use + outbound network capture
const emptyRoot = path.join(args.scratch, "roots", "root-firstuse");
if (fs.existsSync(emptyRoot)) fs.rmSync(emptyRoot, { recursive: true, force: true });
const emptyApp = await launchApp({
  appExe: args.appExe,
  root: emptyRoot,
  port: 18301,
  staticDir: args.staticDir,
  logFile: path.join(args.scratch, "raw", "firstuse-server.log"),
});
const chrome1 = await launchChrome({ port: 19301, width: 1440, height: 900 });
try {
  const outbound = [];
  chrome1.cdp.on("Network.requestWillBeSent", (p) => {
    const u = p.request?.url || "";
    if (!u.startsWith(emptyApp.baseUrl) && !u.startsWith("data:") && !u.startsWith("blob:") && !u.startsWith("about:")) {
      outbound.push(u);
    }
  });
  await chrome1.cdp.send("Page.navigate", { url: `${emptyApp.baseUrl}/#bootstrap=${encodeURIComponent(emptyApp.nonce)}` });
  await sleep(1800);
  const firstUseText = await chrome1.cdp.eval(`document.body.innerText.slice(0, 2000)`);
  const homeHeading = await chrome1.cdp.eval(`document.querySelector('h1')?.innerText || ''`);
  const cspHeader = await fetch(emptyApp.baseUrl + "/").then((r) => ({
    csp: r.headers.get("content-security-policy"),
    xfo: r.headers.get("x-frame-options"),
    xcto: r.headers.get("x-content-type-options"),
    referrer: r.headers.get("referrer-policy"),
    cache: r.headers.get("cache-control"),
    setCookie: r.headers.get("set-cookie"),
  }));
  // Check unauthenticated API rejection & CSRF/Origin enforcement
  const unauthRes = await fetch(`${emptyApp.baseUrl}/api/v1/groups`);
  const badOrigin = await fetch(`${emptyApp.baseUrl}/api/v1/auth/bootstrap`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: "https://evil.example" },
    body: JSON.stringify({ nonce: "wrong" }),
  });
  const reusedNonce = await fetch(`${emptyApp.baseUrl}/api/v1/auth/bootstrap`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: emptyApp.baseUrl },
    body: JSON.stringify({ nonce: emptyApp.nonce }),
  });
  const reusedNonceBody = await reusedNonce.text();

  // Check About page links / outbound
  await chrome1.cdp.eval(`Array.from(document.querySelectorAll('nav a, nav button')).find(e => /about/i.test(e.innerText))?.click()`);
  await sleep(600);
  const aboutLinks = await chrome1.cdp.eval(`Array.from(document.querySelectorAll('a[href]')).map(a => ({ text: a.innerText.trim(), href: a.href }))`);

  // Check TCP listeners for emptyApp PID (verify loopback only!)
  const listeners = execSync(
    `pwsh -NoProfile -Command "Get-NetTCPConnection -OwningProcess ${emptyApp.pid} -State Listen -ErrorAction SilentlyContinue | Select-Object LocalAddress,LocalPort | ConvertTo-Json -Compress"`,
    { encoding: "utf8" }
  ).trim();

  // Secret scan in server log & runtime dir
  const serverLog = fs.existsSync(path.join(args.scratch, "raw", "firstuse-server.log"))
    ? fs.readFileSync(path.join(args.scratch, "raw", "firstuse-server.log"), "utf8")
    : "";
  const appLogsDir = path.join(emptyRoot, "logs");
  let allAppLogs = "";
  if (fs.existsSync(appLogsDir)) {
    for (const f of fs.readdirSync(appLogsDir)) {
      allAppLogs += fs.readFileSync(path.join(appLogsDir, f), "utf8");
    }
  }
  const combinedLogs = serverLog + allAppLogs;

  report.first_use_and_security = {
    home_heading: homeHeading,
    first_use_text_excerpt: firstUseText,
    outbound_browser_requests: outbound,
    security_headers: cspHeader,
    unauth_groups_status: unauthRes.status,
    bad_origin_bootstrap_status: badOrigin.status,
    reused_nonce_status: reusedNonce.status,
    reused_nonce_body: reusedNonceBody,
    about_links: aboutLinks,
    tcp_listeners: listeners,
    nonce_leaked_in_logs: emptyApp.nonce ? combinedLogs.includes(emptyApp.nonce) : false,
  };
} finally {
  await chrome1.close();
  await emptyApp.stop();
}

// 2. Against root-small: accuracy cross-check, hostile filenames, a11y, 200% zoom, reduced motion
const smallWork = path.join(args.scratch, "roots", "work-small-p5");
await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot: args.smallRoot, dstRoot: smallWork, port: 18302 });

const app2 = await launchApp({
  appExe: args.appExe,
  root: smallWork,
  port: 18302,
  staticDir: args.staticDir,
  extraEnv: args.simReady ? { BINDIGGITY_CA_CERT_FILE: JSON.parse(fs.readFileSync(args.simReady, "utf8")).ca_pem } : {},
});
const chrome2 = await launchChrome({ port: 19302, width: 1440, height: 900 });
try {
  const api = new ApiClient(app2.baseUrl);
  await api.bootstrap(app2.nonce);
  const dbPath = path.join(smallWork, "catalog", "catalog.db");

  // SQLite ground truth counts
  const dbByType = Object.fromEntries(querySqlite(dbPath, "SELECT content_type, COUNT(*) FROM files GROUP BY content_type"));
  const dbTotal = querySqlite(dbPath, "SELECT COUNT(*) FROM files")[0][0];
  const apiByType = {};
  for (const t of ["photos", "videos", "archives", "nzb", "unidentified"]) {
    const r = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst(t, 25) });
    apiByType[t] = { status: r.status, total_distinct: r.data?.total_distinct, pending: r.data?.meta?.pending };
  }
  const groupsRes = await api.req("GET", "/api/v1/groups");
  const diagRes = await api.req("GET", "/api/v1/storage/diagnostics");

  // Hostile NZB preview/import test (path traversal, NTFS reserved name, XSS, RTL override, long name)
  const hostileNzb = `<?xml version="1.0" encoding="UTF-8"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
  <file poster="hostile@test.invalid" date="1760000000" subject="&quot;../../evil.jpg&quot; yEnc (1/1)">
    <groups><group>alt.binaries.test.photos</group></groups>
    <segments><segment bytes="100" number="1">hostile-1@audit.test.invalid</segment></segments>
  </file>
  <file poster="hostile@test.invalid" date="1760000000" subject="&quot;CON.jpg&quot; yEnc (1/1)">
    <groups><group>alt.binaries.test.photos</group></groups>
    <segments><segment bytes="100" number="1">hostile-2@audit.test.invalid</segment></segments>
  </file>
  <file poster="hostile@test.invalid" date="1760000000" subject="&quot;&lt;script&gt;window.__xss=1&lt;/script&gt;.jpg&quot; yEnc (1/1)">
    <groups><group>alt.binaries.test.photos</group></groups>
    <segments><segment bytes="100" number="1">hostile-3@audit.test.invalid</segment></segments>
  </file>
  <file poster="hostile@test.invalid" date="1760000000" subject="&quot;safe\u202egpj.exe&quot; yEnc (1/1)">
    <groups><group>alt.binaries.test.photos</group></groups>
    <segments><segment bytes="100" number="1">hostile-4@audit.test.invalid</segment></segments>
  </file>
</nzb>`;
  const impRes = await api.req("POST", "/api/v1/nzb/import", { xml: hostileNzb });

  // Malformed NZB test
  const badNzbRes = await api.req("POST", "/api/v1/nzb/preview", { xml: "<nzb><unclosed>" });
  // Empty NZB test
  const emptyNzbRes = await api.req("POST", "/api/v1/nzb/preview", { xml: "" });
  // Provider credential secret leak check in logs
  const badProv = await api.req("POST", "/api/v1/providers", {
    name: "SecretCheck",
    host: "127.0.0.1",
    port: 15999,
    tls_mode: "implicit_tls",
    role: "fill",
    max_connections: 1,
    username: "auditsecretuser",
    password: "SuperUniqueSecretValue_987654!",
  });

  // Load workspace in Chrome using a fresh nonce? Reuse session via cookie? Better: inject cookie via Network.setCookie
  const [ckName, ckVal] = api.cookie.split("=");
  await chrome2.cdp.send("Network.setCookie", {
    name: ckName,
    value: ckVal,
    url: app2.baseUrl,
    httpOnly: true,
    sameSite: "Strict",
  });
  await chrome2.cdp.send("Page.navigate", { url: app2.baseUrl });
  await sleep(1800);

  // Check XSS didn't fire
  const xssTriggered = await chrome2.cdp.eval(`Boolean(window.__xss)`);

  // Navigate to Discover -> check AX landmarks, missing labels, zoom 200%, reduced motion
  await chrome2.cdp.eval(`Array.from(document.querySelectorAll('nav a, nav button')).find(e => /discover/i.test(e.innerText))?.click()`);
  await sleep(1200);
  const a11yAudit = await chrome2.cdp.eval(`(() => {
    const imgsNoAlt = Array.from(document.querySelectorAll('img')).filter(i => !i.hasAttribute('alt')).length;
    const btnsNoName = Array.from(document.querySelectorAll('button')).filter(b => {
      const txt = (b.innerText || '').trim();
      return !txt && !b.getAttribute('aria-label') && !b.getAttribute('title');
    }).map(b => b.outerHTML.slice(0, 120));
    const landmarks = {
      header: !!document.querySelector('header'),
      nav: document.querySelectorAll('nav').length,
      main: document.querySelectorAll('main').length,
      footer: !!document.querySelector('footer'),
      skipLink: !!document.querySelector('a[href^="#main"]'),
      h1Count: document.querySelectorAll('h1').length,
    };
    const smallTargets = Array.from(document.querySelectorAll('button, a, input[type=checkbox], select'))
      .map(el => { const r = el.getBoundingClientRect(); return { tag: el.tagName, text: (el.innerText || el.getAttribute('aria-label') || '').trim().slice(0, 30), w: Math.round(r.width), h: Math.round(r.height) }; })
      .filter(x => x.w > 0 && x.h > 0 && (x.w < 24 || x.h < 24));
    return { imgsNoAlt, btnsNoNameCount: btnsNoName.length, btnsNoNameSample: btnsNoName.slice(0, 10), landmarks, smallTargetsCount: smallTargets.length, smallTargetsSample: smallTargets.slice(0, 15), overflow1440: document.documentElement.scrollWidth > window.innerWidth + 1 };
  })()`);

  // 200% zoom simulation (720x450 CSS px = 1440x900 @ 200% zoom)
  await chrome2.cdp.send("Emulation.setDeviceMetricsOverride", { width: 720, height: 450, deviceScaleFactor: 2, mobile: false });
  await sleep(500);
  const zoom200 = await chrome2.cdp.eval(`({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
    overflow: document.documentElement.scrollWidth > window.innerWidth + 1,
    bodyScrollWidth: document.body.scrollWidth
  })`);

  // 320px narrow reflow check
  await chrome2.cdp.send("Emulation.setDeviceMetricsOverride", { width: 320, height: 640, deviceScaleFactor: 2, mobile: true });
  await sleep(500);
  const reflow320 = await chrome2.cdp.eval(`({
    scrollWidth: document.documentElement.scrollWidth,
    innerWidth: window.innerWidth,
    overflow: document.documentElement.scrollWidth > window.innerWidth + 1
  })`);

  // prefers-reduced-motion check
  await chrome2.cdp.send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await chrome2.cdp.send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(400);
  const reducedMotion = await chrome2.cdp.eval(`({
    matches: window.matchMedia('(prefers-reduced-motion: reduce)').matches,
    animatedCount: document.getAnimations().filter(a => a.playState === 'running').length
  })`);

  // Check logs for leaked secret
  let appLogs2 = "";
  const logsDir2 = path.join(smallWork, "logs");
  if (fs.existsSync(logsDir2)) {
    for (const f of fs.readdirSync(logsDir2)) appLogs2 += fs.readFileSync(path.join(logsDir2, f), "utf8");
  }

  report.accuracy = { dbTotal, dbByType, apiByType, groups_count: groupsRes.data?.groups?.length ?? groupsRes.data?.length, storage_diag_status: diagRes.status };
  report.hostile_and_errors = {
    hostile_nzb_import_status: impRes.status,
    hostile_nzb_import_data: impRes.data,
    malformed_nzb: { status: badNzbRes.status, data: badNzbRes.data },
    empty_nzb: { status: emptyNzbRes.status, data: emptyNzbRes.data },
    xss_triggered: xssTriggered,
    provider_secret_add_status: badProv.status,
    provider_secret_leaked_in_logs: appLogs2.includes("SuperUniqueSecretValue_987654!"),
    csrf_leaked_in_logs: api.csrf ? appLogs2.includes(api.csrf) : false,
  };
  report.accessibility = { a11yAudit, zoom200, reflow320, reducedMotion };
} finally {
  await chrome2.close();
  await app2.stop();
}

fs.writeFileSync(args.out, JSON.stringify(report, null, 2));
console.log("Saved", args.out);
