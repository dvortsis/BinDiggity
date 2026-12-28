#!/usr/bin/env node
/**
 * Part 3 — Loading / anti-lag signs audit against root-100m.
 * Checks skeletons (150ms delay / 300ms fade), "Working" indicator & elapsed timer,
 * background Tray rows, progress bars / ETA, Stop/Cancel, AbortSignal cancellation
 * of replaced loads, and delayed/estimated counts ("+", "~", "...").
 */
import fs from "node:fs";
import { ApiClient, launchApp, launchChrome, parseArgs, sleep, defaultQueryAst } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  root: "",
  staticDir: "",
  port: 18650,
  chromePort: 19650,
  out: "",
});
args.port = Number(args.port);
args.chromePort = Number(args.chromePort);

const app = await launchApp({ appExe: args.appExe, root: args.root, port: args.port, staticDir: args.staticDir });
const chrome = await launchChrome({ port: args.chromePort, width: 1440, height: 900 });
const results = { ts: new Date().toISOString(), checks: {} };

try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);
  const cdp = chrome.cdp;
  const [ckName, ckVal] = api.cookie.split("=");
  await cdp.send("Network.setCookie", { name: ckName, value: ckVal, url: app.baseUrl, httpOnly: true, sameSite: "Strict" });
  await cdp.send("Page.navigate", { url: app.baseUrl });
  await sleep(1800);

  // Navigate to Discover
  await cdp.eval(`Array.from(document.querySelectorAll('nav a, nav button')).find(e => /discover/i.test(e.innerText))?.click()`);
  await sleep(1500);

  // 1. Check aborted request behavior when firing rapid search changes
  const c1 = new AbortController();
  const c2 = new AbortController();
  const t0 = performance.now();
  const p1 = fetch(`${app.baseUrl}/api/v1/query`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: app.baseUrl, Cookie: api.cookie, "X-CSRF-Token": api.csrf },
    body: JSON.stringify({ ast: defaultQueryAst("photos", 100), search_phrase: "landscape" }),
    signal: c1.signal,
  }).then(() => "completed").catch((e) => e.name);
  await sleep(25);
  c1.abort();
  const p2 = fetch(`${app.baseUrl}/api/v1/query`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: app.baseUrl, Cookie: api.cookie, "X-CSRF-Token": api.csrf },
    body: JSON.stringify({ ast: defaultQueryAst("photos", 100), search_phrase: "mountain" }),
    signal: c2.signal,
  }).then(async (r) => ({ status: r.status, ms: Number((performance.now() - t0).toFixed(2)), data: await r.json().catch(() => null) }));
  results.checks.abort_replaced_load = { first_outcome: await p1, second: { status: (await p2).status, ms: (await p2).ms } };

  // 2. Sample DOM loading indicators when triggering a slow common search in the UI
  const uiSearchTrace = await cdp.eval(`(async () => {
    const input = document.querySelector('input[type="search"], input[placeholder*="Search" i]');
    if (!input) return { found: false };
    const samples = [];
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
    setter.call(input, 'landscape');
    input.dispatchEvent(new Event('input', { bubbles: true }));
    input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', bubbles: true }));
    const t0 = performance.now();
    for (let i = 0; i < 30; i++) {
      const skel = document.querySelectorAll('.skeleton-row, [class*="skeleton"]').length;
      const working = (document.querySelector('[class*="working"], [role="status"]')?.innerText || '').trim().slice(0, 100);
      const ariaBusy = document.querySelectorAll('[aria-busy="true"]').length;
      const plusCounts = (document.body.innerText.match(/[0-9,]+\\+/g) || []).slice(0, 5);
      const approxCounts = (document.body.innerText.match(/~[0-9,.]+[KM]?|up to [0-9,]+/gi) || []).slice(0, 5);
      samples.push({ t: Math.round(performance.now() - t0), skel, ariaBusy, working, plusCounts, approxCounts });
      await new Promise(r => setTimeout(r, 150));
    }
    return { found: true, samples };
  })()`);
  results.checks.ui_search_loading_trace = uiSearchTrace;

  // 3. Check if any loading indicator remains stuck after idle settle
  await sleep(3000);
  results.checks.after_settle = await cdp.eval(`({
    skeletons_stuck: document.querySelectorAll('.skeleton-row, [class*="skeleton"]').length,
    aria_busy_stuck: document.querySelectorAll('[aria-busy="true"]').length,
    working_elements: Array.from(document.querySelectorAll('[class*="working"]')).map(e => e.innerText.trim()).filter(Boolean),
    tray_rows: Array.from(document.querySelectorAll('[class*="tray-row"]')).map(e => e.innerText.trim()).filter(Boolean),
  })`);

  // 4. Test fast/slow counts disclosure via direct summary + facets endpoints
  const sum = await api.req("POST", "/api/v1/query/summary", { ast: defaultQueryAst("photos", 100), search_phrase: "landscape" });
  const fac = await api.req("POST", "/api/v1/query/facets", {
    scope: { scope: "followed_groups" },
    content_type: "photos",
    member_selector: null,
    search_phrase: "landscape",
    hide_known_incomplete: false,
    evaluated_at_utc_secs: Math.floor(Date.now() / 1000),
    timezone_offset_secs: -new Date().getTimezoneOffset() * 60,
    dimensions: ["sender", "extension"],
    limit: 50,
  });
  results.checks.delayed_counts_api = {
    summary: { status: sum.status, ms: Number(sum.totalMs.toFixed(2)), pending: sum.data?.pending, total_distinct: sum.data?.total_distinct, total_is_exact: sum.data?.total_is_exact },
    facets: { status: fac.status, ms: Number(fac.totalMs.toFixed(2)), pending: fac.data?.pending, total_matching: fac.data?.total_matching, total_is_exact: fac.data?.total_is_exact },
  };
} finally {
  await chrome.close();
  await app.stop();
}

fs.writeFileSync(args.out, JSON.stringify(results, null, 2));
console.log("Saved", args.out);
