#!/usr/bin/env node
/**
 * Render the 5 Before/After UX/UI mockups (M01..M05) strictly using
 * BINDIGGITY_DESIGN_SYSTEM.md Modern Light tokens:
 *   bg #F2F3F8 | surface #FFFFFF | surfaceAlt #F0F1F6 | border #858A9C
 *   text #161B30 | muted #535A6E | accent #BA5A10 | accentText #FFFFFF
 *   danger #B42318 | success #17703E | warning #7F4E00
 */

import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const CHROME_PATH = "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const BASE_CSS = `
  :root {
    --bg: #F2F3F8; --surface: #FFFFFF; --surface-alt: #F0F1F6; --border: #858A9C; --border-soft: #D6D9E4;
    --text: #161B30; --muted: #535A6E; --accent: #BA5A10; --accent-soft: #FDF0E6; --accent-text: #FFFFFF;
    --danger: #B42318; --danger-soft: #FDECEA; --success: #17703E; --success-soft: #E9F5EE;
    --warning: #7F4E00; --warning-soft: #FEF5E4; --navy: #0B1235;
  }
  * { box-sizing: border-box; }
  body { margin: 0; font-family: "Segoe UI", system-ui, -apple-system, sans-serif; background: var(--bg); color: var(--text); font-size: 14px; }
  .shell { display: grid; grid-template-rows: 52px 1fr 32px; height: 100vh; }
  .topbar { background: var(--navy); color: #fff; display: flex; align-items: center; gap: 16px; padding: 0 18px; }
  .brand { font-weight: 800; font-size: 17px; letter-spacing: -0.02em; color: #FFC600; }
  .search { flex: 1; max-width: 420px; background: #fff; color: var(--muted); border-radius: 999px; height: 32px; display: flex; align-items: center; padding: 0 14px; font-size: 13px; justify-content: space-between; }
  .kbd { border: 1px solid #C8CDD9; border-radius: 6px; padding: 1px 6px; font-size: 11px; color: var(--muted); }
  .top-right { margin-left: auto; display: flex; align-items: center; gap: 10px; font-size: 12px; }
  .hdr-pill { background: rgba(255,255,255,0.1); border-radius: 999px; padding: 5px 12px; display: flex; align-items: center; gap: 6px; }
  .dot-ok { width: 8px; height: 8px; border-radius: 999px; background: #26C281; }
  .dot-warn { width: 8px; height: 8px; border-radius: 999px; background: #FFC46B; }
  .body-grid { display: grid; grid-template-columns: 204px minmax(0,1fr); min-height: 0; }
  .rail { background: var(--surface); border-right: 1px solid var(--border-soft); padding: 12px 10px; display: flex; flex-direction: column; gap: 2px; }
  .rail-item { display: flex; align-items: center; justify-content: space-between; padding: 7px 10px; border-radius: 10px; font-size: 13px; color: var(--text); }
  .rail-item.active { background: var(--accent); color: var(--accent-text); font-weight: 600; }
  .rail-cnt { font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
  .rail-item.active .rail-cnt { color: #fff; }
  .rail-sep { height: 1px; background: var(--border-soft); margin: 8px 4px; }
  .main { padding: 16px 20px; overflow: hidden; display: flex; flex-direction: column; gap: 12px; min-width: 0; }
  .footer { background: var(--surface); border-top: 1px solid var(--border-soft); display: flex; align-items: center; gap: 16px; padding: 0 18px; font-size: 12px; color: var(--muted); }
  .footer-right { margin-left: auto; display: flex; align-items: center; gap: 8px; font-weight: 600; }
  .btn { display: inline-flex; align-items: center; justify-content: center; gap: 6px; height: 32px; padding: 0 12px; border-radius: 10px; border: 1px solid var(--border); background: var(--surface); color: var(--text); font-size: 13px; font-weight: 500; }
  .btn-primary { background: var(--accent); color: var(--accent-text); border-color: var(--accent); font-weight: 600; }
  .pill { display: inline-flex; align-items: center; gap: 6px; height: 30px; padding: 0 12px; border-radius: 999px; border: 1px solid var(--border-soft); background: var(--surface); font-size: 12.5px; color: var(--text); }
  .tab-bar { display: flex; gap: 4px; border-bottom: 1px solid var(--border-soft); }
  .tab { height: 38px; padding: 0 14px; display: inline-flex; align-items: center; gap: 8px; font-size: 13.5px; color: var(--muted); border-bottom: 2px solid transparent; }
  .tab.active { color: var(--text); font-weight: 600; border-bottom-color: var(--accent); }
  .card { background: var(--surface); border: 1px solid var(--border-soft); border-radius: 16px; padding: 12px; }
  .photo-box { height: 108px; border-radius: 10px; display: flex; align-items: flex-end; justify-content: space-between; padding: 8px; color: #fff; font-size: 11px; font-weight: 600; }
  .t1 { background: linear-gradient(160deg, #1d3f6e, #d9822b); }
  .t2 { background: linear-gradient(160deg, #174c4f, #6fb3b8); }
  .t3 { background: linear-gradient(160deg, #5a385f, #e57a7a); }
  .t4 { background: linear-gradient(160deg, #274a38, #9bb86f); }
  .t5 { background: linear-gradient(160deg, #2c3e50, #7f8c8d); }
  .t6 { background: linear-gradient(160deg, #704214, #d9a05b); }
  .t7 { background: linear-gradient(160deg, #1e2a5a, #5c7cfa); }
  .chk { width: 16px; height: 16px; border-radius: 4px; border: 1.5px solid rgba(255,255,255,0.9); background: rgba(0,0,0,0.22); }
  .meta { font-size: 12px; color: var(--muted); margin-top: 4px; font-variant-numeric: tabular-nums; }
  .fname { font-weight: 600; font-size: 12.5px; margin-top: 8px; line-height: 1.3; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .tag-ok { display: inline-flex; align-items: center; gap: 4px; color: var(--success); background: var(--success-soft); border-radius: 999px; padding: 2px 8px; font-size: 11.5px; font-weight: 600; }
  .tag-warn { display: inline-flex; align-items: center; gap: 4px; color: var(--warning); background: var(--warning-soft); border-radius: 999px; padding: 2px 8px; font-size: 11.5px; font-weight: 600; }
  .tag-bad { display: inline-flex; align-items: center; gap: 4px; color: var(--danger); background: var(--danger-soft); border-radius: 999px; padding: 2px 8px; font-size: 11.5px; font-weight: 600; }
  .muted { color: var(--muted); }
  .h1 { font-size: 22px; font-weight: 800; letter-spacing: -0.02em; margin: 0; display: inline-block; width: fit-content; }
  .h1-focused { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 4px; }
  .row-flex { display: flex; align-items: center; gap: 8px; flex-wrap: nowrap; }
  .num { text-align: right; font-variant-numeric: tabular-nums; }
`;

const MOCKUPS = [
  {
    id: "M01",
    before: "clean-06-opened-part-grid-page.png",
    title: "Opened sender page — preserved global rail counts & clean scope",
    resolves: "F01, F07, F10, F13",
    w: 1200, h: 675,
    html: `<div class="shell">
      <div class="topbar"><span class="brand">BinDiggity</span><div class="search"><span>Search files and senders</span><span class="kbd">Ctrl K</span></div><div class="top-right"><span class="hdr-pill"><span class="dot-ok"></span>Providers · 2 of 3 enabled</span><span class="hdr-pill">Crawl idle</span></div></div>
      <div class="body-grid">
        <div class="rail">
          <div class="rail-item"><span>Home</span></div>
          <div class="rail-item active"><span>Discover</span></div>
          <div class="rail-item"><span>Groups</span></div>
          <div class="rail-item"><span>Photos</span><span class="rail-cnt">10,209</span></div>
          <div class="rail-item"><span>Videos</span><span class="rail-cnt">5,081</span></div>
          <div class="rail-item"><span>Archives</span><span class="rail-cnt">5,075</span></div>
          <div class="rail-sep"></div>
          <div class="rail-item"><span>Queue</span></div>
          <div class="rail-item"><span>Downloads</span></div>
          <div class="rail-item"><span>Rules</span><span class="rail-cnt" style="background:var(--accent);color:#fff;padding:1px 7px;border-radius:999px;font-weight:700;">1</span></div>
        </div>
        <div class="main">
          <div class="row-flex" style="justify-content:space-between;">
            <div class="row-flex" style="gap:10px;">
              <button class="btn">←</button><button class="btn">‹</button><button class="btn">›</button>
              <div>
                <div class="muted" style="font-size:12px;">Discover</div>
                <div class="h1 h1-focused">nordic.collector@test.invalid</div>
                <div class="muted" style="font-size:12.5px;margin-top:2px;">Files from this sender · Global rail counts stay unchanged</div>
              </div>
            </div>
            <div class="row-flex">
              <button class="btn btn-primary">Grid</button><button class="btn">Gallery</button><button class="btn">Details</button><button class="btn">Threaded</button>
            </div>
          </div>
          <div class="tab-bar">
            <div class="tab active">Photos <strong class="num">11</strong></div>
            <div class="tab">Videos <span class="num">2</span></div>
            <div class="tab">Archives <span class="num">1</span></div>
            <div class="tab">Unidentified <span class="num">0</span></div>
          </div>
          <div class="row-flex">
            <span class="pill">Filters ▾</span><span class="pill">Any age ▾</span><span class="pill">Any size ▾</span><span class="pill">Counts</span>
            <span class="muted" style="font-size:12px;margin-left:6px;">(No redundant “Any sender” filter)</span>
            <span class="pill" style="margin-left:auto;">Sort: Date, newest ▾</span>
          </div>
          <div style="display:grid;grid-template-columns:repeat(4,minmax(0,1fr));gap:12px;">
            ${[
              ["alpine-spire-vertical-study-39.jpg", "3 hours ago · JPG · 15.8 KB", "t1", "Downloaded"],
              ["nordic-fjord-autumn-pine-01-34.jpg", "6 hours ago · JPG · 20 KB", "t2", ""],
              ["horizon-sweep-ultrawide-29.jpg", "8 hours ago · JPG · 13.2 KB", "t3", ""],
              ["botanical-fern-macro-03-24.jpg", "11 hours ago · JPG · 13.7 KB", "t4", ""],
              ["animated-sample-beacon-19.gif", "13 hours ago · GIF · 17.8 KB", "t7", "GIF"],
              ["coastal-cliffs-sunset-14.jpg", "16 hours ago · JPG · 770 KB", "t5", "Unavailable"],
              ["unbroken_token_filename_raw.jpg", "18 hours ago · JPG · 21.4 KB", "t6", ""],
              ["dusk-basin-square-comp.jpg", "21 hours ago · JPG · 21.8 KB", "t3", ""],
            ].map(([n, m, c, b]) => `<div class="card" style="padding:10px;"><div class="photo-box ${c}"><div class="chk"></div>${b ? `<span style="background:rgba(11,18,53,.75);padding:2px 6px;border-radius:6px;">${b}</span>` : ""}</div><div class="fname">${n}</div><div class="meta">${m}</div></div>`).join("")}
          </div>
        </div>
      </div>
      <div class="footer"><span>Sim Primary (TLS) · 2 of 3 enabled</span><span>1 paused</span><span>Offline mode: Off</span><span class="footer-right">Clear sender scope without losing global counts</span></div>
    </div>`,
  },
  {
    id: "M02",
    before: "24-set-inspector-modern-light.png",
    title: "Stable 7-col grid + concise 480 px Details dock (2250×1260)",
    resolves: "F10, F11, F13, F14",
    w: 2250, h: 1260, dpr: 1,
    html: `<div class="shell" style="grid-template-rows:64px 1fr 36px;">
      <div class="topbar" style="padding:0 24px;"><span class="brand" style="font-size:20px;">BinDiggity</span><div class="search" style="max-width:640px;height:38px;font-size:14px;"><span>Search files and senders</span><span class="kbd">Ctrl K</span></div><div class="top-right" style="font-size:13px;"><span class="hdr-pill"><span class="dot-ok"></span>Providers · 2 of 3 enabled</span><span class="hdr-pill">Crawl idle</span></div></div>
      <div class="body-grid" style="grid-template-columns:204px minmax(0,1fr);">
        <div class="rail" style="padding:14px 12px;gap:4px;">
          <div class="rail-item"><span>Home</span></div>
          <div class="rail-item active"><span>Discover</span></div>
          <div class="rail-item"><span>Groups</span></div>
          <div class="rail-item"><span>Photos</span><span class="rail-cnt">10,209</span></div>
          <div class="rail-item"><span>Videos</span><span class="rail-cnt">5,081</span></div>
          <div class="rail-item"><span>Archives</span><span class="rail-cnt">5,075</span></div>
          <div class="rail-sep"></div>
          <div class="rail-item"><span>Queue</span></div>
          <div class="rail-item"><span>Downloads</span></div>
          <div class="rail-item"><span>Rules</span><span class="rail-cnt" style="background:var(--accent);color:#fff;padding:1px 7px;border-radius:999px;font-weight:700;">1</span></div>
        </div>
        <div class="main" style="display:grid;grid-template-columns:minmax(0,1fr) 480px;gap:12px;padding:18px 20px;align-items:stretch;">
          <div style="display:flex;flex-direction:column;gap:12px;min-width:0;">
            <div class="row-flex" style="justify-content:space-between;"><div class="h1" style="font-size:26px;">Discover</div><div class="row-flex"><button class="btn btn-primary">Grid</button><button class="btn">Gallery</button><button class="btn">Details</button><button class="btn">Threaded</button></div></div>
            <div class="muted" style="font-size:13px;">2250×1260 · 7 columns × ~206 px preserved beside 480 px dock (12 px gutter) · target CLS ≤ 0.10</div>
            <div style="display:grid;grid-template-columns:repeat(7,minmax(0,1fr));gap:12px;">
              ${["t1","t5","t5","t5","t2","t3","t4","t7","t6","t4","t2","t3","t1","t5","t2","t3","t4","t7","t6","t1","t2","t3","t4","t5","t6","t7","t1","t2"].map((c,i) => `<div class="card" style="padding:9px;${i===0?'border:2px solid var(--accent);':''}"><div class="photo-box ${c}" style="height:150px;"><div class="chk"></div></div><div class="fname">study-frame-${39-i}.jpg</div><div class="meta">JPG · ${14+i} KB</div></div>`).join("")}
            </div>
          </div>
          <div class="card" style="border-color:var(--border);display:flex;flex-direction:column;gap:16px;padding:20px;">
            <div class="row-flex" style="justify-content:space-between;align-items:flex-start;"><div style="font-size:18px;font-weight:700;line-height:1.3;overflow-wrap:anywhere;">alpine-spire-vertical-study-39.jpg</div><button class="btn" style="padding:0 12px;flex:none;">✕</button></div>
            <div class="photo-box t1" style="height:310px;background-color:var(--surface-alt);"></div>
            <div class="row-flex">
              <button class="btn btn-primary" style="flex:1;height:38px;">Download</button>
              <button class="btn" style="height:38px;">Open viewer</button>
              <button class="btn" style="height:38px;">⋯</button>
            </div>
            <div style="display:grid;grid-template-columns:104px minmax(0,1fr);row-gap:12px;column-gap:12px;font-size:14px;">
              <span class="muted">Sender</span><span>nordic.collector@test.invalid</span>
              <span class="muted">Posted</span><span>Dec 26, 2026 · 6:48 PM</span>
              <span class="muted">Size</span><span class="num" style="text-align:left;">15.8 KB</span>
              <span class="muted">Group</span><span>alt.binaries.test.photos</span>
            </div>
            <div class="muted" style="font-size:13px;padding:10px 12px;background:var(--surface-alt);border-radius:10px;">Routine “Complete” and “Available” rows hidden — only exceptions appear.</div>
            <button class="btn" style="justify-content:space-between;margin-top:auto;height:36px;"><span>▸ Technical details (File ID, raw subject)</span></button>
          </div>
        </div>
      </div>
      <div class="footer" style="font-size:13px;"><span>Sim Primary (TLS) · 2 of 3 enabled</span><span>1 paused</span><span class="footer-right">480 px dock · 7-col grid (206 px cards) · Filename shown once</span></div>
    </div>`,
  },
  {
    id: "M03",
    before: "70-resp-win150-1500x840-discover.png",
    title: "150% Windows scaling (1500×840 @ DPR 1.5) — 236 px chrome budget (+74 px)",
    resolves: "F10, F13, F15, F22",
    w: 1500, h: 840, dpr: 1.5,
    html: `<div class="shell" style="grid-template-rows:60px 1fr 32px;">
      <div class="topbar" style="padding:0 16px;"><span class="brand">BinDiggity</span><div class="search" style="height:34px;max-width:520px;"><span>Search files and senders</span><span class="kbd">Ctrl K</span></div><div class="top-right"><span class="hdr-pill"><span class="dot-ok"></span>Providers · 2/3</span><span class="hdr-pill">Crawl idle</span></div></div>
      <div class="body-grid" style="grid-template-columns:196px minmax(0,1fr);">
        <div class="rail" style="padding:10px;">
          <div class="rail-item"><span>Home</span></div>
          <div class="rail-item active"><span>Discover</span></div>
          <div class="rail-item"><span>Groups</span></div>
          <div class="rail-item"><span>Photos</span><span class="rail-cnt">10,209</span></div>
          <div class="rail-item"><span>Videos</span><span class="rail-cnt">5,081</span></div>
          <div class="rail-item"><span>Archives</span><span class="rail-cnt">5,075</span></div>
          <div class="rail-sep"></div>
          <div class="rail-item"><span>Queue</span></div>
          <div class="rail-item"><span>Downloads</span></div>
        </div>
        <div class="main" style="padding:0 16px;gap:0;">
          <div class="row-flex" style="justify-content:space-between;height:48px;flex:none;">
            <div class="row-flex" style="gap:10px;"><span class="h1" style="font-size:21px;">Discover</span><span class="tag-ok">236 px chrome (28.1% of 840 px) · +74 px vs ~310 px</span></div>
            <div class="row-flex"><button class="btn" style="height:32px;">View options: Grid · Medium ▾</button><button class="btn btn-primary" style="height:32px;">100/page ▾</button></div>
          </div>
          <div class="row-flex" style="gap:8px;height:40px;flex:none;border-bottom:1px solid var(--border-soft);">
            <span class="tab active" style="height:40px;">Photos</span>
            <span class="tab" style="height:40px;">Videos</span>
            <span class="tab" style="height:40px;">Archives</span>
            <span class="tab" style="height:40px;">Unidentified</span>
          </div>
          <div class="row-flex" style="gap:8px;height:44px;flex:none;">
            <span class="pill" style="height:32px;">Filters ▾</span>
            <span class="pill" style="height:32px;">Followed groups ▾</span>
            <span class="pill" style="height:32px;">Any sender ▾</span>
            <span class="pill" style="height:32px;">Any age ▾</span>
            <span class="pill" style="height:32px;margin-left:auto;">Sort: Newest ▾</span>
          </div>
          <div style="display:grid;grid-template-columns:repeat(5,minmax(0,1fr));gap:12px;padding-top:12px;align-content:start;">
            ${[
              ["alpine-spire-39.jpg","t1"],["coastal-cliffs-38.jpg","t5"],["mountain-lake-37.jpg","t2"],["botanical-fern-36.jpg","t4"],["nordic-fjord-34.jpg","t2"],
              ["unbroken_token_33.jpg","t3"],["very-long-name-32.jpg","t6"],["animated-beacon-31.gif","t7"],["horizon-sweep-29.jpg","t1"],["dusk-basin-28.jpg","t3"],
              ["alpine-study-27.jpg","t4"],["coastal-view-26.jpg","t2"],["cliff-dusk-25.jpg","t5"],["pine-ridge-24.jpg","t4"],["slate-arch-23.jpg","t6"],
            ].map(([n,c]) => `<div class="card" style="padding:8px;"><div class="photo-box ${c}" style="height:142px;"><div class="chk"></div></div><div class="fname">${n}</div><div class="meta">3h ago · JPG · 15.8 KB</div></div>`).join("")}
          </div>
        </div>
      </div>
      <div class="footer" style="font-size:12px;"><span>Sim Primary · 2 of 3 enabled</span><span>1 paused</span><span class="footer-right">60 + 48 + 40 + 44 + 32 + 12 = 236 px chrome · 604 px content</span></div>
    </div>`,
  },
  {
    id: "M04",
    before: "gap-05-groups-all-crawls-populated.png",
    title: "All crawls — exception-first state, 320 px progress cap & aligned compact numbers",
    resolves: "F04, F06, F17, F19, F20",
    w: 1200, h: 675,
    html: `<div class="shell">
      <div class="topbar"><span class="brand">BinDiggity</span><div class="search"><span>Search files and senders</span><span class="kbd">Ctrl K</span></div><div class="top-right"><span class="hdr-pill"><span class="dot-ok"></span>Providers · 2 of 3 enabled</span><span class="hdr-pill">Crawl idle</span></div></div>
      <div class="body-grid">
        <div class="rail">
          <div class="rail-item"><span>Home</span></div>
          <div class="rail-item"><span>Discover</span></div>
          <div class="rail-item active"><span>Groups</span></div>
          <div class="rail-item"><span>Photos</span><span class="rail-cnt">10,209</span></div>
          <div class="rail-item"><span>Queue</span></div>
        </div>
        <div class="main">
          <div class="h1">Groups</div>
          <div class="tab-bar"><div class="tab">Your groups</div><div class="tab active">All crawls</div><div class="tab">Find groups</div></div>
          <div class="row-flex" style="margin-top:4px;gap:6px;">
            <span class="pill" style="border-color:var(--accent);font-weight:600;">All 40</span>
            <span class="pill">Running</span><span class="pill">Queued</span><span class="pill">Paused 1</span><span class="pill">Failed 3</span><span class="pill">Completed 36</span>
            <span class="pill" style="margin-left:auto;">Sort: Newest first ▾</span>
          </div>
          <div class="card" style="padding:0;overflow:hidden;">
            <table style="width:100%;table-layout:fixed;border-collapse:collapse;font-size:12.5px;">
              <thead><tr style="background:var(--surface-alt);color:var(--muted);font-size:12px;border-bottom:1px solid var(--border-soft);">
                <th style="text-align:left;padding:10px 12px;">Newsgroup</th>
                <th style="text-align:left;padding:10px 8px;width:96px;">Provider</th>
                <th style="text-align:left;padding:10px 8px;width:96px;">State</th>
                <th style="text-align:left;padding:10px 8px;width:185px;">Progress</th>
                <th class="num" style="padding:10px 10px;width:68px;">Headers</th>
                <th style="text-align:right;padding:10px 12px;width:88px;">Actions</th>
              </tr></thead>
              <tbody>
                <tr style="border-bottom:1px solid var(--border-soft);height:48px;">
                  <td style="padding:8px 12px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">alt.binaries.test.crawl.paused</td>
                  <td style="padding:8px 8px;white-space:nowrap;" class="muted">Sim Primary</td>
                  <td style="padding:8px 8px;"><span class="tag-warn" style="white-space:nowrap;">⏸ Paused</span></td>
                  <td style="padding:8px 8px;"><div style="width:160px;height:6px;background:var(--surface-alt);border-radius:999px;overflow:hidden;"><div style="width:44%;height:100%;background:var(--accent);"></div></div><div class="muted" style="font-size:11px;margin-top:2px;">44% · 42.1K of 95.0K</div></td>
                  <td class="num" style="padding:8px 10px;">42.1K</td>
                  <td style="padding:8px 12px;text-align:right;"><button class="btn" style="height:28px;padding:0 10px;">Resume</button></td>
                </tr>
                <tr style="border-bottom:1px solid var(--border-soft);height:56px;background:#FFF9F8;">
                  <td style="padding:8px 12px;overflow:hidden;"><div style="font-weight:600;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">alt.binaries.test.crawl.failed</div><div style="font-size:11.5px;color:var(--danger);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">TLS handshake timed out (30s, sim-fill)</div></td>
                  <td style="padding:8px 8px;white-space:nowrap;" class="muted">Sim Fill</td>
                  <td style="padding:8px 8px;"><span class="tag-bad" style="white-space:nowrap;">⚠ Failed</span></td>
                  <td style="padding:8px 8px;"><div style="width:160px;height:6px;background:var(--surface-alt);border-radius:999px;overflow:hidden;"><div style="width:6%;height:100%;background:var(--danger);"></div></div><div class="muted" style="font-size:11px;margin-top:2px;">6% · 12.1K of 200.0K</div></td>
                  <td class="num" style="padding:8px 10px;">12.1K</td>
                  <td style="padding:8px 12px;text-align:right;"><button class="btn" style="height:28px;padding:0 10px;">Retry</button></td>
                </tr>
                ${[
                  ["alt.binaries.test.unidentified.misc.binaries.par2.nfo.sfv.samples", "Sim Primary", "Everything already on record", "—", "5m ago"],
                  ["alt.binaries.test.archives.fonts.open.source.typography.specimen.packs", "Sim Primary", "Everything already on record", "—", "4m ago"],
                  ["alt.binaries.test.video.animation.abstract.geometric.loops.experiments", "Sim Primary", "Everything already on record", "—", "5m ago"],
                  ["alt.binaries.test.photography.architecture.brutalist.concrete.studies", "Sim Primary", "Everything already on record", "—", "5m ago"],
                  ["alt.binaries.test.photography.landscapes.ultrawide.raw.archive.collection", "Sim Primary", "Everything already on record", "—", "5m ago"],
                  ["alt.binaries.test.crawl.stopped", "Sim Primary", "Everything already on record", "—", "5m ago"],
                ].map(([g,p,n,h,t]) => `<tr style="border-bottom:1px solid var(--border-soft);height:42px;">
                  <td style="padding:6px 12px;font-weight:500;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;">${g}</td>
                  <td style="padding:6px 8px;white-space:nowrap;" class="muted">${p}</td>
                  <td style="padding:6px 8px;white-space:nowrap;" class="muted">Completed</td>
                  <td style="padding:6px 8px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;" class="muted">${n}</td>
                  <td class="num muted" style="padding:6px 10px;">${h}</td>
                  <td class="muted" style="padding:6px 12px;text-align:right;font-size:12px;white-space:nowrap;">${t}</td>
                </tr>`).join("")}
              </tbody>
            </table>
          </div>
          <div class="muted" style="font-size:12px;">Routine “Completed” rows use calm muted text so Paused &amp; Failed stand out immediately (36 completed rows preserved; compact K/M notation &amp; right-aligned numeric headers).</div>
        </div>
      </div>
      <div class="footer"><span>Sim Primary (TLS) · 2 of 3 enabled</span><span>1 paused · 3 failed</span><span class="footer-right">Consistent 812.4K / 24.8M notation · — for zero</span></div>
    </div>`,
  },
  {
    id: "M05",
    before: "clean-01-queue-real-download.png",
    title: "Trustworthy Queue — clear Completed vs Cancelled, job IDs, synced footer & Offline text",
    resolves: "F03, F05, F09, F12, F17",
    w: 1200, h: 675,
    html: `<div class="shell">
      <div class="topbar"><span class="brand">BinDiggity</span><div class="search"><span>Search files and senders</span><span class="kbd">Ctrl K</span></div><div class="top-right"><span class="hdr-pill" style="background:rgba(254,245,228,.16);color:#FFC46B;"><span class="dot-warn"></span>Offline · 2 of 3 enabled</span><span class="hdr-pill">Crawl idle</span></div></div>
      <div class="body-grid">
        <div class="rail">
          <div class="rail-item"><span>Home</span></div>
          <div class="rail-item"><span>Discover</span></div>
          <div class="rail-item"><span>Groups</span></div>
          <div class="rail-item active"><span>Queue</span></div>
          <div class="rail-item"><span>Downloads</span></div>
        </div>
        <div class="main">
          <div class="row-flex" style="justify-content:space-between;"><div class="h1">Queue</div><button class="btn">Pause queue</button></div>
          <div class="row-flex" style="gap:6px;">
            <span class="pill" style="border-color:var(--accent);font-weight:600;">All 5</span>
            <span class="pill">Paused 1</span><span class="pill">Failed 1</span><span class="pill">Completed 2</span><span class="pill">Cancelled 1</span>
          </div>
          <div class="card" style="padding:12px 14px;display:flex;flex-direction:column;gap:8px;">
            <div style="font-size:12px;font-weight:700;color:var(--muted);">Failed (1)</div>
            <div class="row-flex" style="justify-content:space-between;align-items:flex-start;">
              <div>
                <div style="font-weight:600;font-size:14.5px;">Download · Job #8</div>
                <div class="muted" style="font-size:12px;">~28.6 MB · Could not read this job’s details</div>
                <div style="margin-top:6px;padding:7px 10px;background:var(--danger-soft);color:var(--danger);border-radius:8px;font-size:12.5px;">⚠ Couldn’t load local downloads. Try again. <span style="margin-left:8px;text-decoration:underline;color:var(--text);">▸ Technical details</span></div>
              </div>
              <button class="btn">Retry</button>
            </div>
          </div>
          <div class="card" style="padding:12px 14px;display:flex;flex-direction:column;gap:10px;">
            <div class="row-flex" style="justify-content:space-between;"><span style="font-size:12px;font-weight:700;color:var(--muted);">Completed (2)</span><button class="btn" style="height:28px;">Clear completed</button></div>
            <div class="row-flex" style="justify-content:space-between;padding-bottom:8px;border-bottom:1px solid var(--border-soft);">
              <div>
                <div style="font-weight:600;font-size:14.5px;">alpine-spire-vertical-study-39.jpg</div>
                <div class="muted" style="font-size:12px;">field-collection · 15.8 KB · just now</div>
              </div>
              <div class="row-flex"><button class="btn">Open</button><button class="btn">Show in folder</button></div>
            </div>
            <div class="row-flex" style="justify-content:space-between;">
              <div>
                <div style="font-weight:600;font-size:14.5px;">Download · Job #12</div>
                <div class="muted" style="font-size:12px;">Finished · 4m ago</div>
              </div>
              <span class="muted">Completed</span>
            </div>
          </div>
          <div class="card" style="padding:12px 14px;display:flex;flex-direction:column;gap:8px;">
            <div style="font-size:12px;font-weight:700;color:var(--muted);">Cancelled (1)</div>
            <div class="row-flex" style="justify-content:space-between;">
              <div>
                <div style="font-weight:600;font-size:14.5px;">Download · Job #13</div>
                <div class="muted" style="font-size:12px;">Cancelled 5m ago · Separated from Completed</div>
              </div>
              <button class="btn">Download again</button>
            </div>
          </div>
        </div>
      </div>
      <div class="footer"><span>Offline · Sim Primary (TLS)</span><span>1 paused</span><span class="footer-right" style="color:var(--success);">✓ Downloaded alpine-spire-vertical-study-39.jpg</span></div>
    </div>`,
  },
];

async function run() {
  const args = process.argv.slice(2);
  let capturesDir = path.join(process.env.TEMP || "", "bindiggity-ui-review-2026-12-26", "captures");
  let outDir = path.join(process.cwd(), "ui-review-2026-12-26", "mockups");
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--captures") capturesDir = args[++i];
    if (args[i] === "--out-dir") outDir = args[++i];
  }
  fs.mkdirSync(outDir, { recursive: true });
  const tmpProfile = path.join(process.env.TEMP || "", "bindiggity-mockup-chrome");
  fs.mkdirSync(tmpProfile, { recursive: true });
  const pf = path.join(tmpProfile, "DevToolsActivePort");
  try { fs.rmSync(pf, { force: true }); } catch {}

  const proc = spawn(CHROME_PATH, [
    "--headless=new", "--disable-gpu-sandbox", "--no-sandbox", "--disable-dev-shm-usage",
    "--window-size=1200,675", "--remote-debugging-port=0", `--user-data-dir=${tmpProfile}`, "about:blank",
  ], { stdio: "ignore" });
  let ws;
  try {
    let wsUrl = "";
    for (let i = 0; i < 150; i++) {
      if (fs.existsSync(pf)) {
        const lines = fs.readFileSync(pf, "utf8").trim().split(/\r?\n/);
        if (lines.length >= 2) { wsUrl = `ws://127.0.0.1:${lines[0]}${lines[1]}`; break; }
      }
      await sleep(100);
    }
    ws = new WebSocket(wsUrl);
    await new Promise((r) => ws.addEventListener("open", r, { once: true }));
    let nid = 1;
    const pend = new Map();
    ws.addEventListener("message", (ev) => {
      const m = JSON.parse(ev.data);
      if (m.id && pend.has(m.id)) { pend.get(m.id)(m.result); pend.delete(m.id); }
    });
    const send = (method, params = {}, sid) => new Promise((res) => {
      const id = nid++; pend.set(id, res);
      ws.send(JSON.stringify({ id, method, params, ...(sid ? { sessionId: sid } : {}) }));
    });
    const { targetId } = await send("Target.createTarget", { url: "about:blank" });
    const { sessionId: sid } = await send("Target.attachToTarget", { targetId, flatten: true });
    await send("Page.enable", {}, sid);

    for (const m of MOCKUPS) {
      await send("Emulation.setDeviceMetricsOverride", { width: m.w, height: m.h, deviceScaleFactor: m.dpr || 1, mobile: false }, sid);
      const htmlPath = path.join(tmpProfile, `${m.id}.html`);
      fs.writeFileSync(htmlPath, `<!doctype html><html><head><meta charset="utf-8"><style>${BASE_CSS}</style></head><body>${m.html}</body></html>`);
      await send("Page.navigate", { url: `file:///${htmlPath.replace(/\\/g, "/")}` }, sid);
      await sleep(300);
      const { data } = await send("Page.captureScreenshot", { format: "png" }, sid);
      const afterPath = path.join(outDir, `${m.id}-after.png`);
      fs.writeFileSync(afterPath, Buffer.from(data, "base64"));
      console.log(`[mockup-after] ${m.id} -> ${afterPath}`);
    }
    fs.writeFileSync(path.join(tmpProfile, "manifest.json"), JSON.stringify(MOCKUPS.map(m => ({
      id: m.id, before: path.join(capturesDir, m.before), after: path.join(outDir, `${m.id}-after.png`),
      out: path.join(outDir, `${m.id}-before-after.png`), title: m.title, resolves: m.resolves,
    })), null, 2));
  } finally {
    try { ws?.close(); } catch {}
    try { spawn("taskkill", ["/F", "/T", "/PID", String(proc.pid)], { stdio: "ignore" }); } catch {}
  }
}

run().catch((e) => { console.error(e); process.exit(1); });
