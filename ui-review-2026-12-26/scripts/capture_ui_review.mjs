#!/usr/bin/env node
/**
 * Repeatable Chrome CDP visual capture, contrast, layout, focus, flow, and motion
 * runner for BinDiggity UI/UX visual review.
 *
 * Zero external dependencies (Node 22+ built-in fetch + WebSocket).
 * Operates strictly against isolated scratch data roots and simulated NNTP providers.
 */

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const CHROME_PATH = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";

function parseArgs(argv) {
  const out = {
    appExe: "C:\\src\\Github\\BinDiggity\\target\\release\\bindiggity-app.exe",
    mediaWorker: "C:\\src\\Github\\BinDiggity\\target\\release\\bindiggity-media-worker.exe",
    staticDir: "C:\\src\\Github\\BinDiggity\\frontend\\dist",
    scratch: path.join(process.env.TEMP || "", "bindiggity-ui-review-2026-12-26"),
    outDir: path.join(process.cwd(), "ui-review-2026-12-26", "raw"),
    caCert: "",
    portEmpty: 18911,
    portRich: 18912,
    portDocker: 18913,
    mode: "full", // full | quick
  };
  for (let i = 2; i < argv.length; i++) {
    const k = argv[i];
    if (k.startsWith("--")) {
      const name = k.slice(2).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      out[name] = argv[++i];
    }
  }
  out.portEmpty = Number(out.portEmpty);
  out.portRich = Number(out.portRich);
  out.portDocker = Number(out.portDocker);
  return out;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

class CDP {
  constructor(ws) {
    this.ws = ws;
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message || JSON.stringify(msg.error)));
        else resolve(msg.result);
      } else if (msg.method && this.listeners.has(msg.method)) {
        for (const fn of this.listeners.get(msg.method)) fn(msg.params);
      }
    });
  }
  static async connect(wsUrl) {
    const ws = new WebSocket(wsUrl);
    await new Promise((res, rej) => {
      ws.addEventListener("open", res, { once: true });
      ws.addEventListener("error", rej, { once: true });
    });
    return new CDP(ws);
  }
  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, []);
    this.listeners.get(method).push(fn);
  }
  send(method, params = {}, sessionId = undefined) {
    const id = this.nextId++;
    const msg = { id, method, params };
    if (sessionId) msg.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify(msg));
    });
  }
  async eval(sessionId, expression, awaitPromise = true) {
    const res = await this.send(
      "Runtime.evaluate",
      { expression, returnByValue: true, awaitPromise },
      sessionId
    );
    if (res.exceptionDetails) {
      throw new Error(`CDP eval: ${res.exceptionDetails.exception?.description || res.exceptionDetails.text}`);
    }
    return res.result?.value;
  }
  close() {
    try { this.ws.close(); } catch {}
  }
}

async function launchChrome(userDataDir) {
  fs.mkdirSync(userDataDir, { recursive: true });
  const portFile = path.join(userDataDir, "DevToolsActivePort");
  try { fs.rmSync(portFile, { force: true }); } catch {}
  const proc = spawn(
    CHROME_PATH,
    [
      "--headless=new",
      "--disable-gpu-sandbox",
      "--no-sandbox",
      "--disable-dev-shm-usage",
      "--autoplay-policy=no-user-gesture-required",
      "--window-size=2250,1260",
      "--remote-debugging-port=0",
      `--user-data-dir=${userDataDir}`,
      "about:blank",
    ],
    { stdio: "ignore" }
  );
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    if (fs.existsSync(portFile)) {
      const lines = fs.readFileSync(portFile, "utf8").trim().split(/\r?\n/);
      if (lines.length >= 2) return { proc, wsUrl: `ws://127.0.0.1:${lines[0]}${lines[1]}` };
    }
    await sleep(100);
  }
  proc.kill();
  throw new Error("Chrome DevToolsActivePort timeout");
}

function startApp(args, rootPath, port, extraEnv = {}) {
  const env = {
    ...process.env,
    BINDIGGITY_BIND: `127.0.0.1:${port}`,
    BINDIGGITY_MODE: "loopback",
    BINDIGGITY_DATA_ROOT: rootPath,
    BINDIGGITY_ALLOW_DRIVE_WITHOUT_PERMISSIONS: "true",
    BINDIGGITY_STATIC_DIR: args.staticDir,
    BINDIGGITY_MEDIA_WORKER: args.mediaWorker,
    ...(args.caCert ? { BINDIGGITY_CA_CERT_FILE: args.caCert } : {}),
    RUST_LOG: "warn",
    ...extraEnv,
  };
  const proc = spawn(args.appExe, [], { env, stdio: ["ignore", "pipe", "pipe"] });
  const logs = [];
  proc.stdout.on("data", (d) => logs.push(d.toString()));
  proc.stderr.on("data", (d) => logs.push(d.toString()));
  return { proc, logs };
}

async function waitHealth(url, proc, logs, hostHeader = null, timeoutMs = 30000) {
  const t0 = Date.now();
  while (Date.now() - t0 < timeoutMs) {
    if (proc.exitCode !== null) {
      throw new Error(`App exited code=${proc.exitCode}: ${logs.join("").slice(-1500)}`);
    }
    try {
      const res = await fetch(`${url}/api/v1/health`, {
        headers: hostHeader ? { Host: hostHeader } : {},
      });
      if (res.ok) return true;
    } catch {}
    await sleep(120);
  }
  throw new Error(`Health timeout for ${url}`);
}

function readNonce(rootPath) {
  const p = path.join(rootPath, "runtime", "bootstrap.nonce");
  for (let i = 0; i < 30; i++) {
    if (fs.existsSync(p)) {
      const val = fs.readFileSync(p, "utf8").trim();
      if (val) return val;
    }
  }
  throw new Error(`Nonce not found at ${p}`);
}

function killProc(proc) {
  if (!proc || proc.exitCode !== null) return;
  try { spawn("taskkill", ["/F", "/T", "/PID", String(proc.pid)], { stdio: "ignore" }); } catch {}
}

/**
 * In-page comprehensive DOM, WCAG AA contrast, overflow, truncation, target-size,
 * and geometry probe.
 */
const AUDIT_PROBE_JS = `(() => {
  const parseRgba = (s) => {
    if (!s) return null;
    const m = s.match(/rgba?\\(\\s*([\\d.]+)[,\\s]+([\\d.]+)[,\\s]+([\\d.]+)(?:[,\\/\\s]+([\\d.]+))?\\s*\\)/i);
    if (!m) return null;
    return [Number(m[1]), Number(m[2]), Number(m[3]), m[4] === undefined ? 1 : Number(m[4])];
  };
  const blend = (fg, bg) => {
    const a = fg[3];
    return [
      fg[0] * a + bg[0] * (1 - a),
      fg[1] * a + bg[1] * (1 - a),
      fg[2] * a + bg[2] * (1 - a),
      1,
    ];
  };
  const relLum = ([r, g, b]) => {
    const f = (c) => {
      c /= 255;
      return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  };
  const ratio = (c1, c2) => {
    const l1 = relLum(c1);
    const l2 = relLum(c2);
    return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
  };
  const effectiveBg = (el) => {
    const chain = [];
    let cur = el;
    let hasGradientOrBlur = false;
    while (cur && cur.nodeType === 1) {
      const cs = getComputedStyle(cur);
      if (cs.backgroundImage && cs.backgroundImage !== 'none') hasGradientOrBlur = true;
      if (cs.backdropFilter && cs.backdropFilter !== 'none') hasGradientOrBlur = true;
      const rgba = parseRgba(cs.backgroundColor);
      if (rgba && rgba[3] > 0.01) chain.push(rgba);
      if (rgba && rgba[3] >= 0.999) break;
      cur = cur.parentElement;
    }
    let acc = [255, 255, 255, 1];
    for (let i = chain.length - 1; i >= 0; i--) acc = blend(chain[i], acc);
    return { color: acc, hasGradientOrBlur };
  };
  const isVisible = (el) => {
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) return false;
    const cs = getComputedStyle(el);
    if (cs.visibility === 'hidden' || cs.display === 'none' || Number(cs.opacity) < 0.05) return false;
    return true;
  };
  const shortSel = (el) => {
    const tag = el.tagName.toLowerCase();
    const cls = (typeof el.className === 'string' ? el.className.trim().split(/\\s+/).slice(0, 3).join('.') : '');
    const id = el.id ? '#' + el.id : '';
    return tag + id + (cls ? '.' + cls : '');
  };
  const rgbHex = (c) => '#' + c.slice(0, 3).map(v => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, '0')).join('');

  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const docOverflow = document.documentElement.scrollWidth > document.documentElement.clientWidth + 1;
  const bodyOverflow = document.body.scrollWidth > document.body.clientWidth + 1;

  // Shell bounds
  const header = document.querySelector('header');
  const nav = document.querySelector('nav');
  const main = document.querySelector('main');
  const footer = document.querySelector('footer');
  const rectOf = (el) => {
    if (!el) return null;
    const r = el.getBoundingClientRect();
    return { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) };
  };

  // Contrast failures + translucent/gradient checks
  const contrastFailures = [];
  const gradientChecks = [];
  const seenKey = new Set();
  const textEls = [...document.querySelectorAll('h1,h2,h3,h4,p,span,a,button,label,th,td,li,dt,dd,small,strong,em,code,div')];
  for (const el of textEls) {
    if (!isVisible(el)) continue;
    const directText = [...el.childNodes].filter(n => n.nodeType === 3 && n.textContent.trim().length > 0).map(n => n.textContent.trim()).join(' ');
    if (!directText) continue;
    const cs = getComputedStyle(el);
    const fgRaw = parseRgba(cs.color);
    if (!fgRaw) continue;
    const bgInfo = effectiveBg(el);
    const fg = blend(fgRaw, bgInfo.color);
    const fontSize = parseFloat(cs.fontSize) || 14;
    const weight = parseInt(cs.fontWeight, 10) || 400;
    const isLarge = fontSize >= 24 || (fontSize >= 18.66 && weight >= 700);
    const minReq = isLarge ? 3.0 : 4.5;
    const cr = ratio(fg, bgInfo.color);
    const r = el.getBoundingClientRect();
    const disabled = el.disabled || el.getAttribute('aria-disabled') === 'true' || !!el.closest('[disabled],[aria-disabled="true"]');
    const key = shortSel(el) + '|' + rgbHex(fg) + '|' + rgbHex(bgInfo.color) + '|' + Math.round(fontSize);
    if (cr < minReq && !disabled && !seenKey.has(key) && contrastFailures.length < 40) {
      seenKey.add(key);
      contrastFailures.push({
        text: directText.slice(0, 60),
        sel: shortSel(el),
        fg: rgbHex(fg),
        bg: rgbHex(bgInfo.color),
        ratio: Number(cr.toFixed(2)),
        required: minReq,
        fontSize: Number(fontSize.toFixed(1)),
        fontWeight: weight,
        hasGradientOrBlur: bgInfo.hasGradientOrBlur,
        rect: { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) },
      });
    } else if (bgInfo.hasGradientOrBlur && !disabled && !seenKey.has('g|' + key) && gradientChecks.length < 15) {
      seenKey.add('g|' + key);
      gradientChecks.push({
        text: directText.slice(0, 40),
        sel: shortSel(el),
        fg: rgbHex(fg),
        estBg: rgbHex(bgInfo.color),
        estRatio: Number(cr.toFixed(2)),
        fontSize: Number(fontSize.toFixed(1)),
        rect: { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) },
      });
    }
  }

  // Target sizes
  const smallTargets = [];
  const controls = [...document.querySelectorAll('button,a,input,select,textarea,[role="button"],[role="tab"],[role="menuitem"]')];
  for (const el of controls) {
    if (!isVisible(el)) continue;
    const r = el.getBoundingClientRect();
    if (el.tagName === 'INPUT' && (el.type === 'hidden')) continue;
    if ((r.width < 24 || r.height < 24) && smallTargets.length < 30) {
      smallTargets.push({
        label: (el.getAttribute('aria-label') || el.textContent || el.title || '').trim().slice(0, 40),
        sel: shortSel(el),
        w: Math.round(r.width),
        h: Math.round(r.height),
        rect: { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) },
      });
    }
  }
  // Touch targets < 44px when viewport <= 500
  const touchUnder44 = vw <= 500
    ? controls.filter(el => isVisible(el)).map(el => {
        const r = el.getBoundingClientRect();
        return { label: (el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 30), sel: shortSel(el), w: Math.round(r.width), h: Math.round(r.height) };
      }).filter(t => t.h < 44 || t.w < 44).slice(0, 20)
    : [];

  // Truncated / clipped text
  const truncated = [];
  for (const el of document.querySelectorAll('h1,h2,h3,h4,span,p,a,button,td,th')) {
    if (!isVisible(el)) continue;
    if (el.children.length > 0) continue;
    const txt = (el.textContent || '').trim();
    if (!txt || txt.length < 6) continue;
    const cs = getComputedStyle(el);
    if (el.scrollWidth > el.clientWidth + 2 && (cs.overflow === 'hidden' || cs.overflowX === 'hidden' || cs.textOverflow === 'ellipsis')) {
      const hasTitle = !!(el.title || el.closest('[title]')?.getAttribute('title'));
      if (truncated.length < 30) {
        const r = el.getBoundingClientRect();
        truncated.push({
          text: txt.slice(0, 60),
          sel: shortSel(el),
          clientW: el.clientWidth,
          scrollW: el.scrollWidth,
          hasTitle,
          rect: { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) },
        });
      }
    }
  }

  // Horizontal overflow offenders
  const overflowOffenders = [];
  if (docOverflow || bodyOverflow) {
    for (const el of document.querySelectorAll('*')) {
      if (!isVisible(el)) continue;
      const r = el.getBoundingClientRect();
      if (r.right > vw + 2 && overflowOffenders.length < 15) {
        overflowOffenders.push({ sel: shortSel(el), right: Math.round(r.right), vw, w: Math.round(r.width) });
      }
    }
  }

  // Images: broken or non-blended/square dimensions
  const images = [...document.querySelectorAll('img')].filter(isVisible).map(img => {
    const r = img.getBoundingClientRect();
    const cs = getComputedStyle(img);
    return {
      src: (img.getAttribute('src') || '').slice(0, 80),
      alt: (img.alt || '').slice(0, 40),
      complete: img.complete,
      naturalW: img.naturalWidth,
      naturalH: img.naturalHeight,
      w: Math.round(r.width),
      h: Math.round(r.height),
      objectFit: cs.objectFit,
      rect: { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) },
    };
  });
  const brokenImages = images.filter(i => !i.complete || i.naturalW === 0);

  // Heading hierarchy & duplicate visible text labels
  const headings = [...document.querySelectorAll('h1,h2,h3,h4')].filter(isVisible).map(h => ({
    tag: h.tagName,
    text: (h.textContent || '').trim().slice(0, 60),
    fontSize: getComputedStyle(h).fontSize,
    fontFamily: getComputedStyle(h).fontFamily.split(',')[0],
  }));

  // Repeated button labels
  const btnCounts = {};
  for (const b of document.querySelectorAll('button')) {
    if (!isVisible(b)) continue;
    const t = (b.textContent || '').trim();
    if (t && t.length <= 24) btnCounts[t] = (btnCounts[t] || 0) + 1;
  }
  const repeatedButtons = Object.entries(btnCounts).filter(([, c]) => c >= 3).sort((a, b) => b[1] - a[1]).slice(0, 15);

  // Active skin/palette attributes
  const rootAttrs = {};
  for (const attr of document.documentElement.attributes) {
    if (attr.name.startsWith('data-')) rootAttrs[attr.name] = attr.value;
  }

  // Body font & scale
  const bodyCs = getComputedStyle(document.body);

  return {
    vw, vh, dpr: window.devicePixelRatio,
    docOverflow, bodyOverflow,
    rootScrollW: document.documentElement.scrollWidth,
    rootClientW: document.documentElement.clientWidth,
    rootAttrs,
    bodyFont: bodyCs.fontFamily.split(',')[0],
    bodyFontSize: bodyCs.fontSize,
    shell: { header: rectOf(header), nav: rectOf(nav), main: rectOf(main), footer: rectOf(footer) },
    headings,
    contrastFailures,
    gradientChecks,
    smallTargets,
    touchUnder44,
    truncated,
    overflowOffenders,
    imagesCount: images.length,
    brokenImages,
    repeatedButtons,
    titleText: document.title,
  };
})()`;

async function setViewport(cdp, sid, width, height, dpr = 1) {
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width,
    height,
    deviceScaleFactor: dpr,
    mobile: width <= 500,
  }, sid);
  await sleep(180);
}

async function waitForSettled(cdp, sid, ms = 500) {
  await sleep(ms);
  await cdp.eval(sid, `new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))`);
}

async function snap(cdp, sid, capturesDir, telemetry, name, meta = {}) {
  await waitForSettled(cdp, sid, meta.settleMs ?? 450);
  const { data } = await cdp.send("Page.captureScreenshot", { format: "png", captureBeyondViewport: false }, sid);
  const file = path.join(capturesDir, `${name}.png`);
  fs.writeFileSync(file, Buffer.from(data, "base64"));
  let probe = null;
  if (!meta.skipProbe) {
    try {
      probe = await cdp.eval(sid, AUDIT_PROBE_JS);
    } catch (e) {
      probe = { error: String(e) };
    }
  }
  telemetry.shots[name] = {
    file,
    ...meta,
    probe,
  };
  const cf = probe?.contrastFailures?.length ?? 0;
  const st = probe?.smallTargets?.length ?? 0;
  const bi = probe?.brokenImages?.length ?? 0;
  const ov = probe?.docOverflow ? "OVERFLOW!" : "ok";
  console.log(`[shot] ${name} (${probe?.vw}x${probe?.vh}@${probe?.dpr}) ${ov} contrastFail=${cf} smallTarget=${st} brokenImg=${bi}`);
}

async function clickByText(cdp, sid, text, opts = {}) {
  const exact = opts.exact !== false;
  const selector = opts.selector || 'button, a, [role="tab"], [role="button"], [role="menuitem"]';
  const ok = await cdp.eval(sid, `(() => {
    const target = ${JSON.stringify(text)};
    const exact = ${exact ? "true" : "false"};
    const scope = ${opts.scopeSel ? `document.querySelector(${JSON.stringify(opts.scopeSel)})` : "document"};
    if (!scope) return { found: false, reason: 'no scope' };
    const els = [...scope.querySelectorAll(${JSON.stringify(selector)})];
    const isVis = (el) => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0 && getComputedStyle(el).visibility !== 'hidden'; };
    const m = els.find(el => {
      if (!isVis(el)) return false;
      const t = (el.textContent || '').replace(/\\s+/g, ' ').trim();
      const a = (el.getAttribute('aria-label') || '').trim();
      return exact ? (t === target || a === target) : (t.includes(target) || a.includes(target));
    });
    if (!m) return { found: false };
    m.scrollIntoView({ block: 'center', inline: 'center' });
    m.click();
    return { found: true, text: (m.textContent || '').trim().slice(0, 40) };
  })()`);
  await sleep(opts.waitMs ?? 350);
  return ok;
}

async function rightClickEl(cdp, sid, jsLocator) {
  const pos = await cdp.eval(sid, `(() => {
    const el = ${jsLocator};
    if (!el) return null;
    el.scrollIntoView({ block: 'center', inline: 'center' });
    const r = el.getBoundingClientRect();
    return { x: Math.round(r.x + Math.min(r.width * 0.4, 80)), y: Math.round(r.y + Math.min(r.height * 0.5, 24)), w: r.width, h: r.height };
  })()`);
  if (!pos) return null;
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: pos.x, y: pos.y }, sid);
  await cdp.send("Input.dispatchMouseEvent", { type: "mousePressed", x: pos.x, y: pos.y, button: "right", clickCount: 1 }, sid);
  await cdp.send("Input.dispatchMouseEvent", { type: "mouseReleased", x: pos.x, y: pos.y, button: "right", clickCount: 1 }, sid);
  await sleep(280);
  const items = await cdp.eval(sid, `(() => {
    const menu = document.querySelector('[role="menu"], .context-menu');
    if (!menu) return null;
    const r = menu.getBoundingClientRect();
    return {
      rect: { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) },
      items: [...menu.querySelectorAll('[role="menuitem"], button')].map(el => (el.textContent || '').trim()).filter(Boolean),
    };
  })()`);
  return { pos, menu: items };
}

async function pressKey(cdp, sid, key, modifiers = 0, code = undefined, keyCode = undefined) {
  await cdp.send("Input.dispatchKeyEvent", {
    type: "keyDown",
    key,
    code: code || key,
    modifiers,
    windowsVirtualKeyCode: keyCode || (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0),
  }, sid);
  await cdp.send("Input.dispatchKeyEvent", {
    type: "keyUp",
    key,
    code: code || key,
    modifiers,
  }, sid);
  await sleep(220);
}

async function setSkinPalette(cdp, sid, skin, palette) {
  await cdp.eval(sid, `(() => {
    const keys = Object.keys(localStorage);
    const apply = (k, v) => localStorage.setItem(k, v);
    document.documentElement.setAttribute('data-skin', ${JSON.stringify(skin)});
    document.documentElement.setAttribute('data-theme', ${JSON.stringify(palette)});
    document.documentElement.setAttribute('data-palette', ${JSON.stringify(palette)});
    // Match scheme attribute if used
    const scheme = ${JSON.stringify(palette)}.includes('light') ? 'light' : 'dark';
    document.documentElement.setAttribute('data-scheme', scheme);
    document.documentElement.style.colorScheme = scheme;
    // Update stored preference keys if present
    for (const k of keys) {
      if (k.includes('skin')) apply(k, ${JSON.stringify(skin)});
      if (k.includes('theme') || k.includes('palette')) apply(k, ${JSON.stringify(palette)});
    }
    return { skin: document.documentElement.dataset.skin, theme: document.documentElement.dataset.theme, scheme };
  })()`);
  await waitForSettled(cdp, sid, 300);
}

async function openSkinViaUI(cdp, sid, skinLabel, schemeLabel) {
  // Prefer clicking Settings -> Appearance controls so app's real preference state stays authoritative
  await clickByText(cdp, sid, "Settings", { scopeSel: "nav" });
  await sleep(250);
  await clickByText(cdp, sid, "Appearance", { exact: false });
  await sleep(250);
  const res = await cdp.eval(sid, `(() => {
    const btn = [...document.querySelectorAll('button, [role="radio"]')].find(el => (el.textContent || '').trim() === ${JSON.stringify(skinLabel)} || (el.getAttribute('aria-label') || '').includes(${JSON.stringify(skinLabel)}));
    if (btn) btn.click();
    const palTarget = ${JSON.stringify(schemeLabel)};
    const pal = [...document.querySelectorAll('button, [role="radio"]')].find(el => {
      const t = (el.textContent || '').trim();
      const a = el.getAttribute('aria-label') || '';
      return t === palTarget || a === palTarget || t.includes(palTarget) || a.includes(palTarget);
    });
    if (pal) pal.click();
    return { skinFound: !!btn, palFound: !!pal, attrs: Object.fromEntries([...document.documentElement.attributes].filter(x => x.name.startsWith('data-')).map(x => [x.name, x.value])) };
  })()`);
  await waitForSettled(cdp, sid, 320);
  return res;
}

async function captureMotionStrip(cdp, sid, capturesDir, label, actionFn) {
  await cdp.eval(sid, `(() => {
    window.__cls = [];
    window.__rafGaps = [];
    window.__lastRaf = performance.now();
    window.__runRaf = true;
    const tick = (t) => {
      if (!window.__runRaf) return;
      const g = t - window.__lastRaf;
      window.__lastRaf = t;
      if (g > 35) window.__rafGaps.push(Math.round(g));
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    try {
      window.__clsObs = new PerformanceObserver(list => {
        for (const e of list.getEntries()) if (!e.hadRecentInput) window.__cls.push(Number(e.value.toFixed(4)));
      });
      window.__clsObs.observe({ type: 'layout-shift', buffered: false });
    } catch {}
  })()`);
  const framesDir = path.join(capturesDir, "motion", label);
  fs.mkdirSync(framesDir, { recursive: true });
  const t0 = Date.now();
  const f0 = await cdp.send("Page.captureScreenshot", { format: "png" }, sid);
  fs.writeFileSync(path.join(framesDir, "f00.png"), Buffer.from(f0.data, "base64"));
  await actionFn();
  for (let i = 1; i <= 6; i++) {
    await sleep(110);
    const fi = await cdp.send("Page.captureScreenshot", { format: "png" }, sid);
    fs.writeFileSync(path.join(framesDir, `f0${i}.png`), Buffer.from(fi.data, "base64"));
  }
  const stats = await cdp.eval(sid, `(() => {
    window.__runRaf = false;
    try { window.__clsObs?.disconnect(); } catch {}
    return {
      cls_sum: Number((window.__cls || []).reduce((a,b)=>a+b,0).toFixed(4)),
      cls_entries: window.__cls || [],
      raf_gaps_over_35ms: window.__rafGaps || [],
    };
  })()`);
  return { label, elapsed_ms: Date.now() - t0, framesDir, ...stats };
}

async function run() {
  const args = parseArgs(process.argv);
  const capturesDir = path.join(args.scratch, "captures");
  fs.mkdirSync(capturesDir, { recursive: true });
  fs.mkdirSync(args.outDir, { recursive: true });

  const simReadyPath = path.join(args.scratch, "sim", "ready.json");
  if (fs.existsSync(simReadyPath) && !args.caCert) {
    args.caCert = JSON.parse(fs.readFileSync(simReadyPath, "utf8")).ca_pem;
  }

  const telemetry = {
    started_at: new Date().toISOString(),
    app_exe: args.appExe,
    static_dir: args.staticDir,
    shots: {},
    context_menus: {},
    flows: {},
    motion: [],
    keyboard: {},
    skin_checks: {},
    errors: [],
    console_errors: [],
  };

  let appEmpty = null;
  let appRich = null;
  let appDocker = null;
  let chrome = null;
  let cdp = null;

  try {
    console.log("Launching Chrome...");
    chrome = await launchChrome(path.join(args.scratch, "chrome-profile"));
    cdp = await CDP.connect(chrome.wsUrl);
    const { targetId } = await cdp.send("Target.createTarget", { url: "about:blank" });
    const { sessionId: sid } = await cdp.send("Target.attachToTarget", { targetId, flatten: true });
    await cdp.send("Page.enable", {}, sid);
    await cdp.send("Runtime.enable", {}, sid);
    await cdp.send("Network.enable", {}, sid);
    await cdp.send("Emulation.setFocusEmulationEnabled", { enabled: true }, sid);

    cdp.on("Runtime.exceptionThrown", (p) => telemetry.console_errors.push(p.exceptionDetails?.text || "exception"));
    cdp.on("Runtime.consoleAPICalled", (p) => {
      if (p.type === "error") telemetry.console_errors.push((p.args || []).map(a => a.value ?? a.description).join(" ").slice(0, 200));
    });

    await setViewport(cdp, sid, 2250, 1260, 1);

    // =========================================================================
    // PHASE 1: EMPTY ROOT + LOOPBACK SIGN-IN STATES
    // =========================================================================
    console.log("=== PHASE 1: Empty root & Loopback AuthGate ===");
    const emptyUrl = `http://127.0.0.1:${args.portEmpty}`;
    appEmpty = startApp(args, path.join(args.scratch, "root-empty"), args.portEmpty);
    await waitHealth(emptyUrl, appEmpty.proc, appEmpty.logs);
    const emptyNonce = readNonce(path.join(args.scratch, "root-empty"));

    // Capture Sign-in (Modern Light default)
    await cdp.send("Page.navigate", { url: emptyUrl }, sid);
    await sleep(900);
    await snap(cdp, sid, capturesDir, telemetry, "01-signin-loopback-modern-light", { screen: "Sign-in (Loopback)", skin: "modern", palette: "skin-light", state: "default" });

    // Validation error on Sign-in (submit bad nonce)
    await cdp.eval(sid, `(() => {
      const inp = document.querySelector('input[type="password"], input[type="text"]');
      if (inp) {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        setter.call(inp, 'invalid-nonce-value');
        inp.dispatchEvent(new Event('input', { bubbles: true }));
      }
      const btn = [...document.querySelectorAll('button')].find(b => /unlock|sign in/i.test(b.textContent || ''));
      if (btn) btn.click();
    })()`);
    await sleep(500);
    await snap(cdp, sid, capturesDir, telemetry, "01b-signin-loopback-error", { screen: "Sign-in (Loopback)", skin: "modern", palette: "skin-light", state: "error" });

    // Unlock empty root with valid nonce
    await cdp.send("Page.navigate", { url: `${emptyUrl}/#bootstrap=${emptyNonce}` }, sid);
    await sleep(1000);
    await snap(cdp, sid, capturesDir, telemetry, "02-home-empty-modern-light", { screen: "Home", skin: "modern", palette: "skin-light", state: "empty" });

    // Check empty states on Discover, Groups, Queue, Saved views, Downloads, Rules
    for (const [slug, navName] of [
      ["02b-discover-empty", "Discover"],
      ["02c-groups-empty", "Groups"],
      ["02d-queue-empty", "Queue"],
      ["02e-saved-empty", "Saved views"],
      ["02f-downloads-empty", "Downloads"],
      ["02g-rules-empty", "Rules"],
    ]) {
      await clickByText(cdp, sid, navName, { scopeSel: "nav" });
      await sleep(550);
      await snap(cdp, sid, capturesDir, telemetry, slug, { screen: navName, skin: "modern", palette: "skin-light", state: "empty" });
    }
    killProc(appEmpty.proc);
    appEmpty = null;
    await sleep(300);

    // =========================================================================
    // PHASE 2: DOCKER SIGN-IN GATE
    // =========================================================================
    console.log("=== PHASE 2: Docker AuthGate ===");
    const pwFile = path.join(args.scratch, "docker-pw.txt");
    if (fs.existsSync(pwFile) && fs.existsSync(path.join(args.scratch, "root-docker"))) {
      try {
        const dockerUrl = `http://localhost:${args.portDocker}`;
        appDocker = startApp(args, path.join(args.scratch, "root-docker"), args.portDocker, {
          BINDIGGITY_MODE: "docker",
          BINDIGGITY_DEDICATED_HOSTNAME: "localhost",
          BINDIGGITY_HOSTNAME_IS_DEDICATED: "true",
          BINDIGGITY_ADMIN_PASSWORD_FILE: pwFile,
        });
        await waitHealth(dockerUrl, appDocker.proc, appDocker.logs, "localhost");
        await cdp.send("Page.navigate", { url: dockerUrl }, sid);
        await sleep(900);
        await snap(cdp, sid, capturesDir, telemetry, "01c-signin-docker-modern-light", { screen: "Sign-in (Docker)", skin: "modern", palette: "skin-light", state: "default" });
      } catch (e) {
        telemetry.errors.push(`docker-signin: ${e.message}`);
      } finally {
        killProc(appDocker?.proc);
        appDocker = null;
        await sleep(300);
      }
    }

    // =========================================================================
    // PHASE 3: RICH ROOT (2250×1260 MODERN LIGHT — EVERY SCREEN, VIEW & STATE)
    // =========================================================================
    console.log("=== PHASE 3: Rich root — Modern Light @ 2250x1260 ===");
    const richUrl = `http://127.0.0.1:${args.portRich}`;
    appRich = startApp(args, path.join(args.scratch, "root-rich"), args.portRich);
    await waitHealth(richUrl, appRich.proc, appRich.logs);
    const richNonce = readNonce(path.join(args.scratch, "root-rich"));

    // Unlock rich root
    await cdp.send("Page.navigate", { url: `${richUrl}/#bootstrap=${richNonce}` }, sid);
    await sleep(1600);

    // Ensure Modern + Light default explicitly via Settings -> Appearance
    await openSkinViaUI(cdp, sid, "Modern", "Light");

    // 3.1 Home (Rich, crawling)
    await clickByText(cdp, sid, "Home", { scopeSel: "nav" });
    await sleep(800);
    await snap(cdp, sid, capturesDir, telemetry, "10-home-rich-modern-light", { screen: "Home", skin: "modern", palette: "skin-light", state: "crawling" });

    // Capture initial navigation motion strip Home -> Discover
    telemetry.motion.push(await captureMotionStrip(cdp, sid, capturesDir, "home-to-discover", async () => {
      await clickByText(cdp, sid, "Discover", { scopeSel: "nav", waitMs: 50 });
    }));
    await sleep(1200);

    // 3.2 Discover — Photos (Grid, Gallery, Details, Threaded, Grouped)
    await clickByText(cdp, sid, "Discover", { scopeSel: "nav" });
    await sleep(1200); // Allow thumbnails to load from sim!
    await snap(cdp, sid, capturesDir, telemetry, "11-discover-photos-grid-modern-light", { screen: "Discover (Photos Grid)", skin: "modern", palette: "skin-light", state: "crawling" });

    // Switch views inside Discover -> Photos
    for (const [slug, label] of [
      ["12-discover-photos-gallery", "Gallery"],
      ["13-discover-photos-details", "Details"],
      ["14-discover-photos-threaded", "Threaded"],
    ]) {
      const clicked = await clickByText(cdp, sid, label, { scopeSel: "main" });
      await sleep(900);
      await snap(cdp, sid, capturesDir, telemetry, slug, { screen: `Discover (Photos ${label})`, skin: "modern", palette: "skin-light", clicked });
    }

    // Grouped view (Group by Sender, Subject)
    await clickByText(cdp, sid, "Grid", { scopeSel: "main" });
    await sleep(400);
    await clickByText(cdp, sid, "Sender", { scopeSel: "main", exact: false });
    await sleep(800);
    await snap(cdp, sid, capturesDir, telemetry, "15-discover-photos-grouped-sender", { screen: "Discover (Grouped by Sender)", skin: "modern", palette: "skin-light" });

    // Right-click menu on a file / group & Open in grid view (opened-part page!)
    await clickByText(cdp, sid, "Details", { scopeSel: "main" });
    await sleep(600);
    const rcFile = await rightClickEl(cdp, sid, `document.querySelector('main table tbody tr, main .details-row, main .result-row, main [role="row"]')`);
    telemetry.context_menus.details_row = rcFile;
    if (rcFile?.menu) {
      await snap(cdp, sid, capturesDir, telemetry, "16-context-menu-file-row", { screen: "Context Menu (File Row)", skin: "modern", palette: "skin-light" });
      // Try clicking "Open in grid view" submenu or item!
      const openGrid = await clickByText(cdp, sid, "Open in grid view", { exact: false, scopeSel: '[role="menu"], .context-menu' });
      if (openGrid?.found) {
        await sleep(900);
        await snap(cdp, sid, capturesDir, telemetry, "17-opened-part-grid", { screen: "Opened Part (Grid)", skin: "modern", palette: "skin-light" });
        // Return back via Escape
        await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
        await sleep(400);
      } else {
        await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
      }
    }

    // Clear grouping and back to Grid
    await clickByText(cdp, sid, "None", { scopeSel: "main", exact: false });
    await clickByText(cdp, sid, "Grid", { scopeSel: "main" });
    await sleep(700);

    // Content tabs: Videos, Archives, Unidentified
    for (const [slug, tab] of [
      ["18-discover-videos", "Videos"],
      ["19-discover-archives", "Archives"],
      ["20-discover-unidentified", "Unidentified"],
    ]) {
      await clickByText(cdp, sid, tab, { scopeSel: "main" });
      await sleep(1000);
      await snap(cdp, sid, capturesDir, telemetry, slug, { screen: `Discover (${tab})`, skin: "modern", palette: "skin-light" });
    }

    // Open Archive File Details pane (to inspect archive members & passwords!)
    await clickByText(cdp, sid, "Archives", { scopeSel: "main" });
    await sleep(500);
    await clickByText(cdp, sid, "technical-reference-pack-01", { exact: false, scopeSel: "main" });
    await sleep(700);
    await clickByText(cdp, sid, "Details", { exact: true });
    await sleep(500);
    await snap(cdp, sid, capturesDir, telemetry, "21-archive-details-passwords", { screen: "Archive Details & Passwords", skin: "modern", palette: "skin-light" });

    // Open Video Player in Media Viewer!
    await clickByText(cdp, sid, "Videos", { scopeSel: "main" });
    await sleep(800);
    // Double-click or click first video tile/row to launch viewer
    await cdp.eval(sid, `(() => {
      const target = document.querySelector('main .media-tile, main .result-card, main .card, main tbody tr');
      if (target) target.click();
    })()`);
    await sleep(900);
    await snap(cdp, sid, capturesDir, telemetry, "22-video-player-viewer", { screen: "Media Viewer (Video)", skin: "modern", palette: "skin-light" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
    await sleep(300);

    // Sets projection + Set Inspector (46-member set!)
    await clickByText(cdp, sid, "Photos", { scopeSel: "main" });
    await sleep(500);
    await clickByText(cdp, sid, "Sets", { scopeSel: "main" });
    await sleep(900);
    await snap(cdp, sid, capturesDir, telemetry, "23-discover-sets-modern-light", { screen: "Discover (Sets)", skin: "modern", palette: "skin-light" });
    await clickByText(cdp, sid, "Inspect", { exact: false, scopeSel: "main" });
    await sleep(800);
    await snap(cdp, sid, capturesDir, telemetry, "24-set-inspector-modern-light", { screen: "Set Inspector (46 members)", skin: "modern", palette: "skin-light" });

    // Right-click menu on a set card
    telemetry.context_menus.set_card = await rightClickEl(cdp, sid, `document.querySelector('main .set-card, main .result-card, main article')`);
    if (telemetry.context_menus.set_card?.menu) {
      await snap(cdp, sid, capturesDir, telemetry, "24b-context-menu-set", { screen: "Context Menu (Set)", skin: "modern", palette: "skin-light" });
      await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
    }

    // Filters popover, Sort menu, View options, Selection bar!
    await clickByText(cdp, sid, "Files", { scopeSel: "main" });
    await sleep(600);
    await clickByText(cdp, sid, "Filters", { exact: false, scopeSel: "main" });
    await sleep(300);
    await snap(cdp, sid, capturesDir, telemetry, "25-discover-filters-popover", { screen: "Filters Popover", skin: "modern", palette: "skin-light" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    // Sort menu
    await clickByText(cdp, sid, "Sort", { exact: false, scopeSel: "main" });
    await sleep(300);
    await snap(cdp, sid, capturesDir, telemetry, "25b-discover-sort-menu", { screen: "Sort Menu", skin: "modern", palette: "skin-light" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    // Multi-selection bar (select 2 checkboxes!)
    const selRes = await cdp.eval(sid, `(() => {
      const cbs = [...document.querySelectorAll('main input[type="checkbox"]')].filter(c => {
        const r = c.getBoundingClientRect(); return r.width > 0 && r.height > 0;
      });
      if (cbs[0]) cbs[0].click();
      if (cbs[1]) cbs[1].click();
      return cbs.length;
    })()`);
    await sleep(400);
    await snap(cdp, sid, capturesDir, telemetry, "26-discover-multiselect-bar", { screen: "Multi-selection Bar", skin: "modern", palette: "skin-light", checkboxesFound: selRes });

    // Photo Viewer + inspector motion strip
    telemetry.motion.push(await captureMotionStrip(cdp, sid, capturesDir, "inspector-toggle", async () => {
      await clickByText(cdp, sid, "Details", { scopeSel: "main", exact: true, waitMs: 40 });
    }));
    await cdp.eval(sid, `(() => { const img = document.querySelector('main .media-tile, main .result-card img'); if (img) img.click(); })()`);
    await sleep(800);
    await snap(cdp, sid, capturesDir, telemetry, "27-photo-viewer-modal", { screen: "Media Viewer (Photo)", skin: "modern", palette: "skin-light" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
    await sleep(250);
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27); // clear selection -> Undo clear selection notice!
    await sleep(250);
    await snap(cdp, sid, capturesDir, telemetry, "27b-undo-clear-selection", { screen: "Undo Clear Selection Notice", skin: "modern", palette: "skin-light" });

    // 3.3 Header Overlays (Command Palette, Providers, Crawl, Activity, Session Menu)
    await pressKey(cdp, sid, "k", 2, "KeyK", 75); // Ctrl+K
    await sleep(300);
    await snap(cdp, sid, capturesDir, telemetry, "28-command-palette", { screen: "Command Palette (Ctrl+K)", skin: "modern", palette: "skin-light" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    for (const [slug, sel] of [
      ["28b-header-session-menu", 'header button[aria-haspopup], header button[aria-label*="menu" i], header button[aria-label*="session" i], header button[aria-label*="account" i]'],
      ["28c-header-activity", 'header button[aria-label*="activity" i], header button[aria-label*="notif" i]'],
    ]) {
      const ok = await cdp.eval(sid, `(() => { const b = document.querySelector(${JSON.stringify(sel)}); if (!b) return false; b.click(); return true; })()`);
      if (ok) {
        await sleep(300);
        await snap(cdp, sid, capturesDir, telemetry, slug, { screen: slug, skin: "modern", palette: "skin-light" });
        await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
      }
    }

    // Shortcuts Dialog (?)
    await pressKey(cdp, sid, "?", 1, "Slash", 191);
    await sleep(300);
    await snap(cdp, sid, capturesDir, telemetry, "28d-shortcuts-dialog", { screen: "Shortcuts Dialog", skin: "modern", palette: "skin-light" });
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    // 3.4 Context menus on shell regions (header logo, rail, footer, empty canvas)
    telemetry.context_menus.header_logo = await rightClickEl(cdp, sid, `document.querySelector('header img, header .brand')`);
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
    telemetry.context_menus.nav_rail = await rightClickEl(cdp, sid, `document.querySelector('nav')`);
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
    telemetry.context_menus.footer = await rightClickEl(cdp, sid, `document.querySelector('footer')`);
    await pressKey(cdp, sid, "Escape", 0, "Escape", 27);

    // 3.5 Groups — Your groups (Compact, Standard, Detailed), Expanded row tabs, All crawls, Find groups
    await clickByText(cdp, sid, "Groups", { scopeSel: "nav" });
    await sleep(800);
    await snap(cdp, sid, capturesDir, telemetry, "30-groups-your-groups-modern-light", { screen: "Groups (Your groups)", skin: "modern", palette: "skin-light", state: "crawling" });

    // Right-click menu on a group row
    telemetry.context_menus.group_row = await rightClickEl(cdp, sid, `document.querySelector('main .group-main, main .group-row')`);
    if (telemetry.context_menus.group_row?.menu) {
      await snap(cdp, sid, capturesDir, telemetry, "30b-context-menu-group-row", { screen: "Context Menu (Group Row)", skin: "modern", palette: "skin-light" });
      await pressKey(cdp, sid, "Escape", 0, "Escape", 27);
    }

    // Open a group's Settings / Crawls / Crawl a part panel
    const openedGroup = await clickByText(cdp, sid, "Settings", { scopeSel: "main", exact: true });
    await sleep(600);
    await snap(cdp, sid, capturesDir, telemetry, "31-groups-row-expanded-settings", { screen: "Groups (Row Settings)", skin: "modern", palette: "skin-light", openedGroup });
    await clickByText(cdp, sid, "Crawls", { scopeSel: "main", exact: false });
    await sleep(450);
    await snap(cdp, sid, capturesDir, telemetry, "31b-groups-row-expanded-crawls", { screen: "Groups (Row Crawls)", skin: "modern", palette: "skin-light" });
    await clickByText(cdp, sid, "Crawl a part", { scopeSel: "main", exact: false });
    await sleep(450);
    await snap(cdp, sid, capturesDir, telemetry, "31c-groups-row-expanded-crawl-part", { screen: "Groups (Row Crawl a part)", skin: "modern", palette: "skin-light" });

    // All crawls & Find groups tabs
    await clickByText(cdp, sid, "All crawls", { scopeSel: "main", exact: false });
    await sleep(600);
    await snap(cdp, sid, capturesDir, telemetry, "32-groups-all-crawls", { screen: "Groups (All crawls)", skin: "modern", palette: "skin-light" });
    await clickByText(cdp, sid, "Find groups", { scopeSel: "main", exact: false });
    await sleep(600);
    await snap(cdp, sid, capturesDir, telemetry, "33-groups-find-groups", { screen: "Groups (Find groups)", skin: "modern", palette: "skin-light" });

    // 3.6 Saved views
    await clickByText(cdp, sid, "Saved views", { scopeSel: "nav" });
    await sleep(600);
    await snap(cdp, sid, capturesDir, telemetry, "34-saved-views-modern-light", { screen: "Saved views", skin: "modern", palette: "skin-light" });

    // 3.7 Queue
    await clickByText(cdp, sid, "Queue", { scopeSel: "nav" });
    await sleep(700);
    await snap(cdp, sid, capturesDir, telemetry, "35-queue-modern-light", { screen: "Queue", skin: "modern", palette: "skin-light" });

    // 3.8 Downloads (Local copies, NZB, Cache)
    await clickByText(cdp, sid, "Downloads", { scopeSel: "nav" });
    await sleep(600);
    await snap(cdp, sid, capturesDir, telemetry, "36-downloads-local-copies", { screen: "Downloads (Local copies)", skin: "modern", palette: "skin-light" });
    await clickByText(cdp, sid, "NZB", { scopeSel: "main", exact: false });
    await sleep(450);
    await snap(cdp, sid, capturesDir, telemetry, "36b-downloads-nzb", { screen: "Downloads (NZB)", skin: "modern", palette: "skin-light" });
    await clickByText(cdp, sid, "Cache", { scopeSel: "main", exact: false });
    await sleep(450);
    await snap(cdp, sid, capturesDir, telemetry, "36c-downloads-cache", { screen: "Downloads (Cache)", skin: "modern", palette: "skin-light" });

    // 3.9 Rules & review (Rules, Hidden files, Decision history)
    await clickByText(cdp, sid, "Rules", { scopeSel: "nav" });
    await sleep(600);
    await snap(cdp, sid, capturesDir, telemetry, "37-rules-modern-light", { screen: "Rules & review", skin: "modern", palette: "skin-light" });
    await clickByText(cdp, sid, "Hidden", { scopeSel: "main", exact: false });
    await sleep(450);
    await snap(cdp, sid, capturesDir, telemetry, "37b-rules-hidden", { screen: "Rules (Hidden files)", skin: "modern", palette: "skin-light" });
    await clickByText(cdp, sid, "Decision", { scopeSel: "main", exact: false });
    await sleep(450);
    await snap(cdp, sid, capturesDir, telemetry, "37c-rules-decisions", { screen: "Rules (Decision history)", skin: "modern", palette: "skin-light" });

    // 3.10 Settings — EVERY tab!
    await clickByText(cdp, sid, "Settings", { scopeSel: "nav" });
    await sleep(600);
    const settingsTabs = await cdp.eval(sid, `(() => {
      return [...document.querySelectorAll('main [role="tab"], main nav button, main .settings-tabs button')]
        .map(b => (b.textContent || '').trim()).filter(Boolean);
    })()`);
    telemetry.settings_tabs = settingsTabs;
    for (const tabName of settingsTabs) {
      const slug = tabName.toLowerCase().replace(/[^a-z0-9]+/g, "-").slice(0, 24);
      await clickByText(cdp, sid, tabName, { scopeSel: "main", exact: true });
      await sleep(550);
      await snap(cdp, sid, capturesDir, telemetry, `38-settings-${slug}-modern-light`, { screen: `Settings (${tabName})`, skin: "modern", palette: "skin-light" });
    }

    // About (check nav entry first)
    const aboutNav = await clickByText(cdp, sid, "About", { scopeSel: "nav" });
    if (aboutNav?.found) {
      await sleep(550);
      await snap(cdp, sid, capturesDir, telemetry, "39-about-modern-light", { screen: "About", skin: "modern", palette: "skin-light" });
    }

    // =========================================================================
    // PHASE 4: LOADING, ERROR & OFFLINE STATES (VIA CDP Fetch INTERCEPTION)
    // =========================================================================
    console.log("=== PHASE 4: Loading, Error & Offline states ===");
    // Capture loading state by delaying /api/v1/query by 1.8s
    await cdp.send("Fetch.enable", { patterns: [{ urlPattern: "*/api/v1/query*", requestStage: "Request" }] }, sid);
    const fetchHandlerLoading = async (params) => {
      await sleep(1800);
      try { await cdp.send("Fetch.continueRequest", { requestId: params.requestId }, sid); } catch {}
    };
    cdp.on("Fetch.requestPaused", fetchHandlerLoading);
    await clickByText(cdp, sid, "Discover", { scopeSel: "nav", waitMs: 50 });
    await sleep(450); // right after 300ms fade -> skeleton + Working bar!
    await snap(cdp, sid, capturesDir, telemetry, "40-state-loading-skeleton", { screen: "Discover (Loading)", skin: "modern", palette: "skin-light", state: "loading" });
    await sleep(1600);
    await cdp.send("Fetch.disable", {}, sid);

    // Offline Mode toggle via footer button!
    const offClicked = await clickByText(cdp, sid, "Offline", { exact: false, scopeSel: "footer" });
    await sleep(500);
    await snap(cdp, sid, capturesDir, telemetry, "41-state-offline-mode", { screen: "Offline Mode", skin: "modern", palette: "skin-light", state: "offline", offClicked });
    if (offClicked?.found) {
      await clickByText(cdp, sid, "Offline", { exact: false, scopeSel: "footer" });
      await sleep(300);
    }

    // =========================================================================
    // PHASE 5: MODERN DARK @ 2250×1260 (KEY SCREENS)
    // =========================================================================
    console.log("=== PHASE 5: Modern Dark @ 2250x1260 ===");
    await openSkinViaUI(cdp, sid, "Modern", "Dark");
    for (const [slug, navName] of [
      ["50-home-modern-dark", "Home"],
      ["51-discover-grid-modern-dark", "Discover"],
      ["52-groups-modern-dark", "Groups"],
      ["53-queue-modern-dark", "Queue"],
      ["54-downloads-modern-dark", "Downloads"],
      ["55-rules-modern-dark", "Rules"],
      ["56-settings-modern-dark", "Settings"],
      ["57-about-modern-dark", "About"],
    ]) {
      const ok = await clickByText(cdp, sid, navName, { scopeSel: "nav" });
      if (ok?.found) {
        await sleep(750);
        await snap(cdp, sid, capturesDir, telemetry, slug, { screen: navName, skin: "modern", palette: "skin-dark" });
      }
    }

    // =========================================================================
    // PHASE 6: OTHER 4 SKINS × LIGHT & DARK @ 2250×1260
    // =========================================================================
    console.log("=== PHASE 6: Other 4 skins Light & Dark ===");
    const skinMatrix = [
      ["retro-90s", "'90s Retro", "Light", "light"],
      ["retro-90s", "'90s Retro", "Dark", "dark"],
      ["minimalistic", "Minimalistic", "Light", "light"],
      ["minimalistic", "Minimalistic", "Dark", "dark"],
      ["retro-futuristic", "Retro-Futuristic", "Light", "light"],
      ["retro-futuristic", "Retro-Futuristic", "Dark", "dark"],
      ["futuristic", "Futuristic", "Light", "light"],
      ["futuristic", "Futuristic", "Dark", "dark"],
    ];
    for (const [skinId, skinLabel, palLabel, palSlug] of skinMatrix) {
      const applied = await openSkinViaUI(cdp, sid, skinLabel, palLabel);
      telemetry.skin_checks[`${skinId}-${palSlug}`] = applied;
      for (const [scSlug, navName] of [
        ["home", "Home"],
        ["discover", "Discover"],
        ["groups", "Groups"],
        ["queue", "Queue"],
      ]) {
        await clickByText(cdp, sid, navName, { scopeSel: "nav" });
        await sleep(650);
        await snap(cdp, sid, capturesDir, telemetry, `60-skin-${skinId}-${palSlug}-${scSlug}`, {
          screen: navName, skin: skinId, palette: `skin-${palSlug}`,
        });
      }
    }

    // Return to Modern Light for responsive sweep
    await openSkinViaUI(cdp, sid, "Modern", "Light");

    // =========================================================================
    // PHASE 7: RESPONSIVE WIDTHS & 150% WINDOWS SCALING
    // =========================================================================
    console.log("=== PHASE 7: Responsive widths & 150% Windows scaling ===");
    const viewports = [
      ["1440", 1440, 900, 1],
      ["1024", 1024, 768, 1],
      ["390", 390, 844, 2],
      ["win150-1500x840", 1500, 840, 1.5], // 2250×1260 physical Windows window at 150% scaling!
      ["win150-2250x1260", 2250, 1260, 1.5],
    ];
    for (const [vSlug, w, h, dpr] of viewports) {
      await setViewport(cdp, sid, w, h, dpr);
      for (const [scSlug, navName] of [
        ["home", "Home"],
        ["discover", "Discover"],
        ["groups", "Groups"],
        ["queue", "Queue"],
      ]) {
        await clickByText(cdp, sid, navName, { scopeSel: "nav" });
        await sleep(550);
        await snap(cdp, sid, capturesDir, telemetry, `70-resp-${vSlug}-${scSlug}`, {
          screen: navName, skin: "modern", palette: "skin-light", viewport: `${w}x${h}@${dpr}`,
        });
      }
    }

    // =========================================================================
    // PHASE 8: KEYBOARD FOCUS VISIBILITY CHECK @ 2250×1260
    // =========================================================================
    console.log("=== PHASE 8: Keyboard & focus check ===");
    await setViewport(cdp, sid, 2250, 1260, 1);
    await clickByText(cdp, sid, "Discover", { scopeSel: "nav" });
    await sleep(500);
    const focusStops = [];
    for (let i = 0; i < 12; i++) {
      await pressKey(cdp, sid, "Tab", 0, "Tab", 9);
      const info = await cdp.eval(sid, `(() => {
        const el = document.activeElement;
        if (!el || el === document.body) return null;
        const r = el.getBoundingClientRect();
        const cs = getComputedStyle(el);
        return {
          tag: el.tagName,
          label: (el.getAttribute('aria-label') || el.textContent || el.placeholder || '').trim().slice(0, 40),
          outlineWidth: cs.outlineWidth,
          outlineStyle: cs.outlineStyle,
          outlineColor: cs.outlineColor,
          boxShadow: cs.boxShadow,
          rect: { x: Math.round(r.x), y: Math.round(r.y), w: Math.round(r.width), h: Math.round(r.height) },
        };
      })()`);
      if (info) focusStops.push(info);
    }
    telemetry.keyboard.tab_stops = focusStops;
    await snap(cdp, sid, capturesDir, telemetry, "80-keyboard-focus-visible", { screen: "Discover (Keyboard Focus)", skin: "modern", palette: "skin-light", state: "focus" });

    // Save telemetry
    telemetry.finished_at = new Date().toISOString();
    telemetry.total_shots = Object.keys(telemetry.shots).length;
    const outPath = path.join(args.outDir, "telemetry.json");
    fs.writeFileSync(outPath, JSON.stringify(telemetry, null, 2), "utf8");
    console.log(`DONE! Captured ${telemetry.total_shots} shots. Telemetry: ${outPath}`);
  } finally {
    cdp?.close();
    killProc(chrome?.proc);
    killProc(appEmpty?.proc);
    killProc(appRich?.proc);
    killProc(appDocker?.proc);
  }
}

run().catch((err) => {
  console.error("FATAL:", err);
  process.exit(1);
});
