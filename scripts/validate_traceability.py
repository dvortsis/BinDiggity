#!/usr/bin/env python3
"""Validate traceability invariants between verbatim spec, registry.yaml, and test_matrix.yaml."""
from __future__ import annotations

import hashlib
import pathlib
import sys
import yaml

ROOT = pathlib.Path(__file__).resolve().parent.parent
SPEC_PATH = ROOT / "docs" / "specifications" / "USENET_BROWSER_MASTER_PLAN_v21.md"
REGISTRY_PATH = ROOT / "docs" / "requirements" / "registry.yaml"
MATRIX_PATH = ROOT / "docs" / "acceptance" / "test_matrix.yaml"


def main() -> int:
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

    if errors:
        print("TRACEABILITY VALIDATION FAILED:", file=sys.stderr)
        for e in errors[:50]:
            print(" -", e, file=sys.stderr)
        return 1

    print(
        f"Traceability valid: {len(reqs)} unique requirements, {len(checks)} matrix checks, "
        f"0 empty-set mandatory requirements, 0 consistency errors."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
