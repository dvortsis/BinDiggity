#!/usr/bin/env python3
"""Static acceptance audit for an application using app-design-kit.

Stdlib-only Python 3.10+. Heuristic static gate covering what can be checked
without running a browser. Always pair with rendered, keyboard, and accessibility
verification from references/acceptance-checklist.md.

Checks (mode-aware: auto | react | css-only | tokens-only):
  - Shares strict receipt validation with `scaffold_kit.py`.
  - Required kit files exist for the active mode, including imported CSS files
    and React barrel (`index.ts`) dependencies (fails if no kit is found).
  - `STORAGE_PREFIX` in `<ui-dir>/skins.ts` is set and not default `"app"` (react).
  - `<ui-dir>/styles/index.css` preserves exact 11-file import order (react, css-only).
  - Each render entry file calls `applyAppearanceToDocument(` before render and
    imports `<ui-dir>/styles/index.css` exactly once before other `.css` files
    (supports optional semicolons; resolves relative paths).
  - Flags `<AppShell` + `<ContextMenuHost`/`<Tooltips` co-occurrence as a warning
    (since mutually exclusive branches can share one file).
  - Exempts only manifest-verified upstream files; locally modified/added files inside
    `<ui-dir>` are audited for sample leakage, wording, skin branching, and NEW
    hardcoded color literals (comparing modified upstream files against baseline colors).
  - No skin-ID branching (`skin === ...`, qualified `appearance.skin`, reversed equality,
    `switch (skin) { case "...": }`).
  - No `"Discard"` in UI string literals or multiline JSX text nodes (ignores JS identifiers).
  - Mandatory WCAG 2.x contrast check via `check_contrast.py`.
"""
from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import re
import sys
from collections import Counter
from pathlib import Path
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
SKILL_ROOT = SCRIPT_DIR.parents[0]
MANIFEST_PATH = SKILL_ROOT / "assets" / "kit-manifest.json"
ASSETS_UI = SKILL_ROOT / "assets" / "ui"
RECEIPT_NAME = ".app-design-kit.json"

CODE_EXTS = {".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".vue", ".svelte"}
STYLE_EXTS = {".css", ".scss", ".less"}
SKIP_DIRS = {
    "node_modules", "dist", "build", ".git", "__pycache__",
    ".next", ".vite", "coverage", ".agents", ".claude", ".codex", ".gemini",
}

SKIN_IDS = ("modern", "retro-90s", "minimalistic", "retro-futuristic", "futuristic")
_SKIN_GROUP = "(?:" + "|".join(re.escape(s) for s in SKIN_IDS) + ")"
_SKIN_EXPR = r"(?:[A-Za-z_][A-Za-z0-9_]*\.)*(?:skin|skinId|data-skin)"
SKIN_BRANCH_RE = re.compile(
    rf"""{_SKIN_EXPR}\s*(?:===?|!==?)\s*['"]{_SKIN_GROUP}['"]"""
    rf"""|['"]{_SKIN_GROUP}['"]\s*(?:===?|!==?)\s*{_SKIN_EXPR}\b"""
)
SKIN_SWITCH_RE = re.compile(r"\bswitch\s*\([^)]*\b(?:skin|skinId)\b[^)]*\)\s*\{")
SKIN_CASE_RE = re.compile(rf"""\bcase\s+['"]{_SKIN_GROUP}['"]\s*:""")

COLOR_LITERAL_RE = re.compile(
    r"(?<![A-Za-z0-9_-])(?:#(?:[0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\b|(?:rgba?|hsla?)\s*\([^)]*\))"
)
DISCARD_WORD_RE = re.compile(r"\bdiscard\b", re.IGNORECASE)
STRING_LITERAL_RE = re.compile(r""""((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|`((?:\\.|[^`\\])*)`""")
JSX_TEXT_RE = re.compile(r">([^<>{]+)<", re.DOTALL)
YOUR_APP_RE = re.compile(r"\bYour App\b")
SAMPLE_REF_RE = re.compile(r"(?:sample/brand|sample/data|sample\.css)")
CSS_IMPORT_RE = re.compile(r"""@import\s+['"]\.\/([^'"]+)['"]\s*;?""")
SIDE_EFFECT_CSS_IMPORT_RE = re.compile(r"""^\s*import\s+['"]([^'"]+\.css)['"]\s*;?\s*$""", re.MULTILINE)
TS_REL_IMPORT_RE = re.compile(r"""(?:from|import)\s+['"](\.[^'"]+)['"]""")
CORE_BARREL_EXPORTS = (
    "./skins",
    "./palettes",
    "./components/AppShell",
    "./components/AppearanceSettings",
    "./components/LongList",
    "./components/RuleBuilder",
)
STORAGE_PREFIX_RE = re.compile(r"""^export\s+const\s+STORAGE_PREFIX\s*=\s*['"]([^'"]*)['"]\s*;""", re.MULTILINE)
APPLY_CALL_RE = re.compile(r"applyAppearanceToDocument\s*\(")
RENDER_CALL_RE = re.compile(r"(?:createRoot|hydrateRoot|ReactDOM\.render)\s*\(")
COLOR_ALLOW_UI_REL = {
    "skins.ts",
    "palettes.ts",
    "styles/tokens.css",
    "styles/skins.css",
    "styles/home.css",
}


def _load_sibling(filename: str, mod_name: str):
    spec = importlib.util.spec_from_file_location(mod_name, SCRIPT_DIR / filename)
    mod = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(mod)
    return mod


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _strip_comments(text: str, ext: str) -> str:
    out: list[str] = []
    i = 0
    n = len(text)
    in_str: str | None = None
    is_css = ext in STYLE_EXTS
    while i < n:
        ch = text[i]
        if in_str:
            out.append(ch)
            if ch == "\\" and i + 1 < n:
                out.append(text[i + 1])
                i += 2
                continue
            if ch == in_str:
                in_str = None
            i += 1
            continue
        if ch in ('"', "'") or (not is_css and ch == "`"):
            in_str = ch
            out.append(ch)
            i += 1
            continue
        if not is_css and ch == "/" and i + 1 < n and text[i + 1] == "/":
            while i < n and text[i] != "\n":
                i += 1
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            end = text.find("*/", i + 2)
            if end == -1:
                break
            out.extend("\n" for c in text[i:end + 2] if c == "\n")
            i = end + 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def _is_under(path: Path, parent: Path) -> bool:
    try:
        path.resolve().relative_to(parent.resolve())
        return True
    except ValueError:
        return False


def _iter_app_files(app_root: Path):
    for p in sorted(app_root.rglob("*")):
        if not p.is_file():
            continue
        parts = p.relative_to(app_root).parts
        if any(part in SKIP_DIRS or part.startswith(".app-design-kit-backup-") for part in parts):
            continue
        if p.suffix.lower() in (CODE_EXTS | STYLE_EXTS | {".html"}):
            yield p


def _finding(check: str, severity: str, path: str, message: str, line: int | None = None) -> dict[str, Any]:
    item: dict[str, Any] = {"check": check, "severity": severity, "path": path, "message": message}
    if line is not None:
        item["line"] = line
    return item


def _find_discard_lines(stripped: str, ext: str) -> list[int]:
    """Return 1-based line numbers containing 'discard' in UI strings/JSX/HTML text."""
    lines_hit: set[int] = set()
    if ext == ".html":
        for lineno, line in enumerate(stripped.splitlines(), 1):
            if DISCARD_WORD_RE.search(line):
                lines_hit.add(lineno)
        return sorted(lines_hit)

    for lineno, line in enumerate(stripped.splitlines(), 1):
        if re.match(r"^\s*(?:import|export)\b.*\bfrom\b", line):
            continue
        for m in STRING_LITERAL_RE.finditer(line):
            content = m.group(1) or m.group(2) or m.group(3) or ""
            if DISCARD_WORD_RE.search(content):
                lines_hit.add(lineno)

    # Scan JSX text nodes across newlines so multiline `<button>\nDiscard\n</button>` is caught.
    for m in JSX_TEXT_RE.finditer(stripped):
        text = m.group(1)
        if DISCARD_WORD_RE.search(text):
            offset = m.start(1) + DISCARD_WORD_RE.search(text).start()  # type: ignore[union-attr]
            lineno = stripped.count("\n", 0, offset) + 1
            lines_hit.add(lineno)
    return sorted(lines_hit)


def _find_skin_branch_lines(stripped: str) -> list[int]:
    hits: set[int] = set()
    for m in SKIN_BRANCH_RE.finditer(stripped):
        hits.add(stripped.count("\n", 0, m.start()) + 1)
    # Only flag `case "<skin>":` inside a `switch (...)` whose expression references skin/skinId.
    for m in SKIN_SWITCH_RE.finditer(stripped):
        brace = m.end() - 1
        depth = 0
        i = brace
        while i < len(stripped):
            if stripped[i] == "{":
                depth += 1
            elif stripped[i] == "}":
                depth -= 1
                if depth == 0:
                    block = stripped[brace:i + 1]
                    for cm in SKIN_CASE_RE.finditer(block):
                        hits.add(stripped.count("\n", 0, brace + cm.start()) + 1)
                    break
            i += 1
    return sorted(hits)


def _detect_mode(requested: str, ui_dir: Path, tokens_arg: Path | None, manifest: dict[str, Any], scaffold_mod, findings: list[dict[str, Any]]) -> tuple[str | None, dict[str, Any] | None]:
    receipt_path = ui_dir / RECEIPT_NAME
    receipt: dict[str, Any] | None = None
    if receipt_path.exists() or receipt_path.is_dir():
        try:
            receipt = scaffold_mod._read_receipt(ui_dir, manifest)
            if receipt is not None and requested == "auto":
                return receipt["mode"], receipt
        except (ValueError, OSError, json.JSONDecodeError) as exc:
            findings.append(_finding("receipt", "error", str(receipt_path), f"Invalid kit receipt: {exc}"))
            if requested == "auto":
                return None, None

    if requested != "auto":
        return requested, receipt
    if (ui_dir / "skins.ts").is_file() and (ui_dir / "palettes.ts").is_file():
        return "react", receipt
    if (ui_dir / "styles" / "index.css").is_file() and (ui_dir / "tokens.json").is_file():
        return "css-only", receipt
    if tokens_arg is not None or (ui_dir / "tokens.json").is_file():
        return "tokens-only", receipt
    return None, receipt


def _is_verified_upstream_ui_file(path: Path, ui_dir: Path, manifest: dict[str, Any]) -> bool:
    rel = path.relative_to(ui_dir).as_posix()
    expected = manifest["files"].get(f"ui/{rel}")
    if expected is None:
        return False
    raw = path.read_bytes()
    if _sha256_bytes(raw) == expected:
        return True
    if rel == "skins.ts":
        upstream_skins = ASSETS_UI / "skins.ts"
        if upstream_skins.is_file():
            norm_local = STORAGE_PREFIX_RE.sub('export const STORAGE_PREFIX = "__NORM__";', raw.decode("utf-8", errors="replace"))
            norm_up = STORAGE_PREFIX_RE.sub('export const STORAGE_PREFIX = "__NORM__";', upstream_skins.read_text(encoding="utf-8"))
            return norm_local == norm_up
    return False


def _resolve_ts_module(base: Path, rel_spec: str) -> Path | None:
    target = base / rel_spec
    if target.is_file():
        return target
    for ext in (".ts", ".tsx", ".js", ".jsx"):
        cand = target.with_suffix(ext) if not target.suffix else Path(str(target) + ext)
        if cand.is_file():
            return cand
    for idx in ("index.ts", "index.tsx"):
        cand = target / idx
        if cand.is_file():
            return cand
    return None


def _check_transitive_barrel_deps(barrel: Path, ui_dir: Path, findings: list[dict[str, Any]]) -> None:
    """Recursively verify every relative TS/JS dependency reachable from ui/index.ts."""
    btext = _strip_comments(barrel.read_text(encoding="utf-8", errors="replace"), ".ts")
    direct = set(TS_REL_IMPORT_RE.findall(btext))
    for required in CORE_BARREL_EXPORTS:
        if required not in direct:
            findings.append(_finding("kit-missing", "error", str(barrel), f"Barrel index.ts missing core export: {required}"))

    visited: set[Path] = set()
    stack: list[Path] = [barrel.resolve()]
    while stack:
        cur = stack.pop()
        if cur in visited or not cur.is_file():
            continue
        visited.add(cur)
        if cur.suffix.lower() not in CODE_EXTS:
            continue
        text = _strip_comments(cur.read_text(encoding="utf-8", errors="replace"), cur.suffix.lower())
        for spec in TS_REL_IMPORT_RE.findall(text):
            if spec.endswith(".css"):
                continue
            resolved = _resolve_ts_module(cur.parent, spec)
            if resolved is None:
                rel_cur = cur.relative_to(ui_dir).as_posix() if _is_under(cur, ui_dir) else str(cur)
                findings.append(_finding("kit-missing", "error", rel_cur, f"Missing relative module imported by kit: {spec}"))
            elif _is_under(resolved, ui_dir):
                stack.append(resolved.resolve())


def _check_required_files(mode: str | None, ui_dir: Path, tokens_arg: Path | None, manifest: dict[str, Any], receipt: dict[str, Any] | None, findings: list[dict[str, Any]]) -> None:
    if mode is None:
        findings.append(_finding(
            "kit-missing", "error", str(ui_dir),
            "No app-design-kit installation detected. Pass --mode react|css-only|tokens-only and --ui-dir/--tokens."
        ))
        return

    if mode == "react":
        for rel in ("index.ts", "skins.ts", "palettes.ts", "styles/index.css"):
            if not (ui_dir / rel).is_file():
                findings.append(_finding("kit-missing", "error", str(ui_dir / rel), f"Required react kit file missing: {rel}"))
        barrel = ui_dir / "index.ts"
        if barrel.is_file():
            _check_transitive_barrel_deps(barrel, ui_dir, findings)
        skins_ts = ui_dir / "skins.ts"
        if skins_ts.is_file():
            text = skins_ts.read_text(encoding="utf-8", errors="replace")
            m = STORAGE_PREFIX_RE.search(text)
            if not m:
                findings.append(_finding("storage-prefix", "error", str(skins_ts), "Missing STORAGE_PREFIX declaration."))
            elif m.group(1) == "app" or not m.group(1).strip():
                findings.append(_finding(
                    "storage-prefix", "error", str(skins_ts),
                    f"STORAGE_PREFIX is still {m.group(1)!r}; set it to a short unique name for this app."
                ))
            elif receipt is not None and receipt.get("prefix") and m.group(1) != receipt.get("prefix"):
                findings.append(_finding(
                    "storage-prefix", "error", str(skins_ts),
                    f"STORAGE_PREFIX drift: receipt records {receipt.get('prefix')!r} but skins.ts has {m.group(1)!r}."
                ))
    elif mode == "css-only":
        for rel in ("styles/index.css", "tokens.json"):
            if not (ui_dir / rel).is_file():
                findings.append(_finding("kit-missing", "error", str(ui_dir / rel), f"Required css-only kit file missing: {rel}"))
    elif mode == "tokens-only":
        tok = tokens_arg if tokens_arg is not None else (ui_dir / "tokens.json")
        if not tok.is_file():
            findings.append(_finding("kit-missing", "error", str(tok), "Required tokens.json missing for tokens-only mode."))

    if mode in ("react", "css-only"):
        styles_dir = ui_dir / "styles"
        index_css = styles_dir / "index.css"
        if index_css.is_file():
            text = _strip_comments(index_css.read_text(encoding="utf-8", errors="replace"), ".css")
            imports = CSS_IMPORT_RE.findall(text)
            if imports != manifest["cssImportOrder"]:
                findings.append(_finding(
                    "css-import-order", "error", str(index_css),
                    f"CSS import order mismatch. Expected {manifest['cssImportOrder']}, got {imports}."
                ))
            for css_rel in manifest["cssImportOrder"]:
                if not (styles_dir / css_rel).is_file():
                    findings.append(_finding("kit-missing", "error", str(styles_dir / css_rel), f"Imported stylesheet missing: styles/{css_rel}"))


def _check_entries(app_root: Path, ui_dir: Path, mode: str, explicit_entries: list[Path], findings: list[dict[str, Any]]) -> None:
    if mode != "react":
        return
    if explicit_entries:
        candidates = []
        for entry in explicit_entries:
            p = entry if entry.is_absolute() else (app_root / entry)
            if not p.is_file():
                findings.append(_finding("pre-render-init", "error", str(entry), "Explicit --entry file does not exist."))
            else:
                candidates.append(p.resolve())
    else:
        candidates = []
        for p in _iter_app_files(app_root):
            if _is_under(p, ui_dir) or p.suffix.lower() not in CODE_EXTS:
                continue
            stripped = _strip_comments(p.read_text(encoding="utf-8", errors="replace"), p.suffix.lower())
            if RENDER_CALL_RE.search(stripped):
                candidates.append(p)

    if not candidates:
        findings.append(_finding(
            "pre-render-init", "warning", str(app_root),
            "No render entry detected (heuristic). Pass --entry <path> to verify pre-render init and CSS import order."
        ))
        return

    expected_css = (ui_dir / "styles" / "index.css").resolve()
    for entry in candidates:
        rel = entry.relative_to(app_root).as_posix() if _is_under(entry, app_root) else str(entry)
        text = _strip_comments(entry.read_text(encoding="utf-8", errors="replace"), entry.suffix.lower())
        am = APPLY_CALL_RE.search(text)
        rm = RENDER_CALL_RE.search(text)
        if not rm:
            findings.append(_finding(
                "pre-render-init", "warning", rel,
                "Explicit --entry contains no recognized render call (createRoot/hydrateRoot/ReactDOM.render)."
            ))
        if not am:
            findings.append(_finding(
                "pre-render-init", "error", rel,
                "Render entry does not call applyAppearanceToDocument(...) before rendering (color flash risk)."
            ))
        elif rm and am.start() > rm.start():
            findings.append(_finding(
                "pre-render-init", "error", rel,
                "applyAppearanceToDocument() appears after root render; call it before rendering."
            ))

        css_imports = SIDE_EFFECT_CSS_IMPORT_RE.findall(text)
        kit_indices: list[int] = []
        for i, imp in enumerate(css_imports):
            if imp.startswith("."):
                resolved = (entry.parent / imp).resolve()
                if resolved == expected_css:
                    kit_indices.append(i)
        if not kit_indices:
            findings.append(_finding(
                "entry-css-import", "error", rel,
                "Entry does not import the kit's styles/index.css."
            ))
        else:
            if len(kit_indices) > 1:
                findings.append(_finding(
                    "entry-css-import", "error", rel,
                    f"Entry imports styles/index.css {len(kit_indices)} times; import it exactly once."
                ))
            if kit_indices[0] > 0:
                findings.append(_finding(
                    "entry-css-import", "error", rel,
                    f"styles/index.css must be imported before app CSS ({css_imports[0]!r} precedes it)."
                ))


def _check_sources(app_root: Path, ui_dir: Path, manifest: dict[str, Any], scopes: list[Path], explicit_entries: list[Path], findings: list[dict[str, Any]]) -> None:
    scoped_roots = [(s if s.is_absolute() else app_root / s).resolve() for s in scopes]
    entry_set = {(e if e.is_absolute() else app_root / e).resolve() for e in explicit_entries}
    for p in _iter_app_files(app_root):
        in_ui = ui_dir.is_dir() and _is_under(p, ui_dir)
        if scoped_roots and not in_ui and p.resolve() not in entry_set and not any(_is_under(p, sr) or p.resolve() == sr for sr in scoped_roots):
            continue
        rel = p.relative_to(app_root).as_posix()
        ext = p.suffix.lower()
        if in_ui and _is_verified_upstream_ui_file(p, ui_dir, manifest):
            continue

        raw = p.read_text(encoding="utf-8", errors="replace")
        stripped = _strip_comments(raw, ext)

        # Sample leakage check (applies to app files AND modified/added files inside ui_dir)
        for lineno, line in enumerate(stripped.splitlines(), 1):
            if YOUR_APP_RE.search(line):
                findings.append(_finding("sample-leak", "error", rel, "Leftover placeholder 'Your App'.", lineno))
            if SAMPLE_REF_RE.search(line):
                findings.append(_finding("sample-leak", "error", rel, "Reference to sample kit asset/data.", lineno))

        ui_rel = p.relative_to(ui_dir).as_posix() if in_ui else None
        allow_colors = ui_rel in COLOR_ALLOW_UI_REL
        if not allow_colors:
            baseline_counts: Counter[str] = Counter()
            if in_ui and ui_rel is not None and f"ui/{ui_rel}" in manifest["files"]:
                up_file = ASSETS_UI / ui_rel
                if up_file.is_file():
                    up_stripped = _strip_comments(up_file.read_text(encoding="utf-8"), ext)
                    baseline_counts = Counter(COLOR_LITERAL_RE.findall(up_stripped))
            # Match across the full stripped file so multiline rgb(\n...\n) is caught!
            seen_lines: set[int] = set()
            for cm in COLOR_LITERAL_RE.finditer(stripped):
                lit = cm.group(0)
                if baseline_counts[lit] > 0:
                    baseline_counts[lit] -= 1
                    continue
                lineno = stripped.count("\n", 0, cm.start()) + 1
                if lineno in seen_lines:
                    continue
                seen_lines.add(lineno)
                snippet = " ".join(lit.splitlines()).strip()[:100]
                findings.append(_finding(
                    "hardcoded-color", "error", rel,
                    f"Hardcoded color literal outside allowlisted token/skin-art files: {snippet}", lineno
                ))

        if ext in CODE_EXTS:
            for lineno in _find_skin_branch_lines(stripped):
                findings.append(_finding(
                    "skin-branch", "error", rel,
                    "Skin-ID branch in component (skins must be CSS only).", lineno
                ))
            if "<AppShell" in stripped and ("<ContextMenuHost" in stripped or "<Tooltips" in stripped):
                findings.append(_finding(
                    "duplicate-host", "warning", rel,
                    "File contains both <AppShell and <ContextMenuHost/<Tooltips (verify they are mutually exclusive branches; AppShell mounts them itself)."
                ))

        if ext in (CODE_EXTS | {".html"}):
            for lineno in _find_discard_lines(stripped, ext):
                findings.append(_finding(
                    "wording-discard", "error", rel,
                    "Found 'Discard' in UI text; use Delete, Remove, Clear, Deselect, Undo changes, Cancel, or Dismiss.",
                    lineno,
                ))


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, required=True, help="Root directory of the target application.")
    parser.add_argument("--ui-dir", type=Path, help="Kit directory inside app (default: <app>/src/ui).")
    parser.add_argument("--tokens", type=Path, help="Optional tokens.json path for contrast checking.")
    parser.add_argument("--mode", choices=("auto", "react", "css-only", "tokens-only"), default="auto")
    parser.add_argument("--entry", type=Path, action="append", default=[], help="Explicit React entry file (repeatable).")
    parser.add_argument("--scope", type=Path, action="append", default=[], help="Limit source audit to specified file/dir(s) plus ui-dir (for incremental migrations).")
    parser.add_argument("--json", action="store_true", help="Emit JSON output.")
    args = parser.parse_args(argv)

    try:
        app_root = args.app.resolve()
        if not app_root.is_dir():
            raise ValueError(f"Expected application directory: {app_root}")
        ui_dir = (args.ui_dir.resolve() if args.ui_dir else (app_root / "src" / "ui").resolve())
        scaffold_mod = _load_sibling("scaffold_kit.py", "scaffold_kit")
        contrast_mod = _load_sibling("check_contrast.py", "check_contrast")
        manifest = scaffold_mod.load_manifest()
        findings: list[dict[str, Any]] = []

        mode, receipt = _detect_mode(args.mode, ui_dir, args.tokens, manifest, scaffold_mod, findings)
        _check_required_files(mode, ui_dir, args.tokens, manifest, receipt, findings)
        if mode is not None:
            _check_entries(app_root, ui_dir, mode, args.entry, findings)
        _check_sources(app_root, ui_dir, manifest, args.scope, args.entry, findings)
        if args.scope:
            findings.append(_finding(
                "scoped-audit", "warning", str(app_root),
                "Incremental --scope audit ran. Run without --scope for final full-application migration acceptance."
            ))

        contrast_report: dict[str, Any] | None = None
        if mode is not None:
            try:
                if args.tokens is not None:
                    contrast_report = contrast_mod.check_data(contrast_mod.load_from_tokens_json(args.tokens))
                elif mode == "react" and (ui_dir / "skins.ts").is_file() and (ui_dir / "palettes.ts").is_file():
                    contrast_report = contrast_mod.check_data(contrast_mod.load_from_ts(ui_dir))
                elif mode in ("css-only", "tokens-only") and (ui_dir / "tokens.json").is_file():
                    contrast_report = contrast_mod.check_data(contrast_mod.load_from_tokens_json(ui_dir / "tokens.json"))
                else:
                    findings.append(_finding("contrast-missing", "error", str(ui_dir), "Mandatory contrast source is missing."))
            except (ValueError, KeyError, TypeError, json.JSONDecodeError) as exc:
                findings.append(_finding("contrast-parse", "error", str(ui_dir), f"Could not parse color definitions: {exc}"))

        if contrast_report is not None and not contrast_report["ok"]:
            for fault in contrast_report["faults"]:
                findings.append(_finding(
                    "contrast", "error", fault["set"],
                    f"Contrast fault {fault['pair']}: ratio={fault['ratio']} required={fault['required']}"
                ))

        errors = [f for f in findings if f["severity"] == "error"]
        warnings = [f for f in findings if f["severity"] == "warning"]
        result = {
            "ok": len(errors) == 0,
            "mode": mode,
            "heuristic": True,
            "app": str(app_root),
            "uiDir": str(ui_dir),
            "errorCount": len(errors),
            "warningCount": len(warnings),
            "contrast": contrast_report,
            "findings": findings,
            "manualChecksPending": [
                "Visual check across all 5 skins (light + dark) + 2 cross-skin curated palettes",
                "Responsive check at 320, 390, 768, 1440x800, 2250 px with details open/closed",
                "Keyboard-only flow, focus return, Ctrl+K, /, ?, Alt+1..9, Esc, reduced motion, forced colors",
                "Loading/slow/empty/no-match/error/stale-error/offline states and real-data integrity",
                "100 ms interaction responsiveness and automated accessibility audit (e.g., axe)",
            ],
        }

        if args.json:
            print(json.dumps(result, indent=2))
        else:
            for f in findings:
                loc = f"{f['path']}:{f['line']}" if "line" in f else f["path"]
                print(f"[{f['severity'].upper()}] ({f['check']}) {loc}: {f['message']}")
            if contrast_report is not None:
                print(
                    f"Contrast: {contrast_report['setsChecked']} sets checked, "
                    f"{contrast_report['faultCount']} faults."
                )
            print(f"Static audit (mode={mode}, heuristic): {len(errors)} errors, {len(warnings)} warnings.")
            print("Note: Heuristic static checks do not prove rendered visual, keyboard, or runtime fidelity.")
        return 0 if result["ok"] else 1
    except (ValueError, OSError, json.JSONDecodeError) as exc:
        if args.json:
            print(json.dumps({"ok": False, "error": str(exc)}))
        else:
            print(f"ERROR: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
