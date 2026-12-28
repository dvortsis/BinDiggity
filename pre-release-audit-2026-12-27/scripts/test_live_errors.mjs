#!/usr/bin/env node
/**
 * Part 2 — Live Error Triggering & Actual UI/API Text Verification on root-small.
 * Triggers real failure paths and captures the exact message returned/shown vs true cause.
 */
import fs from "node:fs";
import path from "node:path";
import { ApiClient, cloneRoot, launchApp, launchChrome, parseArgs, sleep, defaultQueryAst } from "./lib.mjs";

const args = parseArgs(process.argv, {
  appExe: "",
  staticDir: "",
  smallRoot: "",
  simReady: "",
  scratch: "",
  out: "",
});

const sim = JSON.parse(fs.readFileSync(args.simReady, "utf8"));
const workRoot = path.join(args.scratch, "roots", "work-live-errors");
await cloneRoot({ appExe: args.appExe, staticDir: args.staticDir, srcRoot: args.smallRoot, dstRoot: workRoot, port: 18770 });

const app = await launchApp({
  appExe: args.appExe,
  root: workRoot,
  port: 18771,
  staticDir: args.staticDir,
  extraEnv: { BINDIGGITY_CA_CERT_FILE: sim.ca_pem },
});
const out = { ts: new Date().toISOString(), errors: {} };

try {
  const api = new ApiClient(app.baseUrl);
  await api.bootstrap(app.nonce);

  // Grab a sample file ID & disable all providers
  const pRes = await api.req("GET", "/api/v1/providers");
  const provs = pRes.data?.providers ?? [];
  const sampleQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("photos", 5) });
  const sampleFid = String(sampleQ.data?.items?.[0]?.file_id ?? "1");

  // 1. Offline mode ON -> attempt crawl & download
  await api.req("POST", "/api/v1/automation/switches/offline_mode", { enabled: true, reason: "audit test" });
  const offDl = await api.req("POST", "/api/v1/downloads", { file_id: sampleFid });
  const offThumb = await api.req("GET", `/api/v1/media/${sampleFid}/thumbnail?edge=256`);
  out.errors.offline_mode_download = { status: offDl.status, data: offDl.data };
  out.errors.offline_mode_thumb = { status: offThumb.status, data: typeof offThumb.data === "object" && !(offThumb.data instanceof ArrayBuffer) ? offThumb.data : "<binary>" };
  await api.req("POST", "/api/v1/automation/switches/offline_mode", { enabled: false, reason: "audit test" });

  // 2. All providers disabled -> attempt crawl & download (tests failure_text.rs:101,104 bug!)
  for (const p of provs) {
    await api.req("PUT", `/api/v1/providers/${p.endpoint_id}`, {
      name: p.name, host: p.host, port: p.port, tls_mode: p.tls_mode,
      role: "disabled", max_connections: p.max_connections,
    });
  }
  const noProvDl = await api.req("POST", "/api/v1/downloads", { file_id: sampleFid });
  await sleep(1200);
  const dlJobs = await api.req("GET", "/api/v1/jobs");
  out.errors.no_provider_enabled_download = {
    enqueue_status: noProvDl.status,
    enqueue_data: noProvDl.data,
    job_errors: (dlJobs.data?.jobs ?? []).slice(0, 5).map((j) => ({ id: j.job_id, kind: j.kind, state: j.state, last_error: j.last_error })),
  };

  // Re-enable sim-primary with live port
  const primary = provs.find((p) => p.name === "sim-primary");
  if (primary) {
    await api.req("PUT", `/api/v1/providers/${primary.endpoint_id}`, {
      name: "sim-primary", host: "127.0.0.1", port: sim.primary_port, tls_mode: "implicit_tls",
      role: "primary", max_connections: 4, username: "audituser", password: "auditpass",
    });
  }

  // 3. Playback without codecs param & video transcode off
  const vidQ = await api.req("POST", "/api/v1/query", { ast: defaultQueryAst("videos", 5) });
  const vidId = vidQ.data?.items?.[0]?.file_id;
  if (vidId) {
    const pbNoCodecs = await api.req("GET", `/api/v1/playback/${vidId}`);
    const pbNoVp9 = await api.req("GET", `/api/v1/playback/${vidId}?codecs=avc1`);
    out.errors.playback_no_codecs = { status: pbNoCodecs.status, data: pbNoCodecs.data };
    out.errors.playback_no_vp9 = { status: pbNoVp9.status, data: pbNoVp9.data };
  }

  // 4. NZB mismatch group
  const mismatchNzb = `<?xml version="1.0" encoding="UTF-8"?>
<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">
  <file poster="a@test.invalid" date="1760000000" subject="&quot;x.jpg&quot; yEnc (1/1)">
    <groups><group>alt.binaries.test.videos</group></groups>
    <segments><segment bytes="100" number="1">mm-1@audit.test.invalid</segment></segments>
  </file>
</nzb>`;
  const mmRes = await api.req("POST", "/api/v1/nzb/import", { xml: mismatchNzb, group_name: "alt.binaries.test.photos" });
  out.errors.nzb_group_mismatch = { status: mmRes.status, data: mmRes.data };

  // 5. Invalid group name & nonexistent group
  const badGrp = await api.req("POST", "/api/v1/groups", { endpoint_id: String(primary?.endpoint_id ?? "1"), group_name: "bad group name!", followed: true });
  out.errors.invalid_group_name = { status: badGrp.status, data: badGrp.data };

  // 6. Invalid policy target / bad JSON
  const badPred = await api.req("POST", "/api/v1/policies", { axis: "hide", target_kind: "predicate", target_id: null, predicate_json: "{not-json", enabled: true });
  out.errors.bad_rule_json = { status: badPred.status, data: badPred.data };

  // 7. Invalid query semantic_version
  const badVer = await api.req("POST", "/api/v1/query", { ast: { ...defaultQueryAst("photos", 5), semantic_version: 99 } });
  out.errors.bad_query_version = { status: badVer.status, data: badVer.data };

  // 8. Missing file / invalid decimal ID
  const badId = await api.req("GET", "/api/v1/files/notanumber");
  const missingFile = await api.req("GET", "/api/v1/files/999999999");
  out.errors.invalid_file_id = { status: badId.status, data: badId.data };
  out.errors.missing_file_id = { status: missingFile.status, data: missingFile.data };

  // 9. Missing CSRF token on mutation
  const noCsrf = await fetch(`${app.baseUrl}/api/v1/automation/switches/offline_mode`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Origin: app.baseUrl, Cookie: api.cookie },
    body: JSON.stringify({ enabled: false }),
  });
  out.errors.missing_csrf = { status: noCsrf.status, data: await noCsrf.json().catch(() => null) };

  // 10. Nonexistent backup restore
  const badRestore = await api.req("POST", "/api/v1/backups/99999/restore");
  out.errors.missing_backup_restore = { status: badRestore.status, data: badRestore.data };

  // 11. Supplemental NZB on non-download / missing job
  const badSupp = await api.req("POST", "/api/v1/jobs/99999/supplemental-nzb", { xml: mismatchNzb });
  out.errors.bad_supplemental_nzb = { status: badSupp.status, data: badSupp.data };

  // 12. Invalid resource profile
  const badProf = await api.req("POST", "/api/v1/settings/profile", { profile: "nonexistent_profile" });
  out.errors.bad_resource_profile = { status: badProf.status, data: badProf.data };
} finally {
  await app.stop();
}

fs.writeFileSync(args.out, JSON.stringify(out, null, 2));
console.log("Saved", args.out);
