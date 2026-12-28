#!/usr/bin/env python3
"""Check WCAG 2.x contrast for app-design-kit skins/palettes and export tokens.json.

Stdlib-only Python 3.10+. Works directly against:
  - A kit directory containing `skins.ts` + `palettes.ts` (e.g., `src/ui` or `assets/ui`), OR
  - A `tokens.json` file.

Replicates upstream `tools/check-contrast.mjs` exactly:
  - 8 text pairs >= 4.5:1 (unrounded): text/bg, text/surface, text/surfaceAlt,
    muted/surface, accentText/accent, danger/surface, success/surface, warning/surface.
  - Control border fallback >= 3.0:1: max(contrast(border, surface), contrast(muted, surface)).
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys
import tempfile
from pathlib import Path
from typing import Any

SKILL_ROOT = Path(__file__).resolve().parents[1]
DEFAULT_UI_DIR = SKILL_ROOT / "assets" / "ui"
DEFAULT_TOKENS = SKILL_ROOT / "assets" / "tokens.json"

TEXT_PAIRS: tuple[tuple[str, str], ...] = (
    ("text", "bg"),
    ("text", "surface"),
    ("text", "surfaceAlt"),
    ("muted", "surface"),
    ("accentText", "accent"),
    ("danger", "surface"),
    ("success", "surface"),
    ("warning", "surface"),
)
REQUIRED_TOKENS: tuple[str, ...] = (
    "bg", "surface", "surfaceAlt", "border", "text", "muted",
    "accent", "accentText", "danger", "success", "warning",
)
PALETTE_ARG_ORDER: tuple[str, ...] = (
    "bg", "surface", "surfaceAlt", "border", "text", "muted",
    "accent", "accentText", "danger",
)
HEX_RE = re.compile(r"^#[0-9a-fA-F]{6}$")


def _strip_ts_comments(text: str) -> str:
    """Remove // and /* */ comments while preserving quoted string literals."""
    out: list[str] = []
    i = 0
    n = len(text)
    in_str: str | None = None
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
        if ch in ('"', "'", "`"):
            in_str = ch
            out.append(ch)
            i += 1
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "/":
            while i < n and text[i] != "\n":
                i += 1
            continue
        if ch == "/" and i + 1 < n and text[i + 1] == "*":
            end = text.find("*/", i + 2)
            if end == -1:
                raise ValueError("Unterminated block comment in TypeScript source.")
            out.extend("\n" for c in text[i:end + 2] if c == "\n")
            i = end + 2
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def _find_matching(text: str, start: int, open_ch: str, close_ch: str) -> int:
    """Return index of matching close_ch starting at open_ch, respecting strings."""
    if text[start] != open_ch:
        raise ValueError(f"Expected {open_ch!r} at index {start}")
    depth = 0
    i = start
    n = len(text)
    in_str: str | None = None
    while i < n:
        ch = text[i]
        if in_str:
            if ch == "\\" and i + 1 < n:
                i += 2
                continue
            if ch == in_str:
                in_str = None
            i += 1
            continue
        if ch in ('"', "'", "`"):
            in_str = ch
        elif ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return i
        i += 1
    raise ValueError(f"Unmatched {open_ch!r} starting at index {start}")


def _extract_array_block(text: str, const_name: str) -> str:
    m = re.search(rf"\bexport\s+const\s+{re.escape(const_name)}\b[^=]*=\s*\[", text)
    if not m:
        raise ValueError(f"Could not find `export const {const_name} = [...]`")
    bracket_start = m.end() - 1
    bracket_end = _find_matching(text, bracket_start, "[", "]")
    return text[bracket_start + 1:bracket_end]


def _extract_object_block(text: str, key_pattern: str) -> str:
    m = re.search(key_pattern + r"\s*:\s*\{", text)
    if not m:
        raise ValueError(f"Could not find object literal matching {key_pattern!r}")
    brace_start = m.end() - 1
    brace_end = _find_matching(text, brace_start, "{", "}")
    return text[brace_start + 1:brace_end]


def _split_top_level_objects(array_body: str) -> list[str]:
    """Extract top-level `{...}` items and reject unexpected non-comma tokens."""
    objs: list[str] = []
    i = 0
    n = len(array_body)
    while i < n:
        ch = array_body[i]
        if ch.isspace() or ch == ",":
            i += 1
            continue
        if ch == "{":
            end = _find_matching(array_body, i, "{", "}")
            objs.append(array_body[i + 1:end])
            i = end + 1
            continue
        snippet = array_body[i:i + 40].strip()
        raise ValueError(f"Unsupported entry in SKINS array near: {snippet!r}")
    return objs


def _parse_string_prop(obj_body: str, prop: str) -> str:
    m = re.search(rf"\b{re.escape(prop)}\s*:\s*(['\"])((?:\\.|(?!\1).)*)\1", obj_body)
    if not m:
        raise ValueError(f"Missing string property {prop!r}")
    quote, val = m.group(1), m.group(2)
    if quote == '"':
        return json.loads(f'"{val}"')
    return val.replace("\\'", "'").replace("\\\\", "\\")


def _parse_hex_map(obj_body: str, label: str = "tokens") -> dict[str, str]:
    """Parse strictly `key: "#rrggbb"` pairs and reject spreads or unsupported expressions."""
    pattern = re.compile(r"\b([A-Za-z_][A-Za-z0-9_]*)\s*:\s*['\"](#[0-9a-fA-F]{6})['\"]")
    result: dict[str, str] = {}
    for m in pattern.finditer(obj_body):
        result[m.group(1)] = m.group(2)
    remainder = pattern.sub("", obj_body)
    remainder = re.sub(r"[,\s]+", "", remainder)
    if remainder:
        raise ValueError(f"{label}: unsupported token object syntax near {remainder[:40]!r}")
    return result


def _parse_ts_string_record(text: str, const_name: str) -> dict[str, str]:
    m = re.search(rf"\bexport\s+const\s+{re.escape(const_name)}\b[^=]*=\s*\{{", text)
    if not m:
        raise ValueError(f"Could not find `export const {const_name} = {{...}}`")
    start = m.end() - 1
    end = _find_matching(text, start, "{", "}")
    body = text[start + 1:end]
    result: dict[str, str] = {}
    for match in re.finditer(r"(?:(['\"])([^'\"]+)\1|\b([A-Za-z_][A-Za-z0-9_]*))\s*:\s*(['\"])([^'\"]+)\4", body):
        key = match.group(2) if match.group(2) is not None else match.group(3)
        result[key] = match.group(5)
    return result


def _parse_font_scales(text: str) -> dict[str, float | int]:
    m = re.search(r"\bexport\s+const\s+FONT_SCALES\b[^=]*=\s*\{", text)
    if not m:
        raise ValueError("Could not find `export const FONT_SCALES = {...}`")
    start = m.end() - 1
    end = _find_matching(text, start, "{", "}")
    body = text[start + 1:end]
    out: dict[str, float | int] = {}
    for match in re.finditer(r"['\"]([^'\"]+)['\"]\s*:\s*([0-9]+(?:\.[0-9]+)?)", body):
        raw = match.group(2)
        out[match.group(1)] = float(raw) if "." in raw else int(raw)
    return out


def _validate_tokens_dict(obj: Any, label: str) -> dict[str, str]:
    if not isinstance(obj, dict):
        raise ValueError(f"{label}: expected tokens object, got {type(obj).__name__}")
    missing = [k for k in REQUIRED_TOKENS if k not in obj]
    if missing:
        raise ValueError(f"{label}: missing tokens: {', '.join(missing)}")
    out: dict[str, str] = {}
    for k in REQUIRED_TOKENS:
        val = obj[k]
        if not isinstance(val, str) or not HEX_RE.fullmatch(val):
            raise ValueError(f"{label}.{k}: expected #rrggbb color, got {val!r}")
        out[k] = val
    return out


def validate_data_schema(data: Any, require_settings: bool = False) -> dict[str, Any]:
    """Validate full skins/palettes schema and reject empty arrays or duplicate IDs."""
    if not isinstance(data, dict):
        raise ValueError("Expected top-level JSON object.")
    skins_raw = data.get("skins")
    palettes_raw = data.get("palettes")
    if not isinstance(skins_raw, list) or not skins_raw:
        raise ValueError("Expected non-empty 'skins' array.")
    if not isinstance(palettes_raw, list) or not palettes_raw:
        raise ValueError("Expected non-empty 'palettes' array.")
    if require_settings:
        density = data.get("density")
        expected_density = {"compact", "comfortable", "spacious"}
        if not isinstance(density, dict) or set(density.keys()) != expected_density:
            raise ValueError(f"Expected 'density' with exact keys {sorted(expected_density)}.")
        for k, v in density.items():
            if not isinstance(v, str) or not re.fullmatch(r"\d+(?:\.\d+)?(?:px|rem|em)", v.strip()):
                raise ValueError(f"density.{k}: expected CSS length string (e.g. '0.35rem'), got {v!r}")
        font_scale = data.get("fontScale")
        expected_scales = {"90", "100", "112", "125"}
        if not isinstance(font_scale, dict) or set(font_scale.keys()) != expected_scales:
            raise ValueError(f"Expected 'fontScale' with exact keys {sorted(expected_scales)}.")
        for k, v in font_scale.items():
            if isinstance(v, bool) or not isinstance(v, (int, float)) or v <= 0 or v != v or v == float("inf"):
                raise ValueError(f"fontScale.{k}: expected finite positive number, got {v!r}")

    skins_seen: set[str] = set()
    skins_out: list[dict[str, Any]] = []
    for idx, skin in enumerate(skins_raw):
        if not isinstance(skin, dict):
            raise ValueError(f"skins[{idx}]: expected object.")
        skin_id = skin.get("id")
        if not isinstance(skin_id, str) or not skin_id.strip():
            raise ValueError(f"skins[{idx}].id: expected non-empty string.")
        if skin_id in skins_seen:
            raise ValueError(f"Duplicate skin id: {skin_id!r}")
        skins_seen.add(skin_id)
        entry = dict(skin)
        entry["light"] = _validate_tokens_dict(skin.get("light"), f"skin {skin_id!r} light")
        entry["dark"] = _validate_tokens_dict(skin.get("dark"), f"skin {skin_id!r} dark")
        skins_out.append(entry)

    pal_seen: set[str] = set()
    pal_out: list[dict[str, Any]] = []
    for idx, pal in enumerate(palettes_raw):
        if not isinstance(pal, dict):
            raise ValueError(f"palettes[{idx}]: expected object.")
        pal_id = pal.get("id")
        if not isinstance(pal_id, str) or not pal_id.strip():
            raise ValueError(f"palettes[{idx}].id: expected non-empty string.")
        if pal_id in pal_seen:
            raise ValueError(f"Duplicate palette id: {pal_id!r}")
        pal_seen.add(pal_id)
        scheme = pal.get("scheme")
        if scheme not in ("light", "dark"):
            raise ValueError(f"palette {pal_id!r}.scheme: expected 'light' or 'dark', got {scheme!r}")
        entry = dict(pal)
        entry["tokens"] = _validate_tokens_dict(pal.get("tokens"), f"palette {pal_id!r}")
        pal_out.append(entry)

    result = dict(data)
    result["skins"] = skins_out
    result["palettes"] = pal_out
    return result


def load_from_ts(ui_dir: Path) -> dict[str, Any]:
    skins_path = ui_dir / "skins.ts"
    palettes_path = ui_dir / "palettes.ts"
    if not skins_path.is_file() or not palettes_path.is_file():
        raise ValueError(f"Expected skins.ts and palettes.ts under {ui_dir}")

    skins_src = _strip_ts_comments(skins_path.read_text(encoding="utf-8"))
    pal_src = _strip_ts_comments(palettes_path.read_text(encoding="utf-8"))

    font_scales = _parse_font_scales(skins_src)
    skins_body = _extract_array_block(skins_src, "SKINS")
    skins: list[dict[str, Any]] = []
    for obj in _split_top_level_objects(skins_body):
        skin_id = _parse_string_prop(obj, "id")
        name = _parse_string_prop(obj, "name")
        tagline = _parse_string_prop(obj, "tagline")
        description = _parse_string_prop(obj, "description")
        inspiration = _parse_string_prop(obj, "inspiration")
        light = _parse_hex_map(_extract_object_block(obj, r"\blight"), f"skin {skin_id!r}.light")
        dark = _parse_hex_map(_extract_object_block(obj, r"\bdark"), f"skin {skin_id!r}.dark")
        skins.append({
            "id": skin_id,
            "name": name,
            "tagline": tagline,
            "description": description,
            "inspiration": inspiration,
            "light": light,
            "dark": dark,
        })

    sf_m = re.search(r"\bexport\s+const\s+STATUS_FALLBACKS\b[^=]*=\s*\{", pal_src)
    if not sf_m:
        raise ValueError("Could not find `STATUS_FALLBACKS` in palettes.ts")
    sf_start = sf_m.end() - 1
    sf_end = _find_matching(pal_src, sf_start, "{", "}")
    sf_body = pal_src[sf_start + 1:sf_end]
    status_fallbacks = {
        "light": _parse_hex_map(_extract_object_block(sf_body, r"\blight"), "STATUS_FALLBACKS.light"),
        "dark": _parse_hex_map(_extract_object_block(sf_body, r"\bdark"), "STATUS_FALLBACKS.dark"),
    }
    for scheme in ("light", "dark"):
        for k in ("success", "warning"):
            if k not in status_fallbacks[scheme]:
                raise ValueError(f"STATUS_FALLBACKS.{scheme} missing {k!r}")

    density = _parse_ts_string_record(pal_src, "DENSITY_PADDING")
    pal_body = _extract_array_block(pal_src, "PALETTES")
    palettes: list[dict[str, Any]] = []
    pos = 0
    n = len(pal_body)
    while pos < n:
        if pal_body[pos].isspace() or pal_body[pos] == ",":
            pos += 1
            continue
        call = re.match(r"palette\s*\(", pal_body[pos:])
        if not call:
            snippet = pal_body[pos:pos + 40].strip()
            raise ValueError(f"Unsupported entry in PALETTES array near: {snippet!r}")
        paren_start = pos + call.end() - 1
        paren_end = _find_matching(pal_body, paren_start, "(", ")")
        args_raw = pal_body[paren_start + 1:paren_end]
        pos = paren_end + 1

        head_match = re.match(
            r"\s*(['\"])([^'\"]+)\1\s*,\s*(['\"])([^'\"]+)\3\s*,\s*(['\"])(light|dark)\5\s*,\s*\[",
            args_raw,
        )
        if not head_match:
            raise ValueError(f"Unrecognized palette(...) call: {args_raw.strip()[:80]}")
        pal_id = head_match.group(2)
        pal_name = head_match.group(4)
        scheme = head_match.group(6)
        arr_start = head_match.end() - 1
        arr_end = _find_matching(args_raw, arr_start, "[", "]")
        arr_inner = args_raw[arr_start + 1:arr_end]
        arr_items = re.findall(r"['\"](#[0-9a-fA-F]{6})['\"]", arr_inner)
        remainder = re.sub(r"['\"]#[0-9a-fA-F]{6}['\"]|,|\s+", "", arr_inner)
        if remainder:
            raise ValueError(f"Palette {pal_id!r} contains unrecognized color token near: {remainder[:40]!r}")
        if len(arr_items) != len(PALETTE_ARG_ORDER):
            raise ValueError(f"Palette {pal_id!r} expected {len(PALETTE_ARG_ORDER)} colors, got {len(arr_items)}")
        tokens = dict(zip(PALETTE_ARG_ORDER, arr_items))
        tokens["success"] = status_fallbacks[scheme]["success"]
        tokens["warning"] = status_fallbacks[scheme]["warning"]
        palettes.append({
            "id": pal_id,
            "name": pal_name,
            "scheme": scheme,
            "tokens": tokens,
        })

    return validate_data_schema({
        "skins": skins,
        "palettes": palettes,
        "density": density,
        "fontScale": font_scales,
    })


def load_from_tokens_json(path: Path) -> dict[str, Any]:
    raw = json.loads(path.read_text(encoding="utf-8"))
    return validate_data_schema(raw)


def _channel(value: int) -> float:
    c = value / 255.0
    return c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4


def luminance(hex_color: str) -> float:
    if not isinstance(hex_color, str) or not HEX_RE.fullmatch(hex_color):
        raise ValueError(f"Invalid #rrggbb color: {hex_color!r}")
    n = int(hex_color[1:], 16)
    return (
        0.2126 * _channel((n >> 16) & 0xFF)
        + 0.7152 * _channel((n >> 8) & 0xFF)
        + 0.0722 * _channel(n & 0xFF)
    )


def contrast_ratio(a: str, b: str) -> float:
    hi, lo = sorted((luminance(a), luminance(b)), reverse=True)
    return (hi + 0.05) / (lo + 0.05)


def check_data(data: dict[str, Any]) -> dict[str, Any]:
    validated = validate_data_schema(data)
    sets: list[tuple[str, dict[str, str]]] = []
    for skin in validated["skins"]:
        for scheme in ("light", "dark"):
            sets.append((f"{skin['id']} {scheme}", skin[scheme]))
    for palette in validated["palettes"]:
        sets.append((palette["id"], palette["tokens"]))

    faults: list[dict[str, Any]] = []
    lowest = float("inf")

    for name, tokens in sets:
        for fg, bg in TEXT_PAIRS:
            ratio = contrast_ratio(tokens[fg], tokens[bg])
            lowest = min(lowest, ratio)
            if ratio < 4.5:
                faults.append({
                    "set": name,
                    "pair": [fg, bg],
                    "ratio": ratio,
                    "required": 4.5,
                    "reason": "text_contrast",
                })
        border_ratio = contrast_ratio(tokens["border"], tokens["surface"])
        muted_ratio = contrast_ratio(tokens["muted"], tokens["surface"])
        frame = max(border_ratio, muted_ratio)
        if frame < 3.0:
            faults.append({
                "set": name,
                "pair": ["border|muted", "surface"],
                "ratio": frame,
                "required": 3.0,
                "reason": "control_border",
            })

    return {
        "ok": len(faults) == 0,
        "setsChecked": len(sets),
        "textPairsPerSet": len(TEXT_PAIRS),
        "lowestTextRatio": None if lowest == float("inf") else lowest,
        "faultCount": len(faults),
        "faults": faults,
    }


def _write_atomic(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=".tokens-", suffix=".tmp", delete=False) as tf:
            tmp_path = Path(tf.name)
            tf.write(data)
            tf.flush()
            os.fsync(tf.fileno())
        os.replace(tmp_path, path)
        tmp_path = None
    finally:
        if tmp_path is not None and tmp_path.exists():
            tmp_path.unlink(missing_ok=True)


def check_baseline_coverage(data: dict[str, Any]) -> None:
    """Require all baseline skin and palette IDs shipped with app-design-kit."""
    baseline = json.loads(DEFAULT_TOKENS.read_text(encoding="utf-8"))
    expected_skins = {s["id"] for s in baseline["skins"]}
    actual_skins = {s["id"] for s in data["skins"]}
    missing_skins = sorted(expected_skins - actual_skins)
    if missing_skins:
        raise ValueError(f"Missing baseline skin IDs: {', '.join(missing_skins)}")
    expected_palettes = {p["id"] for p in baseline["palettes"]}
    actual_palettes = {p["id"] for p in data["palettes"]}
    missing_palettes = sorted(expected_palettes - actual_palettes)
    if missing_palettes:
        raise ValueError(f"Missing baseline palette IDs: {', '.join(missing_palettes[:8])}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    src_group = parser.add_mutually_exclusive_group()
    src_group.add_argument("--ui-dir", type=Path, help="Directory containing skins.ts and palettes.ts.")
    src_group.add_argument("--tokens", type=Path, help="Path to tokens.json.")
    parser.add_argument("--export-tokens", type=Path, help="Atomically write validated tokens.json to PATH (LF).")
    parser.add_argument("--require-baseline", action="store_true", help="Also require all 5 baseline skins, 30 palettes, density, and fontScale.")
    parser.add_argument("--json", action="store_true", help="Emit JSON result.")
    args = parser.parse_args(argv)

    try:
        if args.tokens is not None:
            data = load_from_tokens_json(args.tokens)
            source_desc = str(args.tokens)
        else:
            ui_dir = args.ui_dir if args.ui_dir is not None else DEFAULT_UI_DIR
            data = load_from_ts(ui_dir)
            source_desc = str(ui_dir)

        if args.require_baseline or args.export_tokens is not None:
            validate_data_schema(data, require_settings=True)
        if args.require_baseline:
            check_baseline_coverage(data)

        report = check_data(data)
        report["source"] = source_desc

        if args.export_tokens is not None and report["ok"]:
            payload = (json.dumps(data, indent=2) + "\n").encode("utf-8")
            _write_atomic(args.export_tokens, payload)
            report["exportedTokens"] = str(args.export_tokens)
        elif args.export_tokens is not None and not report["ok"]:
            report["exportedTokens"] = None
            report["exportSkipped"] = "Contrast validation failed; refused to write invalid tokens.json."

        if args.json:
            print(json.dumps(report, indent=2))
        else:
            for f in report["faults"]:
                if f["reason"] == "text_contrast":
                    fg, bg = f["pair"]
                    print(f"{f['set']}: {fg} on {bg} is {f['ratio']:.2f}, and needs 4.5")
                elif f["reason"] == "control_border":
                    print(f"{f['set']}: no control border reaches 3 (best {f['ratio']:.2f})")
            lowest_str = f"{report['lowestTextRatio']:.2f}" if report["lowestTextRatio"] is not None else "n/a"
            print(
                f"{report['setsChecked']} sets of colors, {report['textPairsPerSet']} text pairs each. "
                f"Lowest ratio {lowest_str}. {report['faultCount']} faults."
            )
            if report.get("exportSkipped"):
                print(report["exportSkipped"], file=sys.stderr)
        return 0 if report["ok"] else 1
    except (ValueError, KeyError, TypeError, OSError, json.JSONDecodeError) as exc:
        if args.json:
            print(json.dumps({"ok": False, "error": str(exc)}))
        else:
            print(f"ERROR: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
