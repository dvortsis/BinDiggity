#!/usr/bin/env python3
"""Audit Cargo.lock and frontend/package-lock.json against banned AI/copyleft crates."""
from __future__ import annotations

import json
import pathlib
import sys
import tomllib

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

    print(f"Lockfile audit passed: {len(pkgs)} Cargo packages, {len(npm_pkgs)} npm entries; 0 banned AI/copyleft deps.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
