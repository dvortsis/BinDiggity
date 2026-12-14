#!/usr/bin/env python3
"""Audit Cargo.lock and frontend/package-lock.json against banned AI/copyleft crates."""
from __future__ import annotations

import json
import pathlib
import sys
import tomllib
from urllib.parse import unquote

ROOT = pathlib.Path(__file__).resolve().parent.parent

BANNED_CARGO_CRATES = {
    "ort",
    "candle-core",
    "tch",
    "burn",
    "async-openai",
    "reqwest-eventsource",
    "rapidyenc-rs",
}

BANNED_NPM_SUBSTRINGS = (
    "openai",
    "@anthropic-ai",
    "@google/generative-ai",
    "langchain",
    "@huggingface/transformers",
)


def main() -> int:
    cargo_lock = ROOT / "Cargo.lock"
    data = tomllib.loads(cargo_lock.read_text(encoding="utf-8"))
    pkgs = {p["name"] for p in data.get("package", [])}
    bad_cargo = sorted(pkgs & BANNED_CARGO_CRATES)
    if bad_cargo:
        print(f"ERROR: Banned crates in Cargo.lock: {bad_cargo}", file=sys.stderr)
        return 1

    pkg_lock = ROOT / "frontend" / "package-lock.json"
    npm_data = json.loads(pkg_lock.read_text(encoding="utf-8"))
    npm_pkgs = list(npm_data.get("packages", {}).keys())
    bad_npm = [p for p in npm_pkgs if any(b in p for b in BANNED_NPM_SUBSTRINGS)]
    if bad_npm:
        print(f"ERROR: Banned npm packages in package-lock.json: {bad_npm}", file=sys.stderr)
        return 1

    policy = tomllib.loads((ROOT / "deny.toml").read_text(encoding="utf-8"))
    denied = {entry["name"] for entry in policy.get("bans", {}).get("deny", [])
              if set(entry) == {"name"}}
    missing = BANNED_CARGO_CRATES - {"rapidyenc-rs"} - denied
    if missing:
        print(f"ERROR: Missing unconditional crate bans in deny.toml: {sorted(missing)}", file=sys.stderr)
        return 1
    for key in ("unknown-registry", "unknown-git"):
        if policy.get("sources", {}).get(key) != "deny":
            print(f"ERROR: deny.toml sources.{key} must be deny", file=sys.stderr)
            return 1
    for pkg in data["package"]:
        if "source" in pkg and pkg["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            print(f"ERROR: Unexpected Cargo source for {pkg['name']}", file=sys.stderr)
            return 1

    for path, entry in npm_data["packages"].items():
        # Aliases can hide the original name in a tarball URL or a git dependency spec.
        specs = [entry.get(field, "") for field in ("name", "resolved", "version")]
        for field in ("dependencies", "optionalDependencies", "devDependencies", "peerDependencies"):
            for name, spec in entry.get(field, {}).items():
                specs.extend((name, spec))
        if any(banned in unquote(spec).lower() for spec in specs for banned in BANNED_NPM_SUBSTRINGS):
            print(f"ERROR: Banned npm dependency name or source in {path or 'root package'}", file=sys.stderr)
            return 1

    print(f"Lockfile audit passed: {len(pkgs)} Cargo packages, {len(npm_pkgs)} npm entries; 0 banned AI/copyleft deps.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
