#!/usr/bin/env python3
"""Scaffold or safely upgrade app-design-kit assets in a target application.

Stdlib-only Python 3.10+. Supports:
  - --mode react       : Copy full 56-file assets/ui/ into --dest (default: src/ui).
  - --mode css-only    : Copy 12 CSS files + tokens.json into --dest (default: src/ui).
  - --mode tokens-only : Copy tokens.json into --dest (default: design-tokens).
  - --prefix NAME      : Set STORAGE_PREFIX in skins.ts (react mode). Must be a safe identifier.
  - --dry-run          : Show planned actions without modifying disk.
  - --force            : Overwrite existing destination files (creates backup first unless --dry-run).
  - --upgrade          : 3-way receipt-based upgrade (.app-design-kit.json) preserving local edits.

Never modifies application entry points, package.json, lockfiles, or CLAUDE.md/AGENTS.md.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import sys
import tempfile
import uuid
from pathlib import Path
from typing import Any

SKILL_ROOT = Path(__file__).resolve().parents[1]
ASSETS_DIR = SKILL_ROOT / "assets"
ASSETS_UI = ASSETS_DIR / "ui"
TOKENS_JSON = ASSETS_DIR / "tokens.json"
MANIFEST_PATH = ASSETS_DIR / "kit-manifest.json"
RECEIPT_NAME = ".app-design-kit.json"

VALID_MODES = ("react", "css-only", "tokens-only")
PREFIX_RE = re.compile(r"^[a-z][a-z0-9_-]{0,31}$")
HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
STORAGE_PREFIX_RE = re.compile(r'^(export const STORAGE_PREFIX = ")([^"]*)(";)$', re.MULTILINE)
WINDOWS_RESERVED_NAMES = {
    "con", "prn", "aux", "nul",
    *(f"com{i}" for i in range(1, 10)),
    *(f"lpt{i}" for i in range(1, 10)),
}

DEFAULT_DEST = {
    "react": "src/ui",
    "css-only": "src/ui",
    "tokens-only": "design-tokens",
}


def is_reparse_or_link(path: Path) -> bool:
    """Cross-version (Python 3.10+) check for symlinks and Windows junctions/reparse points."""
    try:
        st = os.lstat(path)
    except FileNotFoundError:
        return False
    if stat.S_ISLNK(st.st_mode):
        return True
    file_attrs = getattr(st, "st_file_attributes", 0)
    reparse_flag = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0x0400)
    return bool(file_attrs & reparse_flag)


def _assert_no_link_in_path(path: Path) -> Path:
    """Inspect path and every existing ancestor with lstat BEFORE calling .resolve()."""
    raw_abs = Path(os.path.abspath(str(path)))
    parts = raw_abs.parts
    if not parts:
        raise ValueError(f"Invalid destination path: {path}")
    cur = Path(parts[0])
    if is_reparse_or_link(cur):
        raise ValueError(f"Refusing symlink or junction path: {cur}")
    for part in parts[1:]:
        cur = cur / part
        if is_reparse_or_link(cur):
            raise ValueError(f"Refusing symlink or junction path: {cur}")
    return raw_abs


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _is_safe_rel_posix(rel: str) -> bool:
    if not isinstance(rel, str) or not rel or "\\" in rel or rel.startswith("/") or ":" in rel:
        return False
    parts = rel.split("/")
    for p in parts:
        if p in ("", ".", ".."):
            return False
        if p.endswith(".") or p.endswith(" "):
            return False
        stem = p.split(".", 1)[0].casefold()
        if stem in WINDOWS_RESERVED_NAMES:
            return False
    return True


def load_manifest() -> dict[str, Any]:
    if is_reparse_or_link(MANIFEST_PATH) or not MANIFEST_PATH.is_file():
        raise ValueError(f"Missing or invalid kit manifest: {MANIFEST_PATH}")
    manifest = json.loads(MANIFEST_PATH.read_text(encoding="utf-8"))
    if not isinstance(manifest, dict):
        raise ValueError("Invalid kit manifest schema.")
    for key in ("kitName", "sourceRevision", "sourcePackageVersion", "tokensSha256", "files", "fileCount"):
        if key not in manifest:
            raise ValueError(f"Kit manifest missing required field: {key}")
    if not isinstance(manifest["files"], dict) or len(manifest["files"]) != manifest["fileCount"]:
        raise ValueError("Kit manifest fileCount does not match files mapping.")
    if not isinstance(manifest["tokensSha256"], str) or not HEX64_RE.fullmatch(manifest["tokensSha256"]):
        raise ValueError("Kit manifest has invalid tokensSha256.")
    return manifest


def verify_bundled_assets(manifest: dict[str, Any]) -> None:
    """Verify bundled assets/ui and assets/tokens.json match kit-manifest.json exactly."""
    if is_reparse_or_link(ASSETS_DIR) or is_reparse_or_link(ASSETS_UI) or not ASSETS_UI.is_dir():
        raise ValueError(f"Missing or linked bundled assets directory: {ASSETS_UI}")
    if is_reparse_or_link(TOKENS_JSON) or not TOKENS_JSON.is_file():
        raise ValueError(f"Missing or linked bundled tokens.json: {TOKENS_JSON}")

    tokens_sha = sha256_bytes(TOKENS_JSON.read_bytes())
    if tokens_sha != manifest["tokensSha256"]:
        raise ValueError("Bundled tokens.json SHA-256 does not match kit-manifest.json.")

    expected_files: dict[str, str] = manifest["files"]
    actual_files: dict[str, str] = {}
    for entry in sorted(ASSETS_UI.rglob("*")):
        if is_reparse_or_link(entry):
            raise ValueError(f"Unexpected symlink or junction in bundled assets: {entry}")
        if not entry.is_file():
            continue
        rel = f"ui/{entry.relative_to(ASSETS_UI).as_posix()}"
        actual_files[rel] = sha256_bytes(entry.read_bytes())

    missing = sorted(set(expected_files) - set(actual_files))
    extra = sorted(set(actual_files) - set(expected_files))
    if missing:
        raise ValueError(f"Bundled assets missing files listed in manifest: {', '.join(missing[:5])}")
    if extra:
        raise ValueError(f"Bundled assets contain unexpected extra files: {', '.join(extra[:5])}")
    modified = sorted(rel for rel, h in expected_files.items() if actual_files[rel] != h)
    if modified:
        raise ValueError(f"Bundled assets failed manifest SHA-256 check: {', '.join(modified[:5])}")


def rewrite_storage_prefix(raw: bytes, prefix: str) -> bytes:
    text = raw.decode("utf-8")
    matches = list(STORAGE_PREFIX_RE.finditer(text))
    if len(matches) != 1:
        raise ValueError(f"Expected exactly 1 STORAGE_PREFIX declaration in skins.ts, found {len(matches)}")
    updated = STORAGE_PREFIX_RE.sub(rf"\g<1>{prefix}\g<3>", text, count=1)
    if "\r" in updated:
        raise ValueError("Unexpected CR line ending in skins.ts")
    return updated.encode("utf-8")


def build_payload(mode: str, prefix: str | None) -> dict[str, bytes]:
    """Return mapping of destination-relative POSIX paths -> exact LF file bytes."""
    payload: dict[str, bytes] = {}
    if mode == "react":
        for src in sorted(ASSETS_UI.rglob("*")):
            if not src.is_file():
                continue
            rel = src.relative_to(ASSETS_UI).as_posix()
            raw = src.read_bytes()
            if rel == "skins.ts" and prefix is not None:
                raw = rewrite_storage_prefix(raw, prefix)
            payload[rel] = raw
    elif mode == "css-only":
        styles_dir = ASSETS_UI / "styles"
        for src in sorted(styles_dir.rglob("*")):
            if not src.is_file():
                continue
            rel = f"styles/{src.relative_to(styles_dir).as_posix()}"
            payload[rel] = src.read_bytes()
        payload["tokens.json"] = TOKENS_JSON.read_bytes()
    elif mode == "tokens-only":
        payload["tokens.json"] = TOKENS_JSON.read_bytes()
    else:
        raise ValueError(f"Unsupported mode: {mode}")

    seen_fold: set[str] = set()
    for rel in payload:
        if not _is_safe_rel_posix(rel):
            raise ValueError(f"Unsafe payload path: {rel}")
        folded = rel.casefold()
        if folded in seen_fold:
            raise ValueError(f"Case-colliding payload path: {rel}")
        seen_fold.add(folded)
    return payload


def _verify_safe_target(root: Path, rel: str) -> Path:
    if not _is_safe_rel_posix(rel):
        raise ValueError(f"Unsafe relative path: {rel!r}")
    dest_root = _assert_no_link_in_path(root)
    target = dest_root / rel
    cur = dest_root
    for part in rel.split("/"):
        cur = cur / part
        if is_reparse_or_link(cur):
            raise ValueError(f"Refusing symlink or junction path: {cur}")
    try:
        target.resolve().relative_to(dest_root.resolve())
    except ValueError as exc:
        raise ValueError(f"Path escapes destination directory: {target}") from exc
    return target


def _write_atomic(target: Path, data: bytes) -> None:
    target.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(dir=target.parent, prefix=".kit-", suffix=".tmp", delete=False) as tf:
            tmp_path = Path(tf.name)
            tf.write(data)
            tf.flush()
            os.fsync(tf.fileno())
        os.replace(tmp_path, target)
        tmp_path = None
    finally:
        if tmp_path is not None and tmp_path.exists():
            tmp_path.unlink(missing_ok=True)


def _backup_file(backup_root: Path, dest: Path, rel: str) -> None:
    src = dest / rel
    if not src.is_file():
        return
    dst = backup_root / rel
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)


def _make_receipt(manifest: dict[str, Any], mode: str, prefix: str | None, payload: dict[str, bytes]) -> dict[str, Any]:
    return {
        "kitName": manifest["kitName"],
        "sourceRevision": manifest["sourceRevision"],
        "sourcePackageVersion": manifest["sourcePackageVersion"],
        "mode": mode,
        "prefix": prefix,
        "files": {rel: sha256_bytes(raw) for rel, raw in sorted(payload.items())},
    }


def _read_receipt(dest: Path, manifest: dict[str, Any]) -> dict[str, Any] | None:
    receipt_path = _verify_safe_target(dest, RECEIPT_NAME)
    if receipt_path.is_dir():
        raise ValueError(f"Expected receipt file, found directory: {receipt_path}")
    if not receipt_path.exists():
        return None
    data = json.loads(receipt_path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"Invalid kit receipt schema: {receipt_path}")
    if data.get("kitName") != manifest["kitName"]:
        raise ValueError(
            f"Incompatible kit receipt kitName: expected {manifest['kitName']!r}, got {data.get('kitName')!r}"
        )
    mode = data.get("mode")
    if mode not in VALID_MODES:
        raise ValueError(f"Invalid mode in kit receipt: {mode!r}")
    prefix = data.get("prefix")
    if mode == "react":
        if not isinstance(prefix, str) or prefix == "app" or not PREFIX_RE.fullmatch(prefix):
            raise ValueError(f"Invalid react prefix in kit receipt: {prefix!r}")
    elif prefix is not None and (not isinstance(prefix, str) or not PREFIX_RE.fullmatch(prefix)):
        raise ValueError(f"Invalid prefix in kit receipt: {prefix!r}")
    files = data.get("files")
    if not isinstance(files, dict) or not files:
        raise ValueError(f"Kit receipt missing valid non-empty 'files' map: {receipt_path}")
    seen_fold: set[str] = set()
    for rel, digest in files.items():
        if not _is_safe_rel_posix(rel):
            raise ValueError(f"Unsafe path in kit receipt: {rel!r}")
        folded = rel.casefold()
        if folded in seen_fold:
            raise ValueError(f"Case-colliding path in kit receipt: {rel!r}")
        seen_fold.add(folded)
        if not isinstance(digest, str) or not HEX64_RE.fullmatch(digest):
            raise ValueError(f"Invalid SHA-256 hash in kit receipt for {rel!r}: {digest!r}")
    return data


def _validate_prefix(mode: str, prefix: str | None) -> None:
    if mode == "react":
        if prefix is None:
            raise ValueError("--prefix is required for --mode react (e.g., --prefix myapp; never leave default 'app').")
        if prefix == "app":
            raise ValueError("--prefix must not be the default 'app'. Choose a short unique name for this app.")
        if not PREFIX_RE.fullmatch(prefix):
            raise ValueError(
                f"Invalid --prefix {prefix!r}. Must match {PREFIX_RE.pattern} (lowercase letter, then a-z, 0-9, -, _)."
            )
    elif prefix is not None:
        if not PREFIX_RE.fullmatch(prefix):
            raise ValueError(f"Invalid --prefix {prefix!r}. Must match {PREFIX_RE.pattern}.")


def _next_step_note(mode: str, dest: Path) -> str:
    if mode == "react":
        return (
            f"Next (react): import {dest.name}/styles/index.css once before app CSS, call "
            "applyAppearanceToDocument(loadAppearancePreferences()) before first render, mount AppShell, "
            f"then run check_contrast.py --ui-dir \"{dest}\" and audit_kit.py --app <app-root> --ui-dir \"{dest}\"."
        )
    if mode == "css-only":
        return (
            f"Next (css-only): import {dest.name}/styles/index.css once before app CSS, port skins.ts/palettes.ts logic, "
            f"then run check_contrast.py --tokens \"{dest / 'tokens.json'}\" and "
            f"audit_kit.py --app <app-root> --ui-dir \"{dest}\" --mode css-only."
        )
    return (
        f"Next (tokens-only): translate {dest / 'tokens.json'} plus structural tokens from "
        "references/skins-palettes-branding.md (tokens.css table), then run "
        f"check_contrast.py --tokens \"{dest / 'tokens.json'}\" and "
        f"audit_kit.py --app <app-root> --ui-dir \"{dest}\" --mode tokens-only."
    )


def _print_result(result: dict[str, Any], as_json: bool) -> None:
    if as_json:
        print(json.dumps(result, indent=2))
        return
    print(f"Action: {result['action']} (mode={result['mode']}, dest={result['dest']}, dryRun={result['dryRun']})")
    if result.get("prefix"):
        print(f"Storage prefix: {result['prefix']}")
    for key in ("created", "updated", "unchanged", "skippedLocalEdit", "skippedDeleted", "resolvedManual", "conflicts"):
        items = result.get(key) or []
        if items:
            print(f"  {key} ({len(items)}): {', '.join(items[:8])}{' ...' if len(items) > 8 else ''}")
    if result.get("receiptUpdated"):
        print("  receiptUpdated: true")
    if result.get("backupDir"):
        print(f"Backup saved to: {result['backupDir']}")
    if result.get("note"):
        print(result["note"])


def _run_install(args: argparse.Namespace, manifest: dict[str, Any]) -> int:
    raw_dest = args.dest if args.dest else (Path.cwd() / DEFAULT_DEST[args.mode])
    dest = _assert_no_link_in_path(raw_dest)
    _validate_prefix(args.mode, args.prefix)
    payload = build_payload(args.mode, args.prefix)

    created: list[str] = []
    updated: list[str] = []
    unchanged: list[str] = []
    conflicts: list[str] = []

    for rel, raw in sorted(payload.items()):
        target = _verify_safe_target(dest, rel)
        if not target.exists():
            created.append(rel)
        elif target.is_dir():
            conflicts.append(f"{rel} (is a directory)")
        elif target.read_bytes() == raw:
            unchanged.append(rel)
        elif args.force:
            updated.append(rel)
        else:
            conflicts.append(rel)

    receipt_path = _verify_safe_target(dest, RECEIPT_NAME)
    new_receipt = _make_receipt(manifest, args.mode, args.prefix, payload)
    new_receipt_bytes = (json.dumps(new_receipt, indent=2, sort_keys=True) + "\n").encode("utf-8")
    receipt_exists = receipt_path.exists()
    receipt_differs = False
    if receipt_path.is_dir():
        conflicts.append(f"{RECEIPT_NAME} (is a directory)")
    elif receipt_exists:
        receipt_differs = receipt_path.read_bytes() != new_receipt_bytes
        if receipt_differs and not args.force:
            conflicts.append(RECEIPT_NAME)

    if conflicts:
        _print_result({
            "ok": False,
            "action": "install",
            "mode": args.mode,
            "dest": str(dest),
            "prefix": args.prefix,
            "dryRun": args.dry_run,
            "created": created,
            "updated": updated,
            "unchanged": unchanged,
            "conflicts": conflicts,
            "receiptUpdated": False,
            "note": "Refused to overwrite existing files. Use --upgrade for receipt-tracked upgrades or --force to overwrite with backup.",
        }, args.json)
        return 1

    backup_dir: str | None = None
    receipt_updated = (not receipt_exists) or receipt_differs
    if not args.dry_run:
        dest.mkdir(parents=True, exist_ok=True)
        to_backup = list(updated) + ([RECEIPT_NAME] if (receipt_exists and receipt_differs) else [])
        if to_backup:
            bdir = dest.parent / f".app-design-kit-backup-{uuid.uuid4().hex[:8]}"
            bdir.mkdir(parents=True, exist_ok=True)
            for rel in to_backup:
                _backup_file(bdir, dest, rel)
            backup_dir = str(bdir)
        for rel in created + updated:
            _write_atomic(dest / rel, payload[rel])
        if receipt_updated:
            _write_atomic(receipt_path, new_receipt_bytes)

    _print_result({
        "ok": True,
        "action": "install",
        "mode": args.mode,
        "dest": str(dest),
        "prefix": args.prefix,
        "dryRun": args.dry_run,
        "created": created,
        "updated": updated,
        "unchanged": unchanged,
        "receiptUpdated": receipt_updated,
        "backupDir": backup_dir,
        "note": _next_step_note(args.mode, dest),
    }, args.json)
    return 0


def _run_upgrade(args: argparse.Namespace, manifest: dict[str, Any]) -> int:
    if args.dest is None:
        raise ValueError("--dest is required with --upgrade (directory containing .app-design-kit.json).")
    dest = _assert_no_link_in_path(args.dest)
    if not dest.is_dir():
        raise ValueError(f"Expected existing directory: {dest}")

    receipt = _read_receipt(dest, manifest)
    if receipt is None:
        raise ValueError(
            f"No {RECEIPT_NAME} found in {dest}. Legacy untracked installs cannot be auto-upgraded safely; "
            "diff manually against references/upgrades.md."
        )

    mode = receipt["mode"]
    if mode != "react" and args.prefix is not None:
        raise ValueError(f"--prefix is only supported for react upgrades (got mode={mode!r}).")
    prefix = args.prefix if args.prefix is not None else receipt.get("prefix")
    if mode == "react":
        _validate_prefix(mode, prefix)
    if args.prefix is not None and receipt.get("prefix") and args.prefix != receipt.get("prefix"):
        raise ValueError(
            f"Refusing to change STORAGE_PREFIX during upgrade ({receipt['prefix']!r} -> {args.prefix!r}); "
            "that orphans saved user preferences in localStorage."
        )
    if mode == "react":
        installed_skins = _verify_safe_target(dest, "skins.ts")
        if installed_skins.is_file():
            skins_text = installed_skins.read_text(encoding="utf-8")
            m = STORAGE_PREFIX_RE.search(skins_text)
            if not m:
                raise ValueError("Installed skins.ts is missing STORAGE_PREFIX declaration.")
            if m.group(2) != receipt.get("prefix"):
                raise ValueError(
                    f"Installed STORAGE_PREFIX drift detected ({receipt.get('prefix')!r} in receipt vs {m.group(2)!r} in skins.ts). "
                    "Restore the matching prefix or perform an explicit localStorage migration before upgrading."
                )

    resolve_set = set()
    for item in args.resolve or []:
        norm = item.replace("\\", "/")
        if not _is_safe_rel_posix(norm):
            raise ValueError(f"Invalid --resolve path: {item!r}")
        resolve_set.add(norm)

    payload = build_payload(mode, prefix)
    old_files: dict[str, str] = receipt["files"]
    all_keys = sorted(set(old_files) | set(payload))

    created: list[str] = []
    updated: list[str] = []
    unchanged: list[str] = []
    skipped_local: list[str] = []
    skipped_deleted: list[str] = []
    resolved_manual: list[str] = []
    conflicts: list[str] = []

    for rel in all_keys:
        target = _verify_safe_target(dest, rel)
        old_hash = old_files.get(rel)
        new_bytes = payload.get(rel)
        new_hash = sha256_bytes(new_bytes) if new_bytes is not None else None

        if target.is_dir():
            conflicts.append(f"{rel} (directory exists where file is expected)")
            continue

        exists = target.is_file()
        cur_hash = sha256_bytes(target.read_bytes()) if exists else None

        if old_hash is None and new_bytes is not None:
            if not exists:
                created.append(rel)
            elif cur_hash == new_hash:
                unchanged.append(rel)
            elif rel in resolve_set:
                resolved_manual.append(rel)
            else:
                conflicts.append(f"{rel} (new upstream file collides with existing local file)")
        elif old_hash is not None and new_bytes is None:
            if not exists:
                unchanged.append(rel)
            elif cur_hash == old_hash:
                skipped_local.append(f"{rel} (removed upstream; review and delete manually)")
            elif rel in resolve_set:
                resolved_manual.append(rel)
            else:
                conflicts.append(f"{rel} (removed upstream but locally modified)")
        elif new_bytes is not None and old_hash is not None:
            if not exists:
                if old_hash == new_hash:
                    skipped_deleted.append(rel)
                elif rel in resolve_set:
                    resolved_manual.append(rel)
                else:
                    conflicts.append(f"{rel} (deleted locally and changed upstream)")
            elif cur_hash == new_hash:
                unchanged.append(rel)
            elif cur_hash == old_hash:
                updated.append(rel)
            elif old_hash == new_hash:
                skipped_local.append(rel)
            elif rel in resolve_set:
                # User manually merged both upstream changes and local edits;
                # keep local content and record new upstream hash in receipt.
                resolved_manual.append(rel)
            else:
                conflicts.append(f"{rel} (modified both locally and upstream)")

    unknown_resolve = sorted(resolve_set - set(all_keys))
    if unknown_resolve:
        raise ValueError(f"--resolve path(s) not in upgrade set: {', '.join(unknown_resolve)}")

    # Abort before writing anything when conflicts exist so the install is never half-upgraded.
    if conflicts:
        _print_result({
            "ok": False,
            "action": "upgrade",
            "mode": mode,
            "dest": str(dest),
            "prefix": prefix,
            "dryRun": args.dry_run,
            "created": created,
            "updated": updated,
            "unchanged": unchanged,
            "skippedLocalEdit": skipped_local,
            "skippedDeleted": skipped_deleted,
            "resolvedManual": resolved_manual,
            "conflicts": conflicts,
            "receiptUpdated": False,
            "backupDir": None,
            "note": "Conflicts detected. No files were modified. Reconcile manually, then rerun with --resolve <rel-path> for each merged file.",
        }, args.json)
        return 1

    receipt_path = _verify_safe_target(dest, RECEIPT_NAME)
    new_receipt = _make_receipt(manifest, mode, prefix, payload)
    new_receipt_bytes = (json.dumps(new_receipt, indent=2, sort_keys=True) + "\n").encode("utf-8")
    receipt_differs = receipt_path.read_bytes() != new_receipt_bytes

    backup_dir: str | None = None
    if not args.dry_run and (created or updated or receipt_differs):
        to_backup = list(updated) + ([RECEIPT_NAME] if receipt_differs else [])
        if to_backup:
            bdir = dest.parent / f".app-design-kit-backup-{uuid.uuid4().hex[:8]}"
            bdir.mkdir(parents=True, exist_ok=True)
            for rel in to_backup:
                _backup_file(bdir, dest, rel)
            backup_dir = str(bdir)
        for rel in created + updated:
            _write_atomic(dest / rel, payload[rel])
        if receipt_differs:
            _write_atomic(receipt_path, new_receipt_bytes)

    _print_result({
        "ok": True,
        "action": "upgrade",
        "mode": mode,
        "dest": str(dest),
        "prefix": prefix,
        "dryRun": args.dry_run,
        "created": created,
        "updated": updated,
        "unchanged": unchanged,
        "skippedLocalEdit": skipped_local,
        "skippedDeleted": skipped_deleted,
        "resolvedManual": resolved_manual,
        "conflicts": [],
        "receiptUpdated": receipt_differs,
        "backupDir": backup_dir,
        "note": _next_step_note(mode, dest),
    }, args.json)
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dest", type=Path, help="Target directory inside the app (e.g., src/ui).")
    parser.add_argument("--prefix", help="Short app identifier for STORAGE_PREFIX (required in react mode).")
    parser.add_argument("--mode", choices=VALID_MODES, default="react")
    parser.add_argument("--dry-run", action="store_true", help="Plan changes without writing to disk.")
    parser.add_argument("--force", action="store_true", help="Overwrite conflicting files on install (backs up first).")
    parser.add_argument("--upgrade", action="store_true", help="Perform a 3-way receipt-based upgrade.")
    parser.add_argument("--resolve", action="append", default=[], help="Mark a manually merged conflict path as resolved on --upgrade (repeatable).")
    parser.add_argument("--json", action="store_true", help="Emit JSON output.")
    args = parser.parse_args(argv)

    try:
        manifest = load_manifest()
        verify_bundled_assets(manifest)
        if args.upgrade:
            return _run_upgrade(args, manifest)
        return _run_install(args, manifest)
    except (ValueError, OSError, json.JSONDecodeError) as exc:
        if args.json:
            print(json.dumps({"ok": False, "error": str(exc)}))
        else:
            print(f"ERROR: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
