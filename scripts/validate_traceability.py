#!/usr/bin/env python3
"""Validate traceability invariants between verbatim spec, registry.yaml, and test_matrix.yaml."""
from __future__ import annotations

import collections
import hashlib
import pathlib
import re
import sys
import yaml

ROOT = pathlib.Path(__file__).resolve().parent.parent
SPEC_PATH = ROOT / "docs" / "specifications" / "USENET_BROWSER_MASTER_PLAN_v21.md"
REGISTRY_PATH = ROOT / "docs" / "requirements" / "registry.yaml"
MATRIX_PATH = ROOT / "docs" / "acceptance" / "test_matrix.yaml"
EVIDENCE_DIR = ROOT / "docs" / "acceptance" / "evidence"


def load_evidence(known: set[str], errors: list[str]) -> dict[str, dict]:
    """Evidence entries by requirement ID. Every linked test and file must exist."""
    evidence: dict[str, dict] = {}
    for path in sorted(EVIDENCE_DIR.glob("*.yaml")):
        for entry in yaml.safe_load(path.read_text(encoding="utf-8"))["entries"]:
            rid, where = entry["id"], f"{path.name}: {entry['id']}"
            if rid not in known:
                errors.append(f"{where}: unknown requirement")
            if rid in evidence:
                errors.append(f"{where}: requirement already has an evidence entry")
            evidence[rid] = entry
            tests, files = entry.get("tests") or [], entry.get("files") or []
            if entry["status"] not in ("met", "partial"):
                errors.append(f"{where}: status must be met or partial")
            if entry["status"] == "partial" and not entry.get("gap"):
                errors.append(f"{where}: a partial entry must state its gap")
            if entry["status"] == "met" and entry.get("gap"):
                errors.append(f"{where}: an entry with a gap is partial, not met")
            if not tests and not files:
                errors.append(f"{where}: no test or file linked")
            for name in files:
                if not (ROOT / name).is_file():
                    errors.append(f"{where}: missing file {name}")
            for link in tests:
                if not test_exists(link):
                    errors.append(f"{where}: missing test {link}")
    return evidence


def test_exists(link: str) -> bool:
    name, _, test = link.partition("::")
    path = ROOT / name
    if not test or not path.is_file():
        return False
    source = path.read_text(encoding="utf-8")
    if path.suffix == ".rs":
        # A test attribute, then only other attributes, then the function.
        attribute = r"#\[(?:tokio::)?test\b[^\]]*\]\s*(?:#\[[^\]]*\]\s*)*"
        return re.search(attribute + rf"(?:async\s+)?fn\s+{re.escape(test)}\s*\(", source) is not None
    return any(f"{call}({quote}{test}{quote}" in source for call in ("it", "test") for quote in "\"'`")


def main() -> int:
    flags = set(sys.argv[1:])
    if unknown := flags - {"--coverage", "--release"}:
        print(f"unknown option {sorted(unknown)[0]}", file=sys.stderr)
        return 2
    errors: list[str] = []

    reg = yaml.safe_load(REGISTRY_PATH.read_text(encoding="utf-8"))
    mat = yaml.safe_load(MATRIX_PATH.read_text(encoding="utf-8"))

    expected_sha = hashlib.sha256(SPEC_PATH.read_bytes()).hexdigest()
    if reg.get("source_specification_sha256") != expected_sha:
        errors.append("registry.yaml source_specification_sha256 does not match verbatim v21 spec")

    reqs = reg.get("requirements", [])
    if len(reqs) != 401:
        errors.append(f"Expected 401 unique requirements, got {len(reqs)}")

    seen_ids: set[str] = set()
    for r in reqs:
        rid = r["id"]
        if rid in seen_ids:
            errors.append(f"Duplicate requirement ID in registry: {rid}")
        seen_ids.add(rid)

    shipped_caps: dict[str, bool] = mat.get("shipped_release_capabilities", {})
    checks = mat.get("checks", [])
    checks_by_id: dict[str, dict] = {}
    checks_by_req: dict[str, list[dict]] = {}

    for c in checks:
        cid = c["check_id"]
        if cid in checks_by_id:
            errors.append(f"Duplicate check_id in test_matrix: {cid}")
        checks_by_id[cid] = c
        checks_by_req.setdefault(c["requirement_id"], []).append(c)

        if c["requirement_id"] not in seen_ids:
            errors.append(f"Check {cid} references unknown requirement {c['requirement_id']}")

    for r in reqs:
        rid = r["id"]
        app = r["applicability"]
        act = r["activation_condition"]
        req_checks = checks_by_req.get(rid, [])

        if set(r.get("acceptance_checks", [])) != {c["check_id"] for c in req_checks}:
            errors.append(f"{rid}: acceptance_checks list diverges from test_matrix.yaml")

        if app == "mandatory":
            if act != "always":
                errors.append(f"{rid}: mandatory requirement must have activation_condition='always', got {act!r}")
            active_checks = [c for c in req_checks if c["status"] != "deferred_conditional"]
            if len(active_checks) < 1:
                errors.append(f"{rid}: mandatory requirement has zero active acceptance checks (vacuous pass prohibited)")
        elif app == "conditional":
            if act not in shipped_caps:
                errors.append(f"{rid}: unknown activation_condition {act!r}")
            cap_enabled = bool(shipped_caps.get(act, False))
            if cap_enabled:
                active_checks = [c for c in req_checks if c["status"] != "deferred_conditional"]
                if len(active_checks) < 1:
                    errors.append(f"{rid}: shipped conditional capability {act} lacks active checks")
            else:
                if r["verification_status"] != "deferred_conditional":
                    errors.append(f"{rid}: unshipped conditional capability must have verification_status='deferred_conditional'")
                for c in req_checks:
                    if c["status"] != "deferred_conditional":
                        errors.append(f"{rid}: check {c['check_id']} for unshipped conditional capability must be deferred_conditional")
        else:
            errors.append(f"{rid}: invalid applicability {app!r}")

        if r["verification_status"] == "verified":
            active = [c for c in req_checks if c["status"] != "deferred_conditional"]
            if not active or any(c["status"] != "passed" for c in active):
                errors.append(f"{rid}: marked verified without 100% active checks passed")

    evidence = load_evidence(seen_ids, errors)
    mandatory = [r["id"] for r in reqs if r["applicability"] == "mandatory"]
    states = {rid: evidence.get(rid, {}).get("status", "none") for rid in mandatory}
    unmet = [rid for rid in mandatory if states[rid] != "met"]
    if "--release" in flags and unmet:
        errors.append(
            f"release gate: {len(unmet)} of {len(mandatory)} mandatory requirements lack full evidence: "
            + ", ".join(unmet)
        )
    if "--coverage" in flags:
        families = collections.defaultdict(lambda: collections.defaultdict(list))
        for rid in mandatory:
            families[rid.split("-")[0]][states[rid]].append(rid)
        for family, by_state in families.items():
            print(f"{family}: " + ", ".join(f"{len(by_state[s])} {s}" for s in ("met", "partial", "none")))
            for rid in by_state["partial"]:
                print(f"  {rid} partial: {evidence[rid].get('gap')}")
            if by_state["none"]:
                print("  no evidence: " + ", ".join(by_state["none"]))

    if errors:
        print("TRACEABILITY VALIDATION FAILED:", file=sys.stderr)
        for e in errors[:50]:
            print(" -", e, file=sys.stderr)
        return 1

    print(
        f"Traceability valid: {len(reqs)} unique requirements, {len(checks)} matrix checks, "
        f"0 empty-set mandatory requirements, 0 consistency errors."
    )
    counts = collections.Counter(states.values())
    print(
        f"Evidence for {len(mandatory)} mandatory requirements: {counts['met']} met, "
        f"{counts['partial']} partial, {counts['none']} none."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
