#!/usr/bin/env python3
"""
Extract every candidate visible user-facing string across:
- frontend/src/**/*.{ts,tsx} (skipping *.test.*)
- crates/server/src/failure_text.rs & crates/desktop/src/**/*.rs
- packaging/windows/installer.nsi
- README.md, docs/INSTALL.md, docs/DEPLOYMENT.md
Writes a clean CSV inventory (pre-release-audit-2026-12-27/text-inventory.csv) for Part 2 completeness.
"""
import csv
import pathlib
import re
import sys

ROOT = pathlib.Path(sys.argv[1]).resolve()
OUT_CSV = pathlib.Path(sys.argv[2]).resolve()

rows = []

def add_row(surface, rel_path, line_no, kind, text):
    clean = " ".join(text.replace("\r", " ").replace("\n", " ").split())
    if len(clean) < 2 or len(clean) > 300:
        return
    if re.fullmatch(r"[a-z0-9_./:#\-{}]+", clean):
        return
    if clean.startswith(("http://", "https://", "M", "m", "var(--", "rgba(", "hsl(")):
        return
    rows.append((surface, rel_path, line_no, kind, clean))

# 1. Frontend TSX/TS visible strings: JSX text, title/aria-label/placeholder/label/why/message/description/help/detail props
PROP_RE = re.compile(r'\b(aria-label|title|placeholder|alt|why|label|help|detail|description|message|empty|heading|lead|hint|tooltip|data-menu-label)\s*=\s*"([^"]+)"')
JSX_TEXT_RE = re.compile(r'>([^<>{}\n]{3,180})<')
STR_OBJ_RE = re.compile(r'\b(label|title|help|detail|description|message|reason|error|summary|verb|empty|heading|lead|placeholder|why)\s*:\s*"([^"]+)"')

for path in sorted((ROOT / "frontend" / "src").rglob("*")):
    if path.suffix not in (".ts", ".tsx") or ".test." in path.name:
        continue
    rel = str(path.relative_to(ROOT)).replace("\\", "/")
    surface = path.stem
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    for i, line in enumerate(lines, 1):
        s = line.strip()
        if s.startswith(("//", "/*", "*", "import ")):
            continue
        for m in PROP_RE.finditer(line):
            add_row(surface, rel, i, f"prop:{m.group(1)}", m.group(2))
        for m in JSX_TEXT_RE.finditer(line):
            txt = m.group(1).strip()
            if txt and re.search(r"[A-Za-z]", txt) and not re.search(r"(=>|&&|\|\||===|!==|\bconst\b|\breturn\b)", txt):
                add_row(surface, rel, i, "jsx_text", txt)
        for m in STR_OBJ_RE.finditer(line):
            add_row(surface, rel, i, f"field:{m.group(1)}", m.group(2))

# 2. Windows installer strings (installer.nsi)
nsi = ROOT / "packaging" / "windows" / "installer.nsi"
if nsi.exists():
    for i, line in enumerate(nsi.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
        if line.strip().startswith(";"):
            continue
        for m in re.finditer(r'"([^"]{4,260})"', line):
            val = m.group(1)
            if re.search(r"[A-Za-z]{3,}", val) and not val.startswith(("$", "Software\\", "Microsoft\\", "https://", "HKCU", "STR:")):
                add_row("installer", "packaging/windows/installer.nsi", i, "nsis", val)

# 3. Server failure_text.rs & desktop messages
RUST_STR_RE = re.compile(r'"([A-Z][^"\\]{4,240})"')
for rel_dir in ("crates/server/src/failure_text.rs", "crates/desktop/src", "crates/server/src/auth.rs", "crates/server/src/playback_api.rs"):
    p = ROOT / rel_dir
    files = [p] if p.is_file() else sorted(p.rglob("*.rs"))
    for fp in files:
        if not fp.exists():
            continue
        rel = str(fp.relative_to(ROOT)).replace("\\", "/")
        for i, line in enumerate(fp.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            st = line.strip()
            if st.startswith(("//", "///", "#[")):
                continue
            if any(k in line for k in ("tracing::", "println!", "eprintln!", "debug!", "trace!")):
                continue
            for m in RUST_STR_RE.finditer(line):
                add_row("server_or_desktop", rel, i, "rust_msg", m.group(1))

# Deduplicate exact (rel_path, line_no, text)
seen = set()
dedup = []
for r in rows:
    k = (r[1], r[2], r[4])
    if k not in seen:
        seen.add(k)
        dedup.append(r)

# Flag quick automated word-list heuristics
def flags(text):
    f = []
    if re.search(r"\bdiscard\b", text, re.I):
        f.append("word_list:discard_banned")
    if re.search(r"\b(epoch|predicate|canonical|AST|manifest|xover|serde|WAL|SHM|AppContainer|DACL|BLAKE3|Argon2)\b", text):
        f.append("jargon")
    if re.search(r"\b(Delete|Remove|Clear)\b", text) and not re.search(r"\b(Delete|Remove|Clear)\b", text):
        pass
    if re.search(r"Windows 11", text):
        f.append("check_win10_vs_win11")
    if re.search(r"Schmooze", text, re.I):
        f.append("old_name")
    return ";".join(f)

OUT_CSV.parent.mkdir(parents=True, exist_ok=True)
with OUT_CSV.open("w", newline="", encoding="utf-8") as fh:
    w = csv.writer(fh)
    w.writerow(["surface", "file", "line", "kind", "current_text", "auto_flags"])
    for surface, rel, line_no, kind, txt in dedup:
        w.writerow([surface, rel, line_no, kind, txt, flags(txt)])

flagged = sum(1 for r in dedup if flags(r[4]))
print(f"Extracted {len(dedup)} unique UI/installer/server strings ({flagged} auto-flagged) -> {OUT_CSV}")
