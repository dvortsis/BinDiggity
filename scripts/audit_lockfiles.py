#!/usr/bin/env python3
"""Audit Cargo.lock and frontend/package-lock.json against banned AI/copyleft crates."""
from __future__ import annotations

import json
import pathlib
import re
import subprocess
import sys
import tomllib
from urllib.parse import unquote

ROOT = pathlib.Path(__file__).resolve().parent.parent

# DEC-001. Everything written for this project carries this licence.
PROJECT_LICENSE = "GPL-3.0-or-later"

BANNED_CARGO_CRATES = {
    "ort",
    "candle-core",
    "tch",
    "burn",
    "async-openai",
    "reqwest-eventsource",
    "rapidyenc-rs",
}

# The lock file also names crates that only other systems would use, such as GTK for the
# window library. They are never downloaded into a build, so their licences do not apply.
SHIPPED_TARGETS = ("x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc")

BANNED_NPM_SUBSTRINGS = (
    "openai",
    "@anthropic-ai",
    "@google/generative-ai",
    "langchain",
    "@huggingface/transformers",
)


def license_allowed(expression: str, allowed: set[str], *, cargo: bool = False) -> bool:
    """Evaluate SPDX with WITH, AND, OR precedence and a per-license copyleft veto."""
    if not isinstance(expression, str) or not expression.strip():
        return False
    if expression == "Public Domain":
        return expression in allowed
    if cargo:
        expression = expression.replace("/", " OR ")  # Legacy Cargo dual-license syntax
    tokens = iter(re.findall(r"[^\s()]+|[()]", expression))
    current = next(tokens, None)

    def consume():
        nonlocal current
        previous = current
        current = next(tokens, None)
        return previous

    def identifier():
        if current in (None, "(", ")", "AND", "OR", "WITH") or not re.fullmatch(
            r"[A-Za-z0-9][A-Za-z0-9.+-]*", current
        ):
            raise ValueError("expected license identifier")
        return consume()

    def clause():
        if current == "(":
            consume()
            result = alternatives()
            if consume() != ")":
                raise ValueError("expected closing parenthesis")
            return result
        name = identifier()
        copyleft = re.search(r"(?:AGPL|LGPL|GPL)(?:[-+.\d]|\b)", name, re.IGNORECASE)
        if current == "WITH":
            consume()
            name = f"{name} WITH {identifier()}"
        return copyleft is None and name in allowed

    def conjunction():
        result = clause()
        while current == "AND":
            consume()
            result = clause() and result
        return result

    def alternatives():
        result = conjunction()
        while current == "OR":
            consume()
            result = conjunction() or result
        return result

    try:
        result = alternatives()
        return current is None and result
    except (ValueError, RecursionError):
        return False


def cargo_metadata(*arguments):
    run = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--manifest-path", "Cargo.toml", *arguments],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=True,
    )
    return json.loads(run.stdout)


def cargo_license_errors(packages, allowed):
    try:
        metadata = cargo_metadata()
        shipped = set()
        for target in SHIPPED_TARGETS:
            nodes = cargo_metadata("--filter-platform", target)["resolve"]["nodes"]
            shipped.update(node["id"] for node in nodes)
    except subprocess.CalledProcessError as error:
        return [f"cargo metadata failed: {error.stderr.strip()}"]
    except (OSError, ValueError) as error:
        return [f"cannot read cargo metadata: {error}"]
    workspace = set(metadata["workspace_members"])
    resolved = {node["id"] for node in metadata["resolve"]["nodes"]}
    by_id = {p["id"]: p for p in metadata["packages"]}
    if not workspace or not workspace <= resolved or not resolved - workspace or resolved != by_id.keys():
        return ["incomplete Cargo workspace or resolved dependency metadata"]
    if {(p["name"], p["version"]) for p in by_id.values()} != {
        (p["name"], p["version"]) for p in packages
    }:
        return ["Cargo metadata does not cover every locked package"]
    if not workspace <= shipped or not shipped - workspace or not shipped <= resolved:
        return ["incomplete Cargo dependency metadata for the shipped systems"]
    errors = []
    for pkg in (by_id[package] for package in shipped):
        license_id = pkg["license"]
        exceptions = set()
        if pkg["id"] in workspace:
            # The frozen contracts crate declares none; LICENSE covers it.
            if license_id != PROJECT_LICENSE and (license_id, pkg["name"]) != (None, "bindiggity-contracts"):
                errors.append(f"{pkg['name']}: licence is {license_id!r}, not {PROJECT_LICENSE}")
            continue
        if pkg["name"] in {"libsqlite3-sys", "sqlite-wasm-rs"}:
            exceptions.update(("Public Domain", "UNLICENSED"))
        if not license_allowed(license_id, allowed | exceptions, cargo=True):
            errors.append(f"{pkg['name']} {pkg['version']}: unapproved Cargo license {license_id!r}")
    return errors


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
        if "source" in pkg and not re.fullmatch(r"[0-9a-f]{64}", pkg.get("checksum", "")):
            print(f"ERROR: Missing or invalid crates.io checksum for {pkg['name']}", file=sys.stderr)
            return 1

    allowed = set(policy["licenses"]["allow"])
    errors = []
    for path, entry in npm_data["packages"].items():
        # Aliases can hide the original name in a tarball URL or a git dependency spec.
        specs = [entry.get(field, "") for field in ("name", "resolved", "version")]
        for field in ("dependencies", "optionalDependencies", "devDependencies", "peerDependencies"):
            for name, spec in entry.get(field, {}).items():
                specs.extend((name, spec))
        if any(banned in unquote(spec).lower() for spec in specs for banned in BANNED_NPM_SUBSTRINGS):
            print(f"ERROR: Banned npm dependency name or source in {path or 'root package'}", file=sys.stderr)
            return 1
        license_id = entry.get("license")
        if not path:
            if license_id != PROJECT_LICENSE:
                errors.append(f"frontend: licence is {license_id!r}, not {PROJECT_LICENSE}")
            continue
        npm_allowed = allowed | {"MIT-0"}
        if entry.get("dev") is True:
            # Test and build tools only; nothing here ships. BlueOak-1.0.0 is permissive.
            npm_allowed |= {"CC-BY-4.0", "BlueOak-1.0.0"}
        if not license_allowed(license_id, npm_allowed):
            errors.append(f"{path}: unapproved npm license {license_id!r}")

    errors.extend(cargo_license_errors(data["package"], allowed))
    if errors:
        for error in errors:
            print(f"ERROR: {error}", file=sys.stderr)
        return 1

    print(f"Lockfile audit passed: {len(pkgs)} Cargo packages, {len(npm_pkgs)} npm entries; 0 banned AI/copyleft deps.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
