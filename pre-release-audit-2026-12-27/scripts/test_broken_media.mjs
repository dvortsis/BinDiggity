#!/usr/bin/env node
/**
 * Part 5 — Live test of malformed/broken images, videos, and RAR5/ZIP archives
 * routed through the sandboxed media worker & archive inspector.
 */
import fs from "node:fs";
import path from "node:path";
import { execFileSync } from "node:child_process";
import { parseArgs } from "./lib.mjs";

const args = parseArgs(process.argv, {
  workerExe: "",
  scratch: "",
  out: "",
});

const tmp = path.join(args.scratch, "broken-media");
fs.mkdirSync(tmp, { recursive: true });

// Craft malformed inputs:
// 1. Truncated JPEG header
fs.writeFileSync(path.join(tmp, "bad.jpg"), Buffer.from([0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01]));
// 2. Truncated PNG
fs.writeFileSync(path.join(tmp, "bad.png"), Buffer.from([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D]));
// 3. Garbage bytes disguised as JPEG
fs.writeFileSync(path.join(tmp, "garbage.jpg"), Buffer.alloc(4096, 0xAA));
// 4. Crafted RAR5 with zero/tiny header size loop bait (F-050 regression check)
const rar5 = Buffer.concat([
  Buffer.from([0x52, 0x61, 0x72, 0x21, 0x1A, 0x07, 0x01, 0x00]), // RAR5 signature
  Buffer.from([0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00]), // CRC + zero/absurd vint
  Buffer.from([0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]), // absurd vint size
]);
fs.writeFileSync(path.join(tmp, "loop_bait.rar"), rar5);
// 5. Truncated ZIP bomb header
const zip = Buffer.from([0x50, 0x4B, 0x03, 0x04, 0x14, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00]);
fs.writeFileSync(path.join(tmp, "truncated.zip"), zip);

// Test bindiggity-media-worker self-test + check direct archive parser resistance via bindiggity-app.exe?
// Note: bindiggity-media-worker expects a broker protocol on stdin; check how it behaves on malformed stdin too.
const results = { ts: new Date().toISOString(), crafted_files: fs.readdirSync(tmp), worker_tests: {} };

for (const name of ["bad.jpg", "bad.png", "garbage.jpg", "loop_bait.rar", "truncated.zip"]) {
  const full = path.join(tmp, name);
  const t0 = performance.now();
  try {
    execFileSync(args.workerExe, [], {
      input: fs.readFileSync(full),
      timeout: 5000,
      stdio: ["pipe", "pipe", "pipe"],
    });
    results.worker_tests[name] = { exit: 0, timed_out: false, ms: Number((performance.now() - t0).toFixed(2)) };
  } catch (e) {
    results.worker_tests[name] = {
      exit: e.status ?? -1,
      timed_out: e.killed || e.code === "ETIMEDOUT",
      ms: Number((performance.now() - t0).toFixed(2)),
      stderr: (e.stderr ? e.stderr.toString("utf8") : "").slice(0, 200),
    };
  }
}

fs.writeFileSync(args.out, JSON.stringify(results, null, 2));
console.log("Saved", args.out);
