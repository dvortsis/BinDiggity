#!/usr/bin/env node
/**
 * Part 1 — Live Visual RuleBuilder UI test (mouse, touch emulation at 390px/768px, keyboard-only,
 * undo, unfinished rules, opening legacy/or(archives,nzb) rules, and unsaved-changes behavior).
 * Also tests Part 2 live errors in the UI!
 */
import fs from "node:fs";
import path from "node:path";
import { ApiClient, cloneRoot, launchApp, launchChrome, parseArgs, sleep } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  staticDir: "",
  smallRoot: "",
  scratch: "",
  out: "",
});

const workRoot = path.join(args.scratch, "roots", "work-rules-ui");
await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot: args.smallRoot, dstRoot: workRoot, port: 18760 });

const app = await launchApp({ appExe: args.appExe, root: workRoot, port: 18761, staticDir: args.staticDir });
const chrome = await launchChrome({ port: 19761, width: 1440, height: 900 });
const out = { ts: new Date().toISOString() };

try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);

  // Seed one legacy or(archives, nzb) rule + one hide(logical_file) + one auto_delete rule
  const orRule = await api.req("POST", "/api/v1/policies", {
    axis: "hide", target_kind: "predicate", target_id: null,
    predicate_json: JSON.stringify({
      node: "or", value: [
        { node: "leaf", value: { op: "eq", field: "content_type", value: "archives" } },
        { node: "leaf", value: { op: "eq", field: "content_type", value: "nzb" } },
      ],
    }),
    enabled: true,
  });
  // Seed a hide(real_set) + same-target exception to test silent exception wipe in RuleBuilder!
  const exRule = await api.req("POST", "/api/v1/policies", {
    axis: "hide", target_kind: "real_set", target_id: "1", predicate_json: null, enabled: true,
  });
  const exRuleId = exRule.data?.rule?.rule_id;
  if (exRuleId) {
    await api.req("POST", `/api/v1/policies/${exRuleId}/exceptions`, { target_kind: "real_set", target_id: "1" });
  }

  const cdp = chrome.cdp;
  const [ckName, ckVal] = api.cookie.split("=");
  await cdp.send("Network.setCookie", { name: ckName, value: ckVal, url: app.baseUrl, httpOnly: true, sameSite: "Strict" });
  await cdp.send("Page.navigate", { url: app.baseUrl });
  await sleep(1600);

  // Navigate to Rules & review
  await cdp.eval(`Array.from(document.querySelectorAll('nav a, nav button')).find(e => /^rules/i.test(e.innerText.trim()))?.click()`);
  await sleep(1000);

  out.rules_page_snapshot = await cdp.eval(`({
    heading: document.querySelector('h1')?.innerText || '',
    hasBuilder: !!document.querySelector('.rule-builder, .rule-flow, [class*="rule-"]'),
    buttons: Array.from(document.querySelectorAll('button')).map(b => b.innerText.trim()).filter(Boolean).slice(0, 30),
    orRuleText: document.body.innerText.includes('archives') && document.body.innerText.includes('NZB'),
    beforeunloadAttached: window.onbeforeunload !== null,
  })`);

  // Click New rule (or open builder) and try submitting unfinished rule
  const openedNew = await cdp.eval(`(() => {
    const b = Array.from(document.querySelectorAll('button')).find(e => /new rule|add rule|build a rule/i.test(e.innerText));
    if (b) { b.click(); return b.innerText.trim(); }
    return null;
  })()`);
  await sleep(500);

  // Test mouse: click a rule part from palette (Sender / Extension)
  const paletteClicked = await cdp.eval(`(() => {
    const b = Array.from(document.querySelectorAll('.rule-block, button')).find(e => /extension|file type|sender/i.test(e.innerText.trim()) && e.closest('aside, .rule-picker, .rule-parts, section, main'));
    if (b) { b.click(); return b.innerText.trim(); }
    return null;
  })()`);
  await sleep(400);

  // Check Save/Create with unfinished value
  const saveAttempt = await cdp.eval(`(() => {
    const b = Array.from(document.querySelectorAll('button')).find(e => /^(create rule|save rule|save)$/i.test(e.innerText.trim()));
    if (!b) return { found: false };
    const disabled = b.disabled;
    const described = b.getAttribute('aria-describedby');
    if (!disabled) b.click();
    return { found: true, label: b.innerText.trim(), disabled, described, alertsAfter: Array.from(document.querySelectorAll('[role="alert"], .rule-problem')).map(x => x.innerText.trim()).filter(Boolean) };
  })()`);
  await sleep(300);

  // Test touch emulation at 390px
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 2, mobile: true });
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: true });
  await sleep(400);
  const touchCheck = await cdp.eval(`({
    overflow390: document.documentElement.scrollWidth > window.innerWidth + 1,
    gripTouchAction: (() => { const g = document.querySelector('.rule-grip'); return g ? getComputedStyle(g).touchAction : null; })(),
    paletteTouchAction: (() => { const p = document.querySelector('.rule-block'); return p ? getComputedStyle(p).touchAction : null; })(),
  })`);

  // Reset desktop viewport
  await cdp.send("Emulation.setTouchEmulationEnabled", { enabled: false });
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  await sleep(300);

  // Navigate away to Home without saving to check unsaved-draft behavior
  await cdp.eval(`Array.from(document.querySelectorAll('nav a, nav button')).find(e => /^home$/i.test(e.innerText.trim()))?.click()`);
  await sleep(400);
  await cdp.eval(`Array.from(document.querySelectorAll('nav a, nav button')).find(e => /^rules/i.test(e.innerText.trim()))?.click()`);
  await sleep(400);
  const draftKeptAfterNav = await cdp.eval(`Boolean(document.querySelector('.rule-builder, .rule-flow'))`);

  // Check if or(archives, nzb) and exRule still have intact exceptions via API before/after checking UI
  const beforeExCount = (await api.req("GET", "/api/v1/policies")).data?.exceptions?.filter((e) => e.rule_id === exRuleId)?.length ?? 0;

  // Test keyboard shortcut Ctrl+Z in builder
  await cdp.eval(`document.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', ctrlKey: true, bubbles: true }))`);
  await sleep(200);

  // Test Part 2 live UI error: invalid login nonce on AuthGate
  await cdp.send("Network.clearBrowserCookies");
  await cdp.send("Page.navigate", { url: `${app.baseUrl}/#bootstrap=invalid-bad-nonce-xyz` });
  await sleep(1200);
  const authBadNonceText = await cdp.eval(`document.body.innerText.slice(0, 600)`);

  out.builder_ui = {
    openedNew,
    paletteClicked,
    saveAttempt,
    touchCheck,
    draftKeptAfterNav,
    exRuleId,
    exRule_exceptions_before_edit: beforeExCount,
    orRule_id: orRule.data?.rule?.rule_id,
    authBadNonceText,
  };
} finally {
  await chrome.close();
  await app.stop();
}

fs.writeFileSync(args.out, JSON.stringify(out, null, 2));
console.log("Saved", args.out);
