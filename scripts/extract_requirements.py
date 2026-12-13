#!/usr/bin/env python3
"""Deterministic requirement extractor for schmoozeNET v21.0 specification.

Parses docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md, separates
normative definitions from cross-references, reconciles all 401 expected
requirement IDs, and generates:
  - docs/requirements/registry.yaml
  - docs/acceptance/test_matrix.yaml
"""
from __future__ import annotations

import hashlib
import pathlib
import re
import sys
from typing import Any

import yaml

ROOT = pathlib.Path(__file__).resolve().parent.parent
SPEC_PATH = ROOT / "docs" / "specifications" / "USENET_BROWSER_MASTER_PLAN_v21.md"
REGISTRY_PATH = ROOT / "docs" / "requirements" / "registry.yaml"
MATRIX_PATH = ROOT / "docs" / "acceptance" / "test_matrix.yaml"

EXPECTED_COUNTS = {
    "PRD": 14,
    "DAT": 22,
    "SEC": 25,
    "NNT": 25,
    "ALG": 28,
    "QA": 30,
    "DEP": 20,
    "EFM": 39,
    "FIC": 54,
    "MRC": 38,
    "SRL": 38,
    "AID": 38,
    "CFW": 30,
}

# Conditional requirements gated by shipped release capabilities.
CONDITIONAL_ACTIVATIONS = {
    "QA-019": "spam_classifier_shipped",
    "MRC-025": "hw_accel_shipped",
    "CFW-006": "par2_repair_shipped",
    "CFW-018": "watched_inbox_shipped",
    "CFW-020": "zip_export_shipped",
}

# Release capabilities compiled into current build (baseline CPU / no optional conditional modules).
SHIPPED_RELEASE_CAPABILITIES: dict[str, bool] = {
    "spam_classifier_shipped": False,
    "hw_accel_shipped": False,
    "par2_repair_shipped": False,
    "watched_inbox_shipped": False,
    "zip_export_shipped": False,
}

# Checks requiring external hardware, paid providers, signing keys, or human cohorts.
EXTERNAL_ENV_REQUIREMENTS = {
    "QA-004",   # independent real-corpus grouping ground truth review
    "QA-017",   # signed Windows release package checks
    "QA-022",   # billion-record reference qualification
    "QA-023",   # 24h/72h/7-day endurance qualification
    "EFM-035",  # physical power-loss boundary qualification (process kill tested locally)
    "SRL-013",  # real NVMe endurance telemetry on target hardware
    "SRL-015",  # SuperGreen actual Unraid pool topology verification
    "SRL-035",  # 100M/1B physical growth benchmark
    "AID-037",  # human usability cohort + 7-day endurance
    "CFW-029",  # >=90% unassisted human usability cohort
}


def owner_and_phase(req_id: str) -> tuple[str, str]:
    fam, num_s = req_id.split("-")
    num = int(num_s)
    if fam == "PRD":
        phase_map = {
            1: "phase-3", 2: "phase-3", 3: "phase-3", 4: "phase-4",
            5: "phase-2", 6: "phase-4", 7: "phase-2", 8: "phase-5",
            9: "phase-0", 10: "phase-0", 11: "phase-5", 12: "phase-6",
            13: "phase-0", 14: "phase-4",
        }
        mod_map = {
            1: "query+frontend", 2: "grouping+reconstruction", 3: "query", 4: "media+frontend",
            5: "nntp+jobs", 6: "downloads", 7: "reconstruction", 8: "policies",
            9: "storage", 10: "desktop+packaging", 11: "frontend", 12: "engine+qa",
            13: "architecture", 14: "reconstruction+downloads",
        }
        return mod_map[num], phase_map[num]
    if fam == "DAT":
        if num <= 4:
            return "catalog", "phase-1"
        if num <= 8:
            return "reconstruction", "phase-1"
        if num <= 12:
            return "grouping+query", "phase-1"
        if num <= 16:
            return "catalog+policies", "phase-2"
        return "storage+catalog", "phase-1"
    if fam == "SEC":
        if num <= 4:
            return "nntp+security", "phase-0"
        if num <= 8:
            return "server", "phase-1"
        if num <= 11:
            return "storage+frontend", "phase-1"
        if num <= 17:
            return "media-worker+storage", "phase-0"
        return "policies+packaging", "phase-5"
    if fam == "NNT":
        return "nntp+reconstruction", "phase-1"
    if fam == "ALG":
        if num <= 7:
            return "grouping", "phase-3"
        if num <= 16:
            return "query+catalog", "phase-1"
        if num <= 24:
            return "jobs+retrieval", "phase-2"
        return "engine", "phase-1"
    if fam == "QA":
        return "qa", "phase-6" if num >= 21 else "phase-1"
    if fam == "DEP":
        return "architecture", "phase-0"
    if fam == "EFM":
        if num <= 5:
            return "nntp", "phase-1"
        if num <= 11:
            return "reconstruction", "phase-1"
        if num <= 15:
            return "grouping", "phase-3"
        if num <= 18:
            return "query+server", "phase-1"
        if num <= 23:
            return "jobs", "phase-2"
        if num <= 28:
            return "media+downloads", "phase-1"
        if num <= 31:
            return "policies", "phase-5"
        if num <= 35:
            return "storage", "phase-1"
        return "qa", "phase-6"
    if fam == "FIC":
        if num <= 3 or num in (37, 38):
            return "catalog+query", "phase-1"
        if num <= 7 or num == 39:
            return "grouping", "phase-3"
        if num <= 17 or (40 <= num <= 46):
            return "query", "phase-1"
        if num <= 23 or (47 <= num <= 49):
            return "media+downloads", "phase-4"
        if num <= 28 or num in (50, 51):
            return "policies", "phase-5"
        if num <= 31 or num == 52:
            return "frontend+server", "phase-3"
        return "qa+oracle", "phase-1"
    if fam == "MRC":
        if num <= 4:
            return "retrieval+jobs", "phase-2"
        if num <= 10:
            return "retrieval+reconstruction", "phase-1"
        if num <= 16:
            return "media", "phase-4"
        if num <= 27:
            return "media+server", "phase-4"
        if num <= 33:
            return "storage+media", "phase-4"
        return "qa+media", "phase-6"
    if fam == "SRL":
        if num <= 6:
            return "catalog", "phase-1"
        if num <= 10:
            return "jobs+storage", "phase-2"
        if num <= 27:
            return "storage", "phase-5"
        if num <= 32:
            return "storage+backup", "phase-5"
        if num <= 34:
            return "frontend+storage", "phase-5"
        return "qa+storage", "phase-6"
    if fam == "AID":
        if num <= 3:
            return "nntp+reconstruction", "phase-2"
        if num <= 8:
            return "grouping", "phase-3"
        if num <= 18:
            return "jobs", "phase-5"
        if num <= 21:
            return "policies", "phase-5"
        if num <= 26:
            return "frontend", "phase-5"
        if num <= 33:
            return "storage+jobs", "phase-5"
        return "qa+jobs", "phase-6"
    if fam == "CFW":
        if num <= 3:
            return "nntp+frontend", "phase-2"
        if num <= 7:
            return "reconstruction+downloads", "phase-4"
        if num <= 14:
            return "query+frontend", "phase-3"
        if num <= 18:
            return "downloads", "phase-4"
        if num <= 24:
            return "frontend+media", "phase-4"
        return "qa+architecture", "phase-6"
    raise ValueError(f"Unknown requirement family: {req_id}")


def extract_definitions(lines: list[str]) -> tuple[dict[str, dict[str, Any]], list[str]]:
    defs: dict[str, dict[str, Any]] = {}
    duplicates: list[str] = []

    def add_def(req_id: str, title: str, section: str, line_no: int) -> None:
        if req_id in defs:
            duplicates.append(f"{req_id} (L{defs[req_id]['source_line']} vs L{line_no})")
            return
        defs[req_id] = {
            "id": req_id,
            "family": req_id.split("-")[0],
            "title": title.strip(),
            "source_section": section,
            "source_line": line_no,
        }

    # 1. PRD-001..014 table
    prd_re = re.compile(r"^\|\s*(PRD-\d{3})\s*\|\s*(.+?)\s*\|$")
    # 2. Bullet definitions: - **EFM-001: Title.** ... OR - **EFM-016:** ...
    bullet_re = re.compile(r"^-\s*\*\*((?:EFM|FIC|MRC|SRL|AID|CFW)-\d{3}):\s*([^*]*?)\*\*\s*(.*)$")
    # 3. Table-defined EFM/FIC: | EFM-006 | edge case | disposition |
    efm_table_re = re.compile(r"^\|\s*(EFM-\d{3})\s*\|\s*(.+?)\s*\|\s*(.+?)\s*\|$")
    # 4. Inline bold heading: - **FIC-039**: ...
    inline_bold_re = re.compile(r"^-\s*\*\*((?:EFM|FIC|MRC|SRL|AID|CFW)-\d{3})\*\*[:\s]*(.*)$")
    # 5. Legacy Appendix B table rows: | DAT-001–DAT-004 | desc1; desc2; ... | 5, 6 |
    legacy_re = re.compile(
        r"^\|\s*((?:DAT|SEC|NNT|ALG|QA|DEP)-\d{3})[–-]((?:DAT|SEC|NNT|ALG|QA|DEP)-\d{3})\s*\|\s*(.+?)\s*\|\s*(.+?)\s*\|$"
    )

    current_section = "1"
    heading_re = re.compile(r"^#{1,4}\s+(.+)$")

    for line_no, raw in enumerate(lines, 1):
        line = raw.strip()
        hm = heading_re.match(line)
        if hm:
            current_section = hm.group(1)
            continue

        if m := prd_re.match(line):
            add_def(m.group(1), m.group(2), current_section, line_no)
            continue

        if m := bullet_re.match(line):
            rid, head, rest = m.group(1), m.group(2).rstrip("."), m.group(3)
            summary = f"{head}: {rest}" if rest else head
            add_def(rid, summary[:240], current_section, line_no)
            continue

        if m := efm_table_re.match(line):
            rid = m.group(1)
            summary = f"{m.group(2)} -> {m.group(3)}"
            add_def(rid, summary[:240], current_section, line_no)
            continue

        if m := inline_bold_re.match(line):
            add_def(m.group(1), m.group(2)[:240], current_section, line_no)
            continue

        if m := legacy_re.match(line):
            start_id, end_id, items_str, sec_refs = m.groups()
            fam_s, num_s = start_id.split("-")
            fam_e, num_e = end_id.split("-")
            assert fam_s == fam_e
            start_n, end_n = int(num_s), int(num_e)
            items = [it.strip() for it in items_str.split(";")]
            expected_len = end_n - start_n + 1
            if len(items) != expected_len:
                raise ValueError(
                    f"Legacy row {start_id}-{end_id} at L{line_no} has {len(items)} items, expected {expected_len}: {items_str}"
                )
            for idx, item_desc in enumerate(items):
                rid = f"{fam_s}-{start_n + idx:03d}"
                add_def(rid, f"{item_desc} (secs {sec_refs})", "Appendix B", line_no)
            continue

    return defs, duplicates


def main() -> int:
    text = SPEC_PATH.read_text(encoding="utf-8")
    spec_sha = hashlib.sha256(SPEC_PATH.read_bytes()).hexdigest()
    lines = text.splitlines()
    defs, duplicates = extract_definitions(lines)

    if duplicates:
        print("ERROR: Duplicate definitions found:", duplicates, file=sys.stderr)
        return 1

    # Reconcile every expected ID across all 13 families
    missing: list[str] = []
    extra: list[str] = []
    expected_ids: set[str] = set()
    for fam, count in EXPECTED_COUNTS.items():
        for i in range(1, count + 1):
            rid = f"{fam}-{i:03d}"
            expected_ids.add(rid)
            if rid not in defs:
                missing.append(rid)

    for rid in defs:
        if rid not in expected_ids:
            extra.append(rid)

    if missing or extra:
        print(f"ERROR: Reconciliation mismatch! missing={missing}, extra={extra}", file=sys.stderr)
        return 1

    registry_entries: list[dict[str, Any]] = []
    matrix_checks: list[dict[str, Any]] = []

    ordered_families = list(EXPECTED_COUNTS.keys())
    for fam in ordered_families:
        for i in range(1, EXPECTED_COUNTS[fam] + 1):
            rid = f"{fam}-{i:03d}"
            d = defs[rid]
            owner, phase = owner_and_phase(rid)
            is_cond = rid in CONDITIONAL_ACTIVATIONS
            applicability = "conditional" if is_cond else "mandatory"
            activation = CONDITIONAL_ACTIVATIONS.get(rid, "always")
            is_active = True if not is_cond else SHIPPED_RELEASE_CAPABILITIES.get(activation, False)

            local_check_id = f"CHK-{rid}-LAB"
            checks_for_req = [local_check_id]

            local_status = "pending" if is_active else "deferred_conditional"
            matrix_checks.append({
                "check_id": local_check_id,
                "requirement_id": rid,
                "applicability": applicability,
                "activation_condition": activation,
                "env": "local_lab",
                "phase": phase,
                "status": local_status,
                "evidence_path": None,
            })

            if rid in EXTERNAL_ENV_REQUIREMENTS:
                ext_check_id = f"CHK-{rid}-EXT"
                checks_for_req.append(ext_check_id)
                matrix_checks.append({
                    "check_id": ext_check_id,
                    "requirement_id": rid,
                    "applicability": applicability,
                    "activation_condition": activation,
                    "env": "external_env",
                    "phase": "phase-6",
                    "status": "blocked_external_env" if is_active else "deferred_conditional",
                    "evidence_path": None,
                })

            ver_status = "specified" if is_active else "deferred_conditional"
            registry_entries.append({
                "id": rid,
                "family": fam,
                "title": d["title"],
                "source_spec": "docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md",
                "source_section": d["source_section"],
                "source_line": d["source_line"],
                "applicability": applicability,
                "activation_condition": activation,
                "owner_module": owner,
                "phase": phase,
                "verification_status": ver_status,
                "acceptance_checks": checks_for_req,
                "evidence_paths": [],
            })

    REGISTRY_PATH.parent.mkdir(parents=True, exist_ok=True)
    MATRIX_PATH.parent.mkdir(parents=True, exist_ok=True)

    registry_doc = {
        "schema_version": 1,
        "source_specification_sha256": spec_sha,
        "total_requirements": len(registry_entries),
        "family_counts": EXPECTED_COUNTS,
        "requirements": registry_entries,
    }
    matrix_doc = {
        "schema_version": 1,
        "shipped_release_capabilities": SHIPPED_RELEASE_CAPABILITIES,
        "total_checks": len(matrix_checks),
        "checks": matrix_checks,
    }

    REGISTRY_PATH.write_text(yaml.safe_dump(registry_doc, sort_keys=False, allow_unicode=True), encoding="utf-8", newline="\n")
    MATRIX_PATH.write_text(yaml.safe_dump(matrix_doc, sort_keys=False, allow_unicode=True), encoding="utf-8", newline="\n")

    print(f"Extracted and reconciled {len(registry_entries)} unique requirements across {len(EXPECTED_COUNTS)} families.")
    print(f"Generated {len(matrix_checks)} acceptance checks in {MATRIX_PATH.relative_to(ROOT)}.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
