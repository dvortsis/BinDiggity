#!/usr/bin/env python3
"""Find the setup facts a guide needs in a project, each with its source (file:line). Standard library only
(PyYAML is used for compose files when installed).

  python3 scripts/discover.py [--project DIR] [--out setup.facts.md] [--json facts.json]

Reads: Unraid Community Applications templates (*.xml with <Container>), docker-compose / compose files, Dockerfiles,
.env.example files, Windows installer scripts (Inno Setup .iss, WiX .wxs, NSIS .nsi), web manifests, and lists the
files most likely to define the in-app settings screen so you read them yourself. Prints a summary, the CONCEPTS
line (entries of references/concepts.md the project involves) and the OPEN line (facts the guide needs that no file
answered: ask the user once). Never guesses a value: a fact without a source is an open question.
"""
import argparse, json, os, re, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import mdlib as M  # noqa: E402

SKIP = {"node_modules", ".git", "vendor", "dist", "build", "out", ".next", ".venv", "venv", "env", "__pycache__",
        "coverage", "target", "bin", "obj", ".idea", ".vscode", "site-packages", ".cache", ".pytest_cache"}
SECRET = re.compile(r"(?i)(pass(word)?|secret|token|api[_-]?key|private[_-]?key|credential)")
FIXTURE_DIRS = {"fixtures", "fixture", "examples", "example", "__fixtures__", "__mocks__", "testdata"}
IMG_EXTS = {".png", ".webp", ".jpg", ".jpeg", ".gif"}
UI_DEPS = {"react", "react-dom", "next", "vue", "nuxt", "svelte", "@sveltejs/kit", "angular", "@angular/core",
           "solid-js", "astro", "electron", "tauri", "@tauri-apps/api", "vite", "tailwindcss", "storybook",
           "@storybook/react", "@storybook/vue3", "@storybook/svelte", "gradio", "streamlit",
           "tkinter", "pyqt5", "pyqt6", "pyside6"}
CAPTURE_DEPS = {"playwright", "@playwright/test", "puppeteer", "cypress", "selenium", "chromium"}
SCREENSHOT_DIRS = {"images", "screenshots", "screenshot", "docs", "assets", "public", "media"}
MAX_FILES = 8000


def mask_value(key, val):
    s = str(val)
    if M.is_secret_key(key):
        return "<masked>"
    return M.mask_secret_text(s)


def walk(root):
    n = 0
    for d, dirs, files in os.walk(root):
        dirs[:] = sorted(x for x in dirs if x not in SKIP)
        for f in sorted(files):
            n += 1
            if n > MAX_FILES:
                return
            yield os.path.join(d, f)


def rel(root, p):
    return os.path.relpath(p, root).replace(os.sep, "/")


def read(p):
    try:
        if os.path.getsize(p) > 2_000_000:
            return ""
        with open(p, encoding="utf-8", errors="replace") as fh:
            return fh.read()
    except OSError:
        return ""


def line_of(text, needle, start=0):
    i = text.find(needle, start)
    return text.count("\n", 0, i) + 1 if i >= 0 else 0


class Facts:
    def __init__(self, root):
        self.root, self.rows, self.concepts, self.settings_sources = root, [], set(), []
        self.manifests, self.ui_signals, self.capture_hints, self.existing_screenshots = [], set(), [], []
        self.compose_services = set()
        self.code_files = 0
        self.install_methods = set()

    def add(self, kind, name, value, src, line, note="", concepts=()):
        masked_val = M.mask_secret_text(str(value))
        raw_note = str(note)
        masked_note = "<withheld: mentions credential>" if (raw_note and SECRET.search(raw_note)) else M.mask_secret_text(raw_note)
        if kind == "secret":
            masked_val = "<masked>" if "=" not in masked_val else masked_val.split("=", 1)[0] + "=<masked>"
        self.rows.append({"kind": kind, "name": name, "value": masked_val, "source": "%s:%d" % (src, line) if line else src, "note": masked_note})
        self.concepts.update(concepts)


# ---------------------------------------------------------------- Unraid templates
def unraid(F, p, text):
    import xml.etree.ElementTree as ET
    try:
        root = ET.fromstring(text)
    except ET.ParseError:
        return
    if root.tag != "Container":
        return
    r = rel(F.root, p)
    F.install_methods.add("unraid")
    for tag in ("Name", "Repository", "Network", "WebUI", "Support", "Project", "Privileged"):
        el = root.find(tag)
        if el is not None and (el.text or "").strip():
            if tag == "WebUI":
                F.ui_signals.add("unraid-webui")
            F.add("unraid", tag, el.text.strip(), r, line_of(text, "<%s>" % tag),
                  concepts={"Network": ["network-modes"], "Privileged": ["network-modes"]}.get(tag, []))
    for cfg in root.findall("Config"):
        a = cfg.attrib
        typ, target = a.get("Type", ""), a.get("Target", "")
        value = (cfg.text or "").strip() or a.get("Default", "")
        name = a.get("Name", target)
        note = "; ".join(x for x in (a.get("Description", "").strip(), "required" if a.get("Required") == "true" else "",
                                     "masked (secret)" if a.get("Mask") == "true" else "", "advanced" if a.get("Display") == "advanced" else "") if x)
        line = line_of(text, 'Name="%s"' % name) or line_of(text, 'Target="%s"' % target)
        if typ == "Port":
            F.add("port", name, "host %s -> container %s/%s" % (value, target, a.get("Mode", "tcp")), r, line, note, ["port-mappings", "tcp-udp"])
        elif typ == "Path":
            F.add("path", name, "host %s -> container %s (%s)" % (value, target, a.get("Mode", "rw")), r, line, note,
                  ["container-rebuilt", "path-mappings", "appdata", "mnt-user-cache"])
        elif typ == "Variable":
            masked = mask_value(target or name, value)
            is_sec = a.get("Mask") == "true" or M.is_secret_key(target or name) or "<masked>" in masked
            F.add("secret" if is_sec else "variable", name, "%s=%s" % (target, "<masked>" if a.get("Mask") == "true" else masked), r, line, note,
                  ["api-keys"] if is_sec else (["puid-pgid"] if target in ("PUID", "PGID") else []))
        elif typ == "Device":
            F.add("device", name, value or target, r, line, note)


# ---------------------------------------------------------------- compose
def yaml_load(text):
    try:
        import yaml
        return yaml.safe_load(text)
    except ImportError:
        return mini_yaml(text)
    except Exception:
        return None


def mini_yaml(text):
    """Enough YAML for compose files: nested maps, lists of scalars and of maps, quoted and plain scalars."""
    lines = []
    for raw in text.splitlines():
        if not raw.strip() or raw.lstrip().startswith("#"):
            continue
        lines.append((len(raw) - len(raw.lstrip(" ")), raw.strip()))

    def scalar(s):
        s = re.sub(r"\s+#.*$", "", s).strip()
        return s[1:-1] if len(s) >= 2 and s[0] == s[-1] and s[0] in "\"'" else s

    def block(i, ind):
        if i < len(lines) and lines[i][1].startswith("- "):
            out = []
            while i < len(lines) and lines[i][0] == ind and lines[i][1].startswith("- "):
                item = lines[i][1][2:]
                if re.match(r"^[\w.-]+\s*:(\s|$)", item) and not item.startswith(("'", '"')):
                    sub = [(ind + 2, item)]
                    j = i + 1
                    while j < len(lines) and lines[j][0] > ind:
                        sub.append(lines[j]); j += 1
                    val, _ = block_from(sub, 0, ind + 2)
                    out.append(val); i = j
                else:
                    out.append(scalar(item)); i += 1
            return out, i
        out = {}
        while i < len(lines) and lines[i][0] == ind:
            m = re.match(r"^([^:]+?)\s*:\s*(.*)$", lines[i][1])
            if not m:
                i += 1; continue
            k, v = scalar(m.group(1)), m.group(2)
            if v and v not in ("|", ">"):
                out[k] = scalar(v); i += 1
            elif i + 1 < len(lines) and lines[i + 1][0] > ind:
                out[k], i = block(i + 1, lines[i + 1][0])
            else:
                out[k] = None; i += 1
        return out, i

    def block_from(sub, i, ind):
        nonlocal lines
        keep = lines
        lines = sub
        try:
            return block(i, ind)
        finally:
            lines = keep
    if not lines:
        return None
    val, _ = block(0, lines[0][0])
    return val


def compose(F, p, text):
    data = yaml_load(text)
    if not isinstance(data, dict) or not isinstance(data.get("services"), dict):
        return
    r = rel(F.root, p)
    F.install_methods.add("docker-compose")
    for svc, s in data["services"].items():
        if not isinstance(s, dict):
            continue
        F.compose_services.add(svc)
        ln = line_of(text, "%s:" % svc)
        if s.get("image"):
            F.add("compose", "%s image" % svc, str(s["image"]), r, line_of(text, str(s["image"])))
        for port in s.get("ports") or []:
            port = port.get("published", "") if isinstance(port, dict) else str(port)
            bind = "local only" if str(port).startswith("127.0.0.1") else ""
            F.add("port", "%s port" % svc, str(port), r, line_of(text, str(port), 0) or ln, bind, ["port-mappings", "tcp-udp"] + (["zero-address"] if "0.0.0.0" in str(port) else []))
        for vol in s.get("volumes") or []:
            vol = "%s:%s" % (vol.get("source", ""), vol.get("target", "")) if isinstance(vol, dict) else str(vol)
            F.add("path", "%s volume" % svc, vol, r, line_of(text, vol.split(":")[0]) or ln, "", ["container-rebuilt", "path-mappings", "appdata"])
        env = s.get("environment") or {}
        items = env.items() if isinstance(env, dict) else [(e.split("=", 1) + [""])[:2] for e in env if isinstance(e, str)]
        for k, v in items:
            masked = mask_value(k, v)
            is_sec = masked == "<masked>" or "<masked>" in masked
            F.add("secret" if is_sec else "variable", "%s %s" % (svc, k), masked, r, line_of(text, str(k)) or ln, "",
                  ["api-keys"] if is_sec else (["puid-pgid"] if k in ("PUID", "PGID") else []))
        if s.get("network_mode"):
            F.add("network", "%s network_mode" % svc, str(s["network_mode"]), r, line_of(text, "network_mode"), "", ["network-modes"])
        if s.get("restart"):
            F.add("compose", "%s restart" % svc, str(s["restart"]), r, line_of(text, "restart"))


def dockerfile(F, p, text):
    r = rel(F.root, p)
    for i, line in enumerate(text.splitlines(), 1):
        m = re.match(r"(?i)^\s*(EXPOSE|VOLUME|ENV|HEALTHCHECK)\s+(.+)$", line)
        if not m:
            continue
        kw, val = m.group(1).upper(), m.group(2).strip()
        if kw == "EXPOSE":
            F.add("port", "image exposes", val, r, i, "", ["port-mappings", "tcp-udp"])
        elif kw == "VOLUME":
            F.add("path", "image volume", val, r, i, "data written here must be mapped", ["container-rebuilt", "path-mappings"])
        elif kw == "ENV":
            pairs = re.findall(r"([A-Za-z_][\w]*)=(\"[^\"]*\"|'[^']*'|[^\s]+)", val)
            if pairs:
                for k, v in pairs:
                    clean_v = v[1:-1] if len(v) >= 2 and v[0] == v[-1] and v[0] in "\"'" else v
                    masked = mask_value(k, clean_v)
                    is_sec = masked == "<masked>" or "<masked>" in masked
                    F.add("secret" if is_sec else "variable", "image env " + k, masked, r, i,
                          "", ["api-keys"] if is_sec else ())
            else:
                parts = val.split(None, 1)
                k = parts[0]
                v = parts[1] if len(parts) > 1 else ""
                masked = mask_value(k, v)
                is_sec = masked == "<masked>" or "<masked>" in masked
                F.add("secret" if is_sec else "variable", "image env " + k, masked, r, i,
                      "", ["api-keys"] if is_sec else ())
        else:
            # Mask BEFORE truncating so a credential URL crossing char 120 cannot leak.
            F.add("health", "healthcheck", M.mask_secret_text(val)[:120], r, i)


def env_example(F, p, text):
    r = rel(F.root, p)
    comment = ""
    for i, line in enumerate(text.splitlines(), 1):
        s = line.strip()
        if s.startswith("#"):
            raw_c = s.lstrip("# ").strip()
            comment = "<withheld: mentions credential>" if SECRET.search(raw_c) else M.mask_secret_text(raw_c)
            continue
        m = re.match(r"^([A-Za-z_][\w]*)\s*=\s*(.*)$", s)
        if m:
            k, v = m.group(1), m.group(2)
            masked = mask_value(k, v)
            is_sec = masked == "<masked>" or "<masked>" in masked
            F.add("secret" if is_sec else "variable", k, masked, r, i, comment,
                  ["api-keys"] if is_sec else (["zero-address"] if "0.0.0.0" in v else []))
        comment = ""


def installer(F, p, text):
    r = rel(F.root, p)
    F.install_methods.add("windows-installer")
    ext = os.path.splitext(p)[1].lower()
    F.concepts.update(["smartscreen", "uac"])
    for i, line in enumerate(text.splitlines(), 1):
        s = line.strip()
        if re.search(r"(?i)advfirewall\s+firewall\s+add\s+rule|FirewallException|nsisFirewall|New-NetFirewallRule", s):
            port = re.search(r"(?i)(?:localport=|Port=\"?)(\d+)", s)
            proto = re.search(r"(?i)protocol=\"?(tcp|udp)", s)
            prof = re.search(r"(?i)profile=\"?(\w+)", s)
            F.add("firewall", "installer firewall rule", "port %s/%s profile %s" % (port.group(1) if port else "?", proto.group(1) if proto else "?",
                                                                                  prof.group(1) if prof else "not set (applies to all)"), r, i, "", ["firewall"])
        if re.search(r"(?i)\bsc(\.exe)?\b[^\n]*\bcreate\b|ServiceInstall|SimpleSC::InstallService|New-Service|nssm(\.exe)?\b[^\n]*\binstall\b", s):
            F.add("service", "installer installs a service", s[:120], r, i, "", ["services"])
        m = re.match(r"(?i)^(AppName|AppVersion|DefaultDirName|PrivilegesRequired|AppPublisher)\s*=\s*(.+)$", s)
        if m and ext == ".iss":
            F.add("installer", m.group(1), m.group(2), r, i)
        if re.search(r"(?i)ProgramData|%PROGRAMDATA%|\{commonappdata\}|CommonAppDataFolder", s):
            F.add("path", "installer data folder", s[:120], r, i, "candidate data folder for the Defender exclusion", ["realtime-scan"])


def inspect_package_json(F, p, text):
    r = rel(F.root, p)
    try:
        data = json.loads(text)
    except Exception:
        return
    if not isinstance(data, dict):
        return
    F.manifests.append(r)
    deps = {}
    for k in ("dependencies", "devDependencies", "peerDependencies"):
        if isinstance(data.get(k), dict):
            deps.update(data[k])
    for d in sorted(set(deps) & UI_DEPS):
        F.ui_signals.add(d)
    for d in sorted(set(deps) & CAPTURE_DEPS):
        hint = "%s dependency in %s" % (d, r)
        if hint not in F.capture_hints:
            F.capture_hints.append(hint)
    scripts = data.get("scripts") if isinstance(data.get("scripts"), dict) else {}
    for sname in ("dev", "start", "preview", "storybook", "serve", "docs:dev"):
        if sname in scripts:
            hint = "npm run %s (%s)" % (sname, r)
            if hint not in F.capture_hints:
                F.capture_hints.append(hint)


def classify_complexity(F):
    reasons = []
    score = 0
    n_svcs = len(F.compose_services)
    if n_svcs >= 3:
        score += 4; reasons.append("%d distinct compose services" % n_svcs)
    elif n_svcs == 2:
        score += 2; reasons.append("2 distinct compose services")
    if len(F.install_methods) >= 3:
        score += 3; reasons.append("%d install methods (%s)" % (len(F.install_methods), ", ".join(sorted(F.install_methods))))
    elif len(F.install_methods) >= 1:
        score += 1; reasons.append("%d install method(s) (%s)" % (len(F.install_methods), ", ".join(sorted(F.install_methods))))
    n_facts = sum(1 for row in F.rows if row["kind"] in ("port", "path", "variable", "secret", "firewall", "service"))
    if n_facts >= 15:
        score += 2; reasons.append("%d config/infra facts" % n_facts)
    elif n_facts >= 4:
        score += 1; reasons.append("%d config/infra facts" % n_facts)
    if F.ui_signals:
        score += 1; reasons.append("UI indicators: %s" % ", ".join(sorted(F.ui_signals)[:4]))
    if len(F.settings_sources) >= 4:
        score += 1; reasons.append("%d settings source files" % len(F.settings_sources))
    if F.code_files >= 60:
        score += 2; reasons.append("%d source files" % F.code_files)
    elif F.code_files >= 10:
        score += 1; reasons.append("%d source files" % F.code_files)
    if n_svcs >= 3 or (n_svcs >= 2 and score >= 7 and F.code_files >= 25) or (len(F.install_methods) >= 3 and n_facts >= 8) or (F.code_files >= 80 and n_facts >= 20):
        return "comprehensive", "; ".join(reasons) or "broad multi-surface project"
    if score >= 2 or (F.ui_signals and F.code_files >= 3) or F.install_methods:
        return "standard", "; ".join(reasons) or "moderate app/service complexity"
    return "simple", "; ".join(reasons) or "minimal single-purpose project"


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--project", default=os.getcwd()); ap.add_argument("--out"); ap.add_argument("--json")
    a = ap.parse_args(argv)
    root = os.path.abspath(a.project)
    F = Facts(root)
    text_mentions = {"dht": [], "upnp": [], "natpmp": [], "vpn": [], "0.0.0.0": []}
    for p in walk(root):
        b = os.path.basename(p).lower()
        ext = os.path.splitext(b)[1]
        r = rel(root, p)
        parts_low = {part.lower() for part in r.split("/")[:-1]}
        if parts_low & FIXTURE_DIRS:
            continue
        if ext in IMG_EXTS and (parts_low & SCREENSHOT_DIRS) and not re.search(r"(?i)(logo|icon|favicon|badge|avatar)", b):
            if len(F.existing_screenshots) < 50:
                F.existing_screenshots.append(r)
        if ext in (".png", ".jpg", ".jpeg", ".webp", ".gif", ".ico", ".zip", ".exe", ".dll", ".so", ".woff", ".woff2", ".ttf", ".pdf", ".lock"):
            continue
        if ext in (".py", ".ts", ".tsx", ".js", ".jsx", ".vue", ".svelte", ".go", ".rs", ".cs", ".java", ".kt"):
            F.code_files += 1
        text = read(p)
        if not text:
            continue
        if b == "package.json":
            inspect_package_json(F, p, text)
        elif b in ("pyproject.toml", "cargo.toml", "go.mod"):
            F.manifests.append(r)
            low_m = text.lower()
            for dep in ("streamlit", "gradio", "pyqt5", "pyqt6", "pyside6", "tauri"):
                if re.search(r"(?i)\b%s\b" % re.escape(dep), low_m):
                    F.ui_signals.add(dep)
            if "playwright" in low_m:
                hint = "playwright in %s" % r
                if hint not in F.capture_hints:
                    F.capture_hints.append(hint)
        elif ext == ".xml" and "<Container" in text[:4000]:
            unraid(F, p, text)
        elif re.fullmatch(r"(docker-)?compose(\.[\w-]+)?\.ya?ml", b):
            compose(F, p, text)
        elif b == "dockerfile" or b.startswith("dockerfile.") or b.endswith(".dockerfile"):
            dockerfile(F, p, text)
        elif re.fullmatch(r"\.env\.(example|sample|template|dist)|env\.example|example\.env", b):
            env_example(F, p, text)
        elif ext in (".iss", ".wxs", ".nsi", ".nsh"):
            installer(F, p, text)
        if ext in (".py", ".ts", ".tsx", ".js", ".jsx", ".vue", ".svelte", ".go", ".rs", ".cs", ".java", ".kt", ".json", ".yaml", ".yml", ".toml", ".ini"):
            if re.search(r"(?i)setting|preference|config|options", r) and not re.search(r"(?i)test|spec|mock|fixture|\.d\.ts$|tsconfig|jsconfig|eslint|prettier|babel|webpack|vite\.config|vitest\.config|next\.config|nuxt\.config|postcss\.config|tailwind\.config|rollup\.config|jest|playwright\.config|cypress\.config|package(-lock)?\.json", r):
                F.settings_sources.append(r)
            low = text.lower()
            for k in text_mentions:
                if k in low and len(text_mentions[k]) < 3:
                    text_mentions[k].append("%s:%d" % (r, line_of(low, k)))
    complexity, complexity_reason = classify_complexity(F)
    concept_for = {"dht": "dht", "upnp": "upnp", "natpmp": "upnp", "vpn": "vpn", "0.0.0.0": "zero-address"}
    for k, where in text_mentions.items():
        if where:
            F.concepts.add(concept_for[k])
            F.add("mention", k, "mentioned in code", where[0], 0, ", ".join(where[1:]))
    if any(r["kind"] in ("port", "path") for r in F.rows):
        F.concepts.update(["web-ui-offline", "strong-passwords", "backups", "updates", "ip-localhost"])
    if any(r["kind"] == "secret" for r in F.rows):
        F.concepts.update(["api-keys", "sharing-logs"])
    open_q = []
    if complexity != "simple" and not any(r["kind"] == "port" for r in F.rows) and F.install_methods:
        open_q.append("which port the web UI uses")
    if complexity != "simple" and not any(r["kind"] == "path" for r in F.rows) and F.install_methods:
        open_q.append("where the app keeps its data (the folder to map and back up)")
    if (F.ui_signals or F.install_methods) and not F.settings_sources:
        open_q.append("where the settings screen is defined (or screenshots of it)")
    lines = ["# Setup facts", "", "Generated by discover.py from %s. Every guide fact needs a row here or a cited source." % os.path.basename(root), "",
             "**Suggested complexity profile:** `%s` (%s)." % (complexity, complexity_reason), "",
             "| Kind | Name | Value | Source | Note |", "|---|---|---|---|---|"]
    for row in F.rows:
        lines.append("| %s | %s | %s | %s | %s |" % tuple(str(row[k]).replace("|", "\\|") for k in ("kind", "name", "value", "source", "note")))
    lines += ["", "## Project manifests", ""] + (["- %s" % m for m in sorted(set(F.manifests))] or ["- none found"])
    lines += ["", "## Existing screenshots", ""] + (["- %s" % s for s in F.existing_screenshots[:30]] or ["- none found"])
    lines += ["", "## UI and capture hints", ""] + (["- %s" % h for h in F.capture_hints[:20]] or (["- UI detected (%s); check how to run the app locally to capture screenshots" % ", ".join(sorted(F.ui_signals)[:6])] if F.ui_signals else ["- none detected"]))
    lines += ["", "## Settings screen sources to read", ""] + (["- %s" % s for s in F.settings_sources[:40]] or ["- none found"])
    lines += ["", "## Concepts to explain (references/concepts.md)", "", ", ".join(sorted(F.concepts)) or "none", "",
              "## Open questions", ""] + (["- " + q for q in open_q] or ["- none"])
    md = "\n".join(lines) + "\n"
    if a.out:
        with open(a.out, "w", encoding="utf-8", newline="\n") as fh:
            fh.write(md)
    if a.json:
        with open(a.json, "w", encoding="utf-8", newline="\n") as fh:
            json.dump({
                "complexity": complexity,
                "complexity_reason": complexity_reason,
                "manifests": sorted(set(F.manifests)),
                "ui_signals": sorted(F.ui_signals),
                "existing_screenshots": F.existing_screenshots,
                "capture_hints": F.capture_hints,
                "facts": F.rows,
                "settings_sources": F.settings_sources,
                "concepts": sorted(F.concepts),
                "open": open_q,
            }, fh, indent=1)
    kinds = {}
    for row in F.rows:
        kinds[row["kind"]] = kinds.get(row["kind"], 0) + 1
    print("DISCOVER: %d facts (%s) in %s" % (len(F.rows), ", ".join("%s %d" % kv for kv in sorted(kinds.items())) or "none", root))
    print("COMPLEXITY: %s (suggestion — verify against repo: %s)" % (complexity, complexity_reason))
    if F.ui_signals:
        print("LINT HINT: pass --ui to lint_docs.py (UI detected: %s)" % ", ".join(sorted(F.ui_signals)[:4]))
    if F.existing_screenshots:
        print("SCREENSHOTS: %d existing (%s)" % (len(F.existing_screenshots), ", ".join(F.existing_screenshots[:6])))
    if F.capture_hints:
        print("CAPTURE HINTS: " + "; ".join(F.capture_hints[:6]))
    print("SETTINGS SOURCES: %d file(s)%s" % (len(F.settings_sources), (": " + ", ".join(F.settings_sources[:6])) if F.settings_sources else ""))
    print("CONCEPTS: " + (", ".join(sorted(F.concepts)) or "none"))
    print("OPEN: " + ("; ".join(open_q) if open_q else "none"))
    if a.out:
        print("wrote " + a.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
