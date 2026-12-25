#!/usr/bin/env python3
"""Self-test for the github-docs skill: the example guide passes the strict gate and is in sync, each known-bad change
fails with its code, sync renumbers and fixes links, new scaffolds without overwriting, and discover reads the
example project. Run after any change to the scripts, templates or example.

  python3 scripts/test_docs.py
Prints one ok/FAIL line per case and `SELF-TEST: <passed>/<total> passed`; exits 1 on any failure."""
import json, os, re, shutil, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
EXAMPLE = os.path.join(ROOT, "assets", "example", "project")
PY = sys.executable
R = []


def ok(cond, label, detail=""):
    R.append(bool(cond))
    print(("ok   " if cond else "FAIL ") + label + ("" if cond or not detail else "\n     " + detail[-600:].replace("\n", "\n     ")))


def run(*args, env=None):
    run_env = dict(os.environ if env is None else env)
    run_env["PYTHONDONTWRITEBYTECODE"] = "1"
    r = subprocess.run([PY, "-B"] + [str(a) for a in args], capture_output=True, text=True, encoding="utf-8", env=run_env)
    return r.returncode, r.stdout + r.stderr


def codes(out, level="FAIL"):
    return set(re.findall(r"^%s \[([A-Z0-9_]+)\]" % level, out, re.M))


def lint(docs, *extra):
    return run(os.path.join(HERE, "lint_docs.py"), docs, *extra)


def copy_example(tmp, name):
    dst = os.path.join(tmp, name)
    shutil.copytree(EXAMPLE, dst)
    return dst, os.path.join(dst, "docs")


def edit(docs, page, old, new, count=1):
    p = os.path.join(docs, page)
    s = open(p, encoding="utf-8").read()
    if old not in s:
        raise AssertionError("mutation target missing in %s: %r" % (page, old))
    open(p, "w", encoding="utf-8", newline="\n").write(s.replace(old, new, count))


MUTATIONS = [  # (code, page, old, new)
    ("PLACEHOLDER", "03-set-up-beacon.md", "Open **Settings** > **Network**.", "WRITE: the network page. Open **Settings** > **Network**."),
    ("VOICE_PADDING", "01-before-you-start.md", "All three methods run the same Beacon.", "Don't worry, all three methods run the same Beacon."),
    ("COMMAND_WHERE", "05-troubleshooting.md", "   In the Unraid terminal, paste:\n", "   Then:\n"),
    ("CODE_LANG", "05-troubleshooting.md", "```bash", "```"),
    ("CHOICE_RECOMMENDED", "01-before-you-start.md", "**Unraid app catalog (recommended)**", "**Unraid app catalog**"),
    ("SETTING_RECOMMENDED", "02-install-beacon.md", "**Recommended:** `6990`, protocol UDP.\n", ""),
    ("UNSAFE_ALTERNATIVE", "02-install-beacon.md", "> Don't check **Public networks**. Anyone on a café or airport network could reach Beacon. Keep it on **Private networks** only.",
     "> Don't check **Public networks**. Anyone on a café or airport network could reach Beacon."),
    ("OBJECTIVES", "03-set-up-beacon.md", "> [!NOTE]\n> **What you will learn**", "> [!NOTE]\n> **Before this chapter**"),
    ("OBJECTIVE_VERB", "01-before-you-start.md", "> - Choose the install method that fits the device you have.", "> - Understand the install methods."),
    ("TAKEAWAYS", "04-keep-beacon-safe.md", "> **Key takeaways**", "> **Summary**"),
    ("ANSWERS", "appendix-a-answers.md", "2. Off. Add a port forward by hand only when Chapter 5 says you need one.\n", ""),
    ("LINK_BROKEN", "03-set-up-beacon.md", "Unraid shows it at the top left", "[Unraid](02-install-beacon.md#no-such-heading) shows it at the top left"),
    ("SECRET_LITERAL", "05-troubleshooting.md", "docker logs beacon --tail 50", "BEACON_API_KEY=9f8e7d6c5b4a39281706f5e4 docker logs beacon --tail 50"),
    ("SECURITY_CHAPTER", "04-keep-beacon-safe.md", "# Chapter 4: Keep Beacon safe", "# Chapter 4: Remote access"),
    ("TROUBLESHOOTING", "05-troubleshooting.md", "| Problem | Likely cause | Fix |", "| Problem | Cause | Fix |"),
    ("ALERT_KIND", "02-install-beacon.md", "> [!CAUTION]", "> [!DANGER]"),
    ("PROCEDURE_RESULT", "04-keep-beacon-safe.md", "   **Result:** The old key stops working right away.", "   The old key stops working right away."),
    ("NUMBERING", "02-install-beacon.md", "## 2.1 Install on Unraid", "## 2.7 Install on Unraid"),
    ("SYNC_STALE", "revisions.md", "[← Glossary](glossary.md)", "[Back](glossary.md)"),
    ("TASK_FINDER", "README.md", "| If you want to | Go to |", "| Task | Where |"),
    ("IMG_MISSING", "01-before-you-start.md", "Beacon uses two folders:", "![Beacon shows its two folders here](images/missing.png)\n\nBeacon uses two folders:"),
    ("IMG_ALT", "01-before-you-start.md", "Beacon uses two folders:", "![Folders](images/missing.png)\n\nBeacon uses two folders:"),
    ("FIGURE_CAPTION", "02-install-beacon.md", "*Figure 2.1: Unraid template with the ports and mapped folders filled in. Illustration, not a live screenshot.*\n", ""),
    ("FIGURE_SOURCE", "02-install-beacon.md", "images/unraid-template-illustration.svg", "images/stock-template.svg"),
    ("ILLUSTRATION_LABEL", "02-install-beacon.md", "*Figure 2.1: Unraid template with the ports and mapped folders filled in. Illustration, not a live screenshot.*",
     "*Figure 2.1: Unraid template with the ports and mapped folders filled in.*"),
    ("GLOSSARY_ORDER", "glossary.md", "## Container", "## Zone"),
    ("H1_ONE", "revisions.md", "| Version | Date | Change |", "# Second title\n\n| Version | Date | Change |"),
]
WARN_MUTATIONS = [
    ("BACKGROUND_LONG", "01-before-you-start.md", "All three methods run the same Beacon.",
     "All three methods run the same Beacon. " + " ".join(["Each method installs the same program with the same settings page."] * 8)),
    ("SENTENCE_LONG", "01-before-you-start.md", "All three methods run the same Beacon.",
     "All three methods run the same Beacon on every device you can think of, from the smallest home server up to the largest office machine in the building."),
    ("GLOSSARY_LINK", "02-install-beacon.md", "the [container](glossary.md#container) side stays", "the container side stays"),
    ("READING_PATHS", "README.md", "**Reading paths.** First-time installers read Chapters 1 to 4 in order. Returning readers use the table above to jump to a setting, backup or fix.\n", ""),
]


def main():
    tmp = tempfile.mkdtemp(prefix="ghdocs_")
    os.environ["BRAND_PROJECT"] = tmp
    try:
        # 1. the synthetic example (has Blocker column in SHOTLIST.md so passes --strict cleanly)
        rc, out = lint(os.path.join(EXAMPLE, "docs"), "--strict")
        ok(rc == 0 and "0 failed, 0 warnings" in out,
           "example guide passes the strict gate with Blocker reasons in SHOTLIST.md", out)
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "sync", os.path.join(EXAMPLE, "docs"), "--check")
        ok(rc == 0 and "up to date" in out, "example guide is in sync (numbering, contents, navigation, index)", out)
        # 2. every known-bad change fails with its code
        for k, (code, page, old, new) in enumerate(MUTATIONS):
            _proj, docs = copy_example(tmp, "m%02d" % k)
            edit(docs, page, old, new)
            rc, out = lint(docs)
            ok(rc == 1 and code in codes(out), "%s fails (%s)" % (code, page), out)
        for k, (code, page, old, new) in enumerate(WARN_MUTATIONS):
            _proj, docs = copy_example(tmp, "w%02d" % k)
            edit(docs, page, old, new)
            rc, out = lint(docs)
            ok(code in codes(out, "WARN") and code not in codes(out), "%s warns, doesn't fail (%s)" % (code, page), out)
            rc, out = lint(docs, "--strict")
            ok(rc == 1, "%s fails under --strict" % code, out)
        # 3. sync renumbers and fixes links (and figure captions)
        _proj, docs = copy_example(tmp, "sync")
        edit(docs, "02-install-beacon.md", "## 2.1 Install on Unraid", "## Pick a method\n\nStart with the method from Chapter 1.\n\n## 2.1 Install on Unraid")
        edit(docs, "02-install-beacon.md", "*Figure 2.1: Unraid template", "*Figure 9.9: Unraid template")
        edit(docs, "03-set-up-beacon.md", "Unraid shows it at the top left", "See [the template fields](02-install-beacon.md#22-template-fields). Unraid shows it at the top left")
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "sync", docs)
        ch3 = open(os.path.join(docs, "03-set-up-beacon.md"), encoding="utf-8").read()
        ch2 = open(os.path.join(docs, "02-install-beacon.md"), encoding="utf-8").read()
        ok("## 2.1 Pick a method" in ch2 and "## 2.3 Template fields" in ch2 and "02-install-beacon.md#23-template-fields" in ch3
           and "*Figure 2.1: Unraid template" in ch2,
           "sync renumbers sections, figure captions and links to the renumbered heading", out)
        rc, out = lint(docs)
        ok(rc == 0, "the renumbered guide passes the gate", out)
        home = open(os.path.join(docs, "README.md"), encoding="utf-8").read()
        ok("[2.1 Pick a method](02-install-beacon.md#21-pick-a-method)" in home, "sync rewrites the contents", home[:400])
        # 3b. FIGURE_NONE gate (warns when only unblocked SHOTLIST.md exists, fails when neither figures nor SHOTLIST.md exist)
        _proj, fdocs = copy_example(tmp, "fignone")
        open(os.path.join(fdocs, "images", "SHOTLIST.md"), "w", encoding="utf-8", newline="\n").write(
            "# Shot list\n\n| Figure | File | Page | Screen | Redact | Blocker | Status |\n|---|---|---|---|---|---|---|\n"
            "| Figure 2.1 | `images/unraid.png` | Ch 2 | Template | keys | none | Pending |\n"
        )
        for pg in ("02-install-beacon.md", "03-set-up-beacon.md"):
            p = os.path.join(fdocs, pg)
            body = re.sub(r"\n!\[[^\]]+\]\(images/[^)]+\)\n\*Figure [^\n]+\*\n", "\n", open(p, encoding="utf-8").read())
            open(p, "w", encoding="utf-8", newline="\n").write(body)
        rc, out = lint(fdocs)
        ok(rc == 0 and "FIGURE_NONE" in codes(out, "WARN"), "FIGURE_NONE warns when procedures quote UI labels and only SHOTLIST.md is present", out)
        rc_s, out_s = lint(fdocs, "--strict")
        ok(rc_s == 1 and "FIGURE_NONE" in codes(out_s, "WARN"), "FIGURE_NONE warning fails under --strict", out_s)
        os.remove(os.path.join(fdocs, "images", "SHOTLIST.md"))
        edit(fdocs, "README.md", " see [the shot list](images/SHOTLIST.md) for the live captures that replace them.", "")
        rc, out = lint(fdocs)
        ok(rc == 1 and "FIGURE_NONE" in codes(out), "FIGURE_NONE fails when procedures quote UI labels and neither figures nor SHOTLIST.md exist", out)
        # 4. new scaffolds, adds the logo and SHOTLIST.md, never overwrites; figure builds a stamped SVG illustration
        proj = os.path.join(tmp, "newproj"); os.makedirs(os.path.join(proj, "public"))
        open(os.path.join(proj, "package.json"), "w").write('{"name": "harbor-notes"}')
        open(os.path.join(proj, "public", "logo.svg"), "w").write('<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><rect width="200" height="60" fill="#0B7A75"/></svg>')
        env = dict(os.environ, BRAND_PROJECT=proj)
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "new", os.path.join(proj, "docs"), "--title", "Harbor Notes setup guide", "--app", "Harbor Notes",
                      "--chapters", "Before you start;Install Harbor Notes;Keep Harbor Notes safe;Troubleshooting", "--project", proj, env=env)
        names = sorted(os.listdir(os.path.join(proj, "docs"))) if os.path.isdir(os.path.join(proj, "docs")) else []
        want = ["01-before-you-start.md", "02-install-harbor-notes.md", "03-keep-harbor-notes-safe.md", "04-troubleshooting.md", "README.md",
                "appendix-a-answers.md", "appendix-b-settings-reference.md", "glossary.md", "images", "index.md", "revisions.md"]
        ok(rc == 0 and names == want, "new writes the home page, 4 chapters, appendices, glossary, revisions and index", out + str(names))
        home = open(os.path.join(proj, "docs", "README.md"), encoding="utf-8").read() if names else ""
        ok('<img src="../public/logo.svg" alt="Harbor Notes logo"' in home and os.path.isfile(os.path.join(proj, "docs", "images", "SHOTLIST.md")),
           "new puts the project logo on the home page and scaffolds images/SHOTLIST.md", home[:300])
        fig_out = os.path.join(proj, "docs", "images", "settings-illustration.svg")
        rc_f, out_f = run(os.path.join(HERE, "docs_tool.py"), "figure", fig_out, "--title", "Harbor Notes — Settings", "--source", "package.json:1",
                          "--field", "Port=8080|Recommended", "--action", "Save", "--project", proj, env=env)
        svg_body = open(fig_out, encoding="utf-8").read() if os.path.isfile(fig_out) else ""
        ok(rc_f == 0 and "Illustration, not a live screenshot" in svg_body and "Source: package.json:1" in svg_body,
           "docs_tool.py figure writes a stamped, source-gated SVG illustration", out_f)
        rc, out = lint(os.path.join(proj, "docs"))
        ok(rc == 1 and "PLACEHOLDER" in codes(out) and "Traceback" not in out, "a fresh scaffold fails PLACEHOLDER until written", out)
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "new", os.path.join(proj, "docs"), "--title", "X", "--app", "X", "--chapters", "A;B", env=env)
        ok(rc != 0 and "never overwrites" in out, "new refuses to overwrite an existing guide", out)
        # 5. discover reads the example project
        jf = os.path.join(tmp, "facts.json")
        rc, out = run(os.path.join(HERE, "discover.py"), "--project", EXAMPLE, "--json", jf)
        facts = json.load(open(jf, encoding="utf-8")) if os.path.isfile(jf) else {"facts": [], "concepts": []}
        kinds = {}
        for f in facts["facts"]:
            kinds.setdefault(f["kind"], []).append(f)
        ok(len(kinds.get("port", [])) >= 4 and any("6990/udp" in f["value"] for f in kinds["port"]), "discover: Unraid and compose ports with protocol", out)
        ok(any(f["source"].startswith("unraid/beacon.xml:") for f in kinds.get("path", [])), "discover: template paths cite file:line", str(kinds.get("path")))
        ok(all(f["value"].endswith("<masked>") for f in kinds.get("secret", [])) and len(kinds.get("secret", [])) == 2, "discover: secrets are masked, never printed", str(kinds.get("secret")))
        ok(any("profile private" in f["value"] for f in kinds.get("firewall", [])) and kinds.get("service"), "discover: installer firewall rules and service", out)
        ids = set(re.findall(r"`([a-z0-9-]+)`$", open(os.path.join(ROOT, "references", "concepts.md"), encoding="utf-8").read(), re.M))
        src = open(os.path.join(HERE, "discover.py"), encoding="utf-8").read()
        used = set(re.findall(r"\"([a-z]+(?:-[a-z]+)*)\"", "\n".join(re.findall(r"(?:concepts=|concept_for = |F\.concepts\.update\(|\[)\[?([^\]\n]*)", src))))
        used &= {u for u in used if "-" in u or u in ("appdata", "dht", "upnp", "vpn", "firewall", "services", "smartscreen", "uac", "updates", "backups", "defender")}
        ok(set(facts["concepts"]) <= ids and used <= ids, "every concept id discover emits has an entry in references/concepts.md", str(sorted((set(facts["concepts"]) | used) - ids)))
        # 6. multi-profile: simple, standard, comprehensive + SCREENSHOT_PREFER + discover complexity
        sp_proj = os.path.join(tmp, "simpleproj"); os.makedirs(sp_proj)
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "new", sp_proj, "--profile", "simple", "--app", "TinyCLI", env=env)
        ok(rc == 0 and os.path.isfile(os.path.join(sp_proj, "README.md")) and not os.path.exists(os.path.join(sp_proj, "01-before-you-start.md")),
           "simple profile scaffolds README.md only", out)
        # Replace WRITE: markers with valid minimal README
        simple_md = """# TinyCLI

Convert CSV files to clean JSON lines from your terminal.

## Quick start

In PowerShell or bash, install and run:

```bash
pip install tinycli
tinycli input.csv --out output.jsonl
```

Replace `input.csv` with your source file and `output.jsonl` with the output path.

## Troubleshooting

| Problem | Likely cause | Fix |
|---|---|---|
| Command not found | Scripts folder not on PATH | Run `python -m tinycli input.csv` in your terminal |
"""
        open(os.path.join(sp_proj, "README.md"), "w", encoding="utf-8", newline="\n").write(simple_md)
        rc, out = lint(os.path.join(sp_proj, "README.md"), "--profile", "simple", "--strict")
        ok(rc == 0 and "0 failed, 0 warnings" in out, "simple README passes strict lint without docs/ chapters or glossary", out)

        st_proj = os.path.join(tmp, "stdproj"); st_docs = os.path.join(st_proj, "docs")
        os.makedirs(st_docs)
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "new", st_docs, "--profile", "standard", "--app", "NoteWeb",
                      "--topics", "Installation;Configuration;Security;Troubleshooting", "--project", st_proj, env=env)
        st_names = sorted(os.listdir(st_docs)) if os.path.isdir(st_docs) else []
        ok(rc == 0 and st_names == ["configuration.md", "images", "installation.md", "security.md", "troubleshooting.md"],
           "standard profile scaffolds focused topic pages only (no glossary/index/revisions/Chapter-N)", out + str(st_names))
        for fn, title, body in (
            ("installation.md", "Installation", "Install NoteWeb on a local server.\n\n## Run locally\n\nIn a bash terminal, paste:\n\n```bash\ndocker compose up -d\n```\n"),
            ("configuration.md", "Configuration", "Configure NoteWeb ports and folders.\n\n## Settings\n\n### Web UI port\n\n**Recommended:** `8080`. Change only if another app uses it.\n"),
            ("security.md", "Security", "Keep NoteWeb off the public internet.\n\n> [!WARNING]\n> Don't forward the web UI port on your router. Use a VPN instead.\n"),
            ("troubleshooting.md", "Troubleshooting", "Fix common NoteWeb issues.\n\n## Common problems\n\n| Problem | Likely cause | Fix |\n|---|---|---|\n| Page fails to load | Container stopped | Run `docker compose up -d` in bash |\n"),
        ):
            open(os.path.join(st_docs, fn), "w", encoding="utf-8", newline="\n").write("# %s\n\n%s\n<!-- nav:start -->\n<!-- nav:end -->\n" % (title, body))
        open(os.path.join(st_proj, "README.md"), "w", encoding="utf-8", newline="\n").write("# NoteWeb\n\nSee [docs](docs/installation.md).\n")
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "sync", st_docs)
        rc2, out2 = lint(st_docs, "--strict")
        ok(rc == 0 and rc2 == 0 and "0 failed, 0 warnings" in out2, "standard docs sync and pass auto-detected strict lint", out + out2)

        cp_proj = os.path.join(tmp, "compproj"); cp_docs = os.path.join(cp_proj, "docs")
        os.makedirs(cp_docs)
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "new", cp_docs, "--profile", "comprehensive", "--app", "GridHub",
                      "--topics", "Architecture;Installation;Security;Troubleshooting", "--project", cp_proj, env=env)
        ok(rc == 0 and os.path.isfile(os.path.join(cp_docs, "README.md")) and not os.path.exists(os.path.join(cp_docs, "glossary.md")),
           "comprehensive profile scaffolds docs/README.md hub + topics without textbook appendices", out)
        # Complete comprehensive hub + topics and check lint + SECURITY_TOPIC failure
        open(os.path.join(cp_docs, "README.md"), "w", encoding="utf-8", newline="\n").write(
            "# GridHub documentation\n\nRun and maintain GridHub safely.\n\n"
            "## Where to find each task\n\n| If you want to | Go to |\n|---|---|\n"
            "| Review system architecture | [Architecture](architecture.md) |\n"
            "| Install GridHub | [Installation](installation.md) |\n"
            "| Secure GridHub | [Security](security.md) |\n\n"
            "## Contents\n\n<!-- contents:start -->\n<!-- contents:end -->\n\n"
            "## Prerequisites\n\n- Docker Engine 24 or later.\n\n"
            "## About these docs\n\nCovers GridHub 1.0. Facts come from `compose.yaml`.\n\n<!-- nav:start -->\n<!-- nav:end -->\n"
        )
        for fn, title, body in (
            ("architecture.md", "Architecture", "Overview of GridHub services.\n\n## Services\n\nGridHub runs a web server and worker.\n"),
            ("installation.md", "Installation", "Install GridHub with Docker Compose.\n\n## Start services\n\nIn a bash terminal, paste:\n\n```bash\ndocker compose up -d\n```\n"),
            ("security.md", "Security", "Keep GridHub secure on your network.\n\n> [!WARNING]\n> Don't expose port `8080` publicly. Use a VPN instead.\n"),
            ("troubleshooting.md", "Troubleshooting", "Fix common GridHub issues.\n\n## Common problems\n\n| Problem | Likely cause | Fix |\n|---|---|---|\n| Worker idle | Queue offline | Restart the queue service with Docker Compose |\n"),
        ):
            open(os.path.join(cp_docs, fn), "w", encoding="utf-8", newline="\n").write("# %s\n\n%s\n<!-- nav:start -->\n<!-- nav:end -->\n" % (title, body))
        open(os.path.join(cp_proj, "README.md"), "w", encoding="utf-8", newline="\n").write("# GridHub\n\nSee [docs](docs/README.md).\n")
        run(os.path.join(HERE, "docs_tool.py"), "sync", cp_docs)
        rc, out = lint(cp_docs, "--strict")
        ok(rc == 0 and "0 failed, 0 warnings" in out, "comprehensive docs sync and pass auto-detected strict lint", out)
        # Missing security topic fails SECURITY_TOPIC
        edit(cp_docs, "security.md", "# Security", "# Network notes")
        os.rename(os.path.join(cp_docs, "security.md"), os.path.join(cp_docs, "network.md"))
        edit(cp_docs, "README.md", "security.md", "network.md")
        run(os.path.join(HERE, "docs_tool.py"), "sync", cp_docs)
        rc, out = lint(cp_docs, "--profile", "comprehensive")
        ok(rc == 1 and "SECURITY_TOPIC" in codes(out), "SECURITY_TOPIC fails comprehensive docs without a security topic", out)

        # SCREENSHOT_PREFER warns on SVG-only UI-heavy docs (without Blocker), clears when a real raster screenshot is included
        _sp_ex, sp_ex_docs = copy_example(tmp, "sspref")
        open(os.path.join(sp_ex_docs, "images", "SHOTLIST.md"), "w", encoding="utf-8", newline="\n").write(
            "# Shot list\n\n| Figure | File | Page | Screen | Redact | Blocker | Status |\n|---|---|---|---|---|---|---|\n"
            "| Figure 2.1 | `images/unraid.png` | Ch 2 | Template | keys | none | Pending |\n"
        )
        rc, out = lint(sp_ex_docs)
        ok(rc == 0 and "SCREENSHOT_PREFER" in codes(out, "WARN"), "SCREENSHOT_PREFER warns when UI-heavy docs use SVG illustrations only", out)
        open(os.path.join(sp_ex_docs, "images", "unraid-template.png"), "wb").write(b"\x89PNG\r\n\x1a\n")
        edit(sp_ex_docs, "02-install-beacon.md",
             "![Unraid container template showing Beacon ports and folder paths](images/unraid-template-illustration.svg)\n*Figure 2.1: Unraid template with the ports and mapped folders filled in. Illustration, not a live screenshot.*",
             "![Unraid container template showing Beacon ports and folder paths](images/unraid-template.png)\n*Figure 2.1: Unraid template with the ports and mapped folders filled in.*")
        rc, out = lint(sp_ex_docs)
        ok(rc == 0 and "SCREENSHOT_PREFER" not in codes(out, "WARN"), "SCREENSHOT_PREFER clears when a real raster screenshot is used", out)

        # discover.py complexity detection across simple / standard / comprehensive + existing screenshots
        tiny = os.path.join(tmp, "disc_simple"); os.makedirs(tiny)
        open(os.path.join(tiny, "cli.py"), "w").write("print('hi')\n")
        jf_s = os.path.join(tmp, "simple.json")
        run(os.path.join(HERE, "discover.py"), "--project", tiny, "--json", jf_s)
        ds = json.load(open(jf_s, encoding="utf-8"))
        ok(ds["complexity"] == "simple", "discover classifies tiny CLI project as simple", str(ds.get("complexity")))

        web_one = os.path.join(tmp, "disc_react_one"); os.makedirs(web_one)
        open(os.path.join(web_one, "package.json"), "w").write('{"name":"mini","dependencies":{"react":"19.0.0"}}')
        open(os.path.join(web_one, "app.tsx"), "w").write("export default function App(){return null}\n")
        jf_wo = os.path.join(tmp, "react_one.json")
        run(os.path.join(HERE, "discover.py"), "--project", web_one, "--json", jf_wo)
        ok(json.load(open(jf_wo, encoding="utf-8"))["complexity"] == "simple", "R1-13: single-file React app can classify as simple")

        web = os.path.join(tmp, "disc_std"); os.makedirs(os.path.join(web, "docs", "images")); os.makedirs(os.path.join(web, "src"))
        open(os.path.join(web, "package.json"), "w").write('{"name":"demo","dependencies":{"react":"19.0.0"},"devDependencies":{"playwright":"1.50.0"},"scripts":{"dev":"vite"}}')
        for fn in ("App.tsx", "Settings.tsx", "main.tsx"):
            open(os.path.join(web, "src", fn), "w").write("export {}\n")
        open(os.path.join(web, "docs", "images", "home.png"), "wb").write(b"\x89PNG\r\n\x1a\n")
        jf_w = os.path.join(tmp, "std.json")
        run(os.path.join(HERE, "discover.py"), "--project", web, "--json", jf_w)
        dw = json.load(open(jf_w, encoding="utf-8"))
        ok(dw["complexity"] == "standard" and "docs/images/home.png" in dw["existing_screenshots"]
           and any("playwright" in h for h in dw["capture_hints"]),
           "discover classifies React app as standard and detects existing screenshots and Playwright hints", str(dw))

        # R1-01..R1-36 regression tests
        # R1-01: numbered topic file in standard stays unnumbered under sync --profile standard
        num_docs = os.path.join(tmp, "r1_01"); os.makedirs(num_docs)
        open(os.path.join(num_docs, "01-getting-started.md"), "w", encoding="utf-8", newline="\n").write("# Getting started\n\nInstall and run the app.\n")
        open(os.path.join(num_docs, "02-config.md"), "w", encoding="utf-8", newline="\n").write("# Configuration\n\nSet app options.\n")
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "sync", num_docs, "--profile", "standard")
        gs_body = open(os.path.join(num_docs, "01-getting-started.md"), encoding="utf-8").read()
        rc2, out2 = lint(num_docs, "--profile", "standard", "--strict")
        ok(rc == 0 and "# Getting started" in gs_body and "Chapter 1:" not in gs_body and rc2 == 0,
           "R1-01: numbered topic files stay unnumbered in sync --profile standard and pass strict lint", out + out2 + gs_body)

        # R1-02: TEXTBOOK_LEAK fails in standard when Chapter 1: / objectives / glossary.md appear
        leak_docs = os.path.join(tmp, "r1_02"); os.makedirs(leak_docs)
        open(os.path.join(leak_docs, "setup.md"), "w", encoding="utf-8", newline="\n").write("# Chapter 1: Setup\n\n> [!NOTE]\n> **What you will learn**\n> - Run it.\n> - Check it.\n")
        open(os.path.join(leak_docs, "glossary.md"), "w", encoding="utf-8", newline="\n").write("# Glossary\n\n## App\nAn app.\n")
        rc, out = lint(leak_docs, "--profile", "standard")
        ok(rc == 1 and "TEXTBOOK_LEAK" in codes(out), "R1-02: TEXTBOOK_LEAK fails textbook markers/files in standard profile", out)

        # R1-03: README without Contents heading gets [Docs home](README.md), not broken #contents
        noc_docs = os.path.join(tmp, "r1_03"); os.makedirs(noc_docs)
        open(os.path.join(noc_docs, "README.md"), "w", encoding="utf-8", newline="\n").write("# App docs\n\nOverview.\n")
        open(os.path.join(noc_docs, "setup.md"), "w", encoding="utf-8", newline="\n").write("# Setup\n\nInstall the app.\n")
        run(os.path.join(HERE, "docs_tool.py"), "sync", noc_docs, "--profile", "standard")
        su_body = open(os.path.join(noc_docs, "setup.md"), encoding="utf-8").read()
        rc, out = lint(noc_docs, "--profile", "standard", "--strict")
        ok("[Docs home](README.md)" in su_body and "#contents" not in su_body and rc == 0,
           "R1-03: sync links to README.md (not broken #contents) when Contents heading is absent", su_body + out)

        # R1-04: underscore preserved in heading anchors (LOG_LEVEL -> #log_level)
        us_docs = os.path.join(tmp, "r1_04"); os.makedirs(us_docs)
        open(os.path.join(us_docs, "README.md"), "w", encoding="utf-8", newline="\n").write("# Config\n\nSee [LOG_LEVEL](#log_level).\n\n## `LOG_LEVEL`\n\nSets log verbosity.\n")
        rc, out = lint(os.path.join(us_docs, "README.md"), "--profile", "simple", "--strict")
        ok(rc == 0, "R1-04: heading anchor preserves underscores for LOG_LEVEL", out)

        # R1-05: discover masks URL credentials and multi-pair Dockerfile ENV
        sec_proj = os.path.join(tmp, "r1_05"); os.makedirs(sec_proj)
        open(os.path.join(sec_proj, ".env.example"), "w", encoding="utf-8", newline="\n").write(
            "DATABASE_URL=postgres://admin:hunter2@db:5432/app\nREDIS_URL=redis://:s3cret@cache:6379/0\n"
        )
        open(os.path.join(sec_proj, "Dockerfile"), "w", encoding="utf-8", newline="\n").write(
            "FROM python:3.12\nENV NODE_ENV=production API_TOKEN=abc123secretvalue\n"
        )
        jf_sec = os.path.join(tmp, "r1_05.json")
        run(os.path.join(HERE, "discover.py"), "--project", sec_proj, "--json", jf_sec)
        raw_jf = open(jf_sec, encoding="utf-8").read()
        ok("hunter2" not in raw_jf and "s3cret" not in raw_jf and "abc123secretvalue" not in raw_jf and "<masked>" in raw_jf,
           "R1-05: discover masks URL credentials and multi-pair Dockerfile ENV secrets", raw_jf)

        # R1-08/R1-09: Blocker column in SHOTLIST.md clears SCREENSHOT_PREFER; --ui warns SCREENSHOT_COUNT
        _blk_ex, blk_docs = copy_example(tmp, "r1_09")
        open(os.path.join(blk_docs, "images", "SHOTLIST.md"), "w", encoding="utf-8", newline="\n").write(
            "# Screenshot shot list\n\n| Figure | File | Page | Screen to capture | Redact | Blocker | Status |\n|---|---|---|---|---|---|---|\n"
            "| Figure 2.1 | `images/unraid.png` | Ch 2 | Unraid template | keys | Requires Unraid NAS hardware | Pending |\n"
        )
        rc, out = lint(blk_docs, "--strict")
        ok(rc == 0 and "0 warnings" in out, "R1-09: non-empty Blocker column in SHOTLIST.md clears SCREENSHOT_PREFER under --strict", out)

        ui_cnt_proj = os.path.join(tmp, "r1_08"); os.makedirs(os.path.join(ui_cnt_proj, "docs", "images"))
        open(os.path.join(ui_cnt_proj, "docs", "images", "one.png"), "wb").write(b"\x89PNG\r\n\x1a\n")
        open(os.path.join(ui_cnt_proj, "docs", "overview.md"), "w", encoding="utf-8", newline="\n").write(
            "# Overview\n\n![Main dashboard screen showing active jobs](images/one.png)\n"
        )
        rc, out = lint(os.path.join(ui_cnt_proj, "docs"), "--profile", "standard", "--ui")
        ok(rc == 0 and "SCREENSHOT_COUNT" in codes(out, "WARN"), "R1-08: --ui warns SCREENSHOT_COUNT below standard tier target (3)", out)

        # R1-12/R1-14/R1-35: table secret scan, env lookup exemption, badge exempt, HTML H1, stock-levels.png, TODO in code
        edge_proj = os.path.join(tmp, "r1_12"); os.makedirs(edge_proj)
        open(os.path.join(edge_proj, "LICENSE"), "w", encoding="utf-8", newline="\n").write("MIT\n")
        open(os.path.join(edge_proj, "stock-levels.png"), "wb").write(b"\x89PNG\r\n\x1a\n")
        open(os.path.join(edge_proj, "README.md"), "w", encoding="utf-8", newline="\n").write(
            "<h1>EdgeApp</h1>\n\n![CI](https://img.shields.io/badge/build-passing-green)\n\n"
            "Track inventory levels. See [License](/LICENSE).\n\n"
            "![Current warehouse stock levels overview table](stock-levels.png)\n\n"
            "From the repository root, run:\n\n```bash\n# TODO: add flag\nexport API_KEY=process.env.MY_KEY\n```\n"
        )
        rc, out = lint(os.path.join(edge_proj, "README.md"), "--profile", "simple", "--strict")
        ok(rc == 0, "R1-12/R1-14/R1-35: badge, HTML H1, /LICENSE, stock-levels.png, TODO in code, env lookup, repo-root command pass", out)

        sec_md = os.path.join(tmp, "r1_12_sec.md")
        open(sec_md, "w", encoding="utf-8", newline="\n").write(
            "# Sec\n\n| Key | Value |\n|---|---|\n| Token | `github_pat_1234567890abcdefghijklmnop` |\n"
        )
        rc, out = lint(sec_md, "--profile", "simple")
        ok(rc == 1 and "SECRET_LITERAL" in codes(out), "R1-12: SECRET_LITERAL catches github_pat_ inside table rows", out)

        # R1-16: SUBDIR_UNPROCESSED warns
        sub_docs = os.path.join(tmp, "r1_16"); os.makedirs(os.path.join(sub_docs, "guides"))
        open(os.path.join(sub_docs, "setup.md"), "w", encoding="utf-8", newline="\n").write("# Setup\n\nRun setup.\n")
        open(os.path.join(sub_docs, "guides", "extra.md"), "w", encoding="utf-8", newline="\n").write("# Extra\n\nExtra guide.\n")
        rc, out = lint(sub_docs, "--profile", "standard")
        ok("SUBDIR_UNPROCESSED" in codes(out, "WARN"), "R1-16: SUBDIR_UNPROCESSED warns on nested markdown files", out)

        # R1-36: docs_tool.py figure rejects nonexistent --source
        bad_fig = os.path.join(tmp, "bad-illustration.svg")
        rc, out = run(os.path.join(HERE, "docs_tool.py"), "figure", bad_fig, "--title", "Missing",
                      "--source", "does-not-exist.xml:1", "--field", "A=1|B", "--project", proj, env=env)
        ok(rc != 0 and "not found" in out, "R1-36: docs_tool.py figure rejects missing --source file", out)

        # Round 2 regression tests: shared secret detector, plain index.md, topic ordering, mixed SHOTLIST, Windows --source
        sys.path.insert(0, HERE)
        import mdlib as _M
        must_flag = [
            "DATABASE_URL=postgres://admin:hunter2@db:5432/app",
            "DATABASE_URL=postgres://admin:p@ss/word@db:5432/app",
            "MYSQL_PWD=hunter2",
            "SA_PWD: Hunter2secret",
            "REDIS_AUTH=hunter2xyz",
            "DB_PASS=Hunter2secret",
            "ADMIN_PASSWORD: StrongP@ssw0rd1",
            "ADMIN_PASSWORD=Internal2024!",
            "ADMIN_PASSWORD=strawberry99",
            "DB_CONN=Server=db;Password=StrongP@ssw0rd1",
            'Environment="DB_PASSWORD=Hunter2secret"',
            "--env=PASSWORD=Hunter2secret",
            "https://example.com/api?token=AbCdEf1234567890",
            "GOOGLE_REFRESH_TOKEN=AbCdEf1234567890",
            "APP_MSSQL_PASSWORD=Hunter2secret",
            "curl -u admin:hunter2 http://localhost:8080",
            "curl --user=admin:hunter2x http://localhost:8080",
            "Password=SuperSecretConnVal123;User=sa",
            "PASSWORD=Tr0ub$dor4secure",
            "github_pat_1234567890abcdefghijklmnop",
            "glpat-1234567890abcdefghij",
            "npm_1234567890abcdefghijklmnop",
            "ghs_1234567890abcdefghijklmnop",
            "sk-ant-AbCdEf1234567890xyz9876",
            "-----BEGIN RSA PRIVATE KEY-----",
        ]
        must_pass = [
            "task-list-with-filters-applied.png",
            "risk-assessment-and-mitigation-guide",
            "task-management-dashboard",
            "sk-2024-roadmap-and-migration-notes",
            "apiKey = process.env.OPENAI_API_KEY",
            "const token = generateToken()",
            "password = getpass.getpass()",
            "TOKEN=${{ secrets.NPM_TOKEN }}",
            'DB_PASSWORD="${DB_PASSWORD:?required}"',
            "PASSWORD=$env:DB_PASSWORD",
            "POSTGRES_PASSWORD_FILE=/etc/beacon/db_password",
            "secretName: beacon-tls-secret",
            "docker run --user appuser:appgroup myapp",
            "http://localhost:5173/@vite/client",
            "pw = getpass.getpass()",
            "token_endpoint: https://auth.example.com/token",
            "API token: generated in **Settings**",
            "auth: enabled",
            "Auth: OAuth2 or SAML",
            "- Auth: Tailscale or WireGuard",
            "Password: minimum twelve characters",
            "MAX_TOKENS=4096",
            "TOKEN_TTL=86400000",
            "PASSWORD_MIN_LENGTH=12",
            "PASSPORT_URL=https://auth.example.com",
            "apiKey = settings.OPENAI_API_KEY",
            "PASSWORD_FILE=/run/secrets/db_password",
        ]
        bad_flag = [s for s in must_flag if not _M.find_secrets(s)]
        bad_pass = [(s, _M.find_secrets(s)) for s in must_pass if _M.find_secrets(s)]
        ok(not bad_flag and not bad_pass,
           "R1-05/R2-01/R2-03/R3-01/R3-02/R4-01/R4-02: shared secret detector table-driven suite passes",
           "missed=%r fp=%r" % (bad_flag, bad_pass))

        # R4-03/R4-05: figure skips docs/README.md when finding repo root; nested fence does not break outer fence; WHERE phrases
        r4_repo = os.path.join(tmp, "r4_repo"); os.makedirs(os.path.join(r4_repo, "docs", "images")); os.makedirs(os.path.join(r4_repo, "src"))
        open(os.path.join(r4_repo, "docs", "README.md"), "w", encoding="utf-8", newline="\n").write("# Hub\n")
        open(os.path.join(r4_repo, "src", "app.xml"), "w", encoding="utf-8", newline="\n").write("<Container><Name>X</Name></Container>\n")
        r4_svg = os.path.join(r4_repo, "docs", "images", "s-illustration.svg")
        rc_r4f, out_r4f = run(os.path.join(HERE, "docs_tool.py"), "figure", r4_svg, "--title", "App", "--source", "src/app.xml:1", "--field", "Name=X|App")
        ok(rc_r4f == 0 and "Source: src/app.xml:1" in (open(r4_svg, encoding="utf-8").read() if os.path.isfile(r4_svg) else ""),
           "R4-03: docs_tool.py figure does not stop at docs/README.md when resolving --source", out_r4f)

        r4_fence = os.path.join(tmp, "r4_fence.md")
        open(r4_fence, "w", encoding="utf-8", newline="\n").write(
            "# Fence\n\n```markdown\nIn a bash terminal:\n\n    ```bash\n    echo hi\n    ```\n```\n\n"
            "Inside the container, run:\n\n```bash\nls\n```\n\n"
            "Connect over SSH and run:\n\n```bash\nuname -a\n```\n\n"
            "From the `backend/` folder, run:\n\n```bash\npytest\n```\n"
        )
        rc_fn, out_fn = lint(r4_fence, "--profile", "simple", "--strict")
        ok(rc_fn == 0, "R4-05/minor: indented inner fence does not close outer fence; WHERE phrases pass", out_fn)

        # R4-04: discover detects Unraid WebUI as a UI signal
        r4_unraid = os.path.join(tmp, "r4_unraid"); os.makedirs(r4_unraid)
        open(os.path.join(r4_unraid, "app.xml"), "w", encoding="utf-8", newline="\n").write(
            '<Container><Name>Demo</Name><WebUI>http://[IP]:[PORT:8080]</WebUI><Config Type="Variable" Name="Pass" Target="ADMIN_PASSWORD" Description="Default admin password is hunter2"></Config></Container>\n'
        )
        jf_r4u = os.path.join(tmp, "r4u.json")
        run(os.path.join(HERE, "discover.py"), "--project", r4_unraid, "--json", jf_r4u)
        r4u_raw = open(jf_r4u, encoding="utf-8").read()
        r4u_obj = json.loads(r4u_raw)
        ok("hunter2" not in r4u_raw and "unraid-webui" in r4u_obj["ui_signals"],
           "R4-01/R4-04: Unraid description secret withheld and WebUI detected as UI signal", r4u_raw)

        # R3-01: discover masks healthcheck URL crossing char 120, comments mentioning creds, and excludes FastAPI from UI
        r3_proj = os.path.join(tmp, "r3_disc"); os.makedirs(r3_proj)
        long_url = "HEALTHCHECK CMD curl -f http://admin:hunter2secret@" + ("a" * 95) + ":8080/health\n"
        open(os.path.join(r3_proj, "Dockerfile"), "w", encoding="utf-8", newline="\n").write("FROM python:3.12\n" + long_url)
        open(os.path.join(r3_proj, ".env.example"), "w", encoding="utf-8", newline="\n").write("# default admin password is hunter2\nMYSQL_PWD=hunter2\n")
        open(os.path.join(r3_proj, "pyproject.toml"), "w", encoding="utf-8", newline="\n").write('[project]\nname="api"\ndependencies=["fastapi"]\n')
        jf_r3 = os.path.join(tmp, "r3_disc.json")
        run(os.path.join(HERE, "discover.py"), "--project", r3_proj, "--json", jf_r3)
        raw_r3 = open(jf_r3, encoding="utf-8").read()
        data_r3 = json.loads(raw_r3)
        ok("hunter2" not in raw_r3 and "fastapi" not in data_r3["ui_signals"],
           "R3-01/R3-06: discover masks long healthcheck URL & cred comments and omits headless FastAPI from UI_DEPS", raw_r3)

        # R3-03/R3-07/R3-08/R3-09/R3-11/R3-13: 0 captures + 1 blocked row still warns SCREENSHOT_COUNT; `none` backticks not blocker;
        # non-illustration SVG counts; URL-encoded filename & ?plain=1; root README capture; `init <name>` anchor; list-nested code fence
        r3_docs_root = os.path.join(tmp, "r3_ui"); os.makedirs(os.path.join(r3_docs_root, "docs", "images"))
        open(os.path.join(r3_docs_root, "docs", "images", "my shot.png"), "wb").write(b"\x89PNG\r\n\x1a\n")
        open(os.path.join(r3_docs_root, "docs", "images", "term.svg"), "w", encoding="utf-8").write('<svg xmlns="http://www.w3.org/2000/svg"></svg>')
        open(os.path.join(r3_docs_root, "docs", "images", "SHOTLIST.md"), "w", encoding="utf-8", newline="\n").write(
            "# Shot list\n\n| Figure | File | Page | Screen | Redact | Blocker | Status |\n|---|---|---|---|---|---|---|\n"
            "| 1 | `images/a.png` | Home | Overview | keys | `none` | Pending |\n"
        )
        open(os.path.join(r3_docs_root, "README.md"), "w", encoding="utf-8", newline="\n").write(
            "# Demo\n\nSee [docs](docs/guide.md).\n\n![Root hero view showing live dashboard](docs/images/my%20shot.png)\n"
        )
        open(os.path.join(r3_docs_root, "docs", "guide.md"), "w", encoding="utf-8", newline="\n").write(
            "# Guide\n\nSee [`init <name>`](#init-name) and [self](guide.md?plain=1).\n\n"
            "## `init <name>`\n\n![Terminal output from real CLI run](images/term.svg)\n\n"
            "1. In a bash terminal, paste:\n\n    ```bash\n    echo ok\n    ```\n"
        )
        rc_r3, out_r3 = lint(os.path.join(r3_docs_root, "docs"), "--profile", "standard", "--ui")
        ok(rc_r3 == 0 and "SCREENSHOT_COUNT" in codes(out_r3, "WARN") and "SCREENSHOT_PREFER" not in codes(out_r3, "WARN"),
           "R3-03/R3-07/R3-08/R3-09/R3-11/R3-13: non-illustration SVG, %20, ?plain=1, root README capture, <name> anchor, list fence, and backticked none blocker", out_r3)

        # R2-05: auto-generated contents block does not pin order of new usage.md after troubleshooting.md
        r2_05b = os.path.join(tmp, "r2_05b"); os.makedirs(r2_05b)
        open(os.path.join(r2_05b, "README.md"), "w", encoding="utf-8", newline="\n").write(
            "# Hub\n\n## Contents\n\n<!-- contents:start -->\n- [Troubleshooting](troubleshooting.md)\n<!-- contents:end -->\n"
        )
        open(os.path.join(r2_05b, "troubleshooting.md"), "w", encoding="utf-8", newline="\n").write("# Troubleshooting\n\nFix.\n")
        open(os.path.join(r2_05b, "usage.md"), "w", encoding="utf-8", newline="\n").write("# Usage\n\nUse.\n")
        _, tp_b = _M.topic_pages(r2_05b)
        ok(tp_b == ["usage.md", "troubleshooting.md"], "R2-05: topic_pages ignores auto-generated contents block", str(tp_b))

        # R2-02: plain docs/index.md does NOT get an index block injected in standard profile
        idx_docs = os.path.join(tmp, "r2_02"); os.makedirs(idx_docs)
        open(os.path.join(idx_docs, "index.md"), "w", encoding="utf-8", newline="\n").write("# Home\n\nWelcome to app docs.\n")
        open(os.path.join(idx_docs, "installation.md"), "w", encoding="utf-8", newline="\n").write("# Installation\n\nInstall it.\n")
        run(os.path.join(HERE, "docs_tool.py"), "sync", idx_docs, "--profile", "standard")
        idx_txt = open(os.path.join(idx_docs, "index.md"), encoding="utf-8").read()
        rc, out = lint(idx_docs, "--profile", "standard", "--strict")
        ok("<!-- index:start -->" not in idx_txt and rc == 0,
           "R2-02: plain docs/index.md is untouched by index generator and passes standard strict lint", idx_txt + out)

        # R2-05: canonical topic order puts installation.md before configuration.md
        ord_docs = os.path.join(tmp, "r2_05"); os.makedirs(ord_docs)
        for fn in ("troubleshooting.md", "configuration.md", "security.md", "installation.md"):
            open(os.path.join(ord_docs, fn), "w", encoding="utf-8", newline="\n").write("# %s\n\nBody.\n" % fn[:-3].capitalize())
        _ord, _tp = _M.topic_pages(ord_docs)
        ok(_tp == ["installation.md", "configuration.md", "security.md", "troubleshooting.md"],
           "R2-05: canonical topic order puts installation before configuration", str(_tp))

        # R1-09: mixed captured + blocked SHOTLIST clears SCREENSHOT_COUNT
        mix_proj = os.path.join(tmp, "r2_mix"); os.makedirs(os.path.join(mix_proj, "docs", "images"))
        open(os.path.join(mix_proj, "docs", "images", "a.png"), "wb").write(b"\x89PNG\r\n\x1a\n")
        open(os.path.join(mix_proj, "docs", "images", "b.png"), "wb").write(b"\x89PNG\r\n\x1a\n")
        open(os.path.join(mix_proj, "docs", "images", "SHOTLIST.md"), "w", encoding="utf-8", newline="\n").write(
            "# Shot list\n\n| Figure | File | Page | Screen | Redact | Blocker | Status |\n|---|---|---|---|---|---|---|\n"
            "| 1 | `images/a.png` | Overview | Home | none | none | Captured |\n"
            "| 2 | `images/b.png` | Setup | Settings | none | none | Captured |\n"
            "| 3 | `images/c.png` | NAS | Unraid UI | keys | Hardware only | Pending |\n"
        )
        open(os.path.join(mix_proj, "docs", "overview.md"), "w", encoding="utf-8", newline="\n").write(
            "# Overview\n\n![Main home screen showing active status](images/a.png)\n\n"
            "![Settings page showing default configuration](images/b.png)\n"
        )
        rc, out = lint(os.path.join(mix_proj, "docs"), "--profile", "standard", "--ui")
        ok(rc == 0 and "SCREENSHOT_COUNT" not in codes(out, "WARN"),
           "R1-09: mixed captured + blocked SHOTLIST clears SCREENSHOT_COUNT", out)

        # R1-14/R2-04/R2-11/R2-12/R2-13: badge.fury.io, multiline h1, --exclude, --allow-existing, bare 'Run this command:' fails
        r2_edge = os.path.join(tmp, "r2_edge"); os.makedirs(os.path.join(r2_edge, "docs", "adr"))
        open(os.path.join(r2_edge, "README.md"), "w", encoding="utf-8", newline="\n").write(
            "<h1>\n  MultiApp\n</h1>\n\n[![PyPI](https://badge.fury.io/py/demo.svg)](https://pypi.org/project/demo/)\n\n"
            "See <a href=\"docs/setup.md\">docs</a>.\n"
        )
        open(os.path.join(r2_edge, "docs", "setup.md"), "w", encoding="utf-8", newline="\n").write("# Setup\n\nRun setup.\n")
        open(os.path.join(r2_edge, "docs", "revisions.md"), "w", encoding="utf-8", newline="\n").write("# Revisions\n\nManual changelog.\n")
        open(os.path.join(r2_edge, "docs", "adr", "001.md"), "w", encoding="utf-8", newline="\n").write("# ADR 001\n\nDecision.\n")
        run(os.path.join(HERE, "docs_tool.py"), "sync", os.path.join(r2_edge, "docs"), "--profile", "standard")
        rc1, out1 = lint(os.path.join(r2_edge, "README.md"), "--profile", "simple", "--strict")
        rc2, out2 = lint(os.path.join(r2_edge, "docs"), "--profile", "standard", "--exclude", "adr", "--allow-existing", "--strict")
        ok(rc1 == 0 and rc2 == 0, "R1-14/R2-04/R2-11/R2-13: badge.fury.io, multiline h1, href=docs/, --exclude, --allow-existing pass", out1 + out2)

        bare_cmd = os.path.join(tmp, "r2_cmd.md")
        open(bare_cmd, "w", encoding="utf-8", newline="\n").write("# Cmd\n\nRun this command:\n\n```bash\necho hi\n```\n")
        rc_cmd, out_cmd = lint(bare_cmd, "--profile", "simple")
        ok(rc_cmd == 1 and "COMMAND_WHERE" in codes(out_cmd), "R2-12: bare 'Run this command:' fails COMMAND_WHERE", out_cmd)

        # R1-36: absolute Windows path with drive letter in docs_tool.py figure --source
        abs_src = os.path.join(proj, "package.json")
        win_fig = os.path.join(tmp, "win-illustration.svg")
        rc_w, out_w = run(os.path.join(HERE, "docs_tool.py"), "figure", win_fig, "--title", "Win",
                          "--source", abs_src + ":1", "--field", "A=1|B", "--project", proj, env=env)
        ok(rc_w == 0 and os.path.isfile(win_fig), "R1-36: docs_tool.py figure handles absolute Windows --source path", out_w)

        # 7. packaging hygiene
        bad = []
        for d, _dirs, files in os.walk(ROOT):
            if "__pycache__" in d:
                continue
            for f in files:
                if f.endswith((".png", ".webp", ".jpg", ".jpeg", ".gif")):
                    continue
                try:
                    open(os.path.join(d, f), "rb").read().decode("utf-8")
                except UnicodeDecodeError:
                    bad.append(f)
        ok(not bad, "every packaged text file is UTF-8 text", str(bad))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    n = sum(R)
    print("SELF-TEST: %d/%d passed" % (n, len(R)))
    return 0 if n == len(R) else 1


if __name__ == "__main__":
    sys.exit(main())
