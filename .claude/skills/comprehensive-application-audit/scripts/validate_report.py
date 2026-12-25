"""Read-only structural checks for five audit artifacts (Python 3.10+).

Success does not certify factual accuracy, investigation depth or reviewer independence.
Use a stable input directory. No evidence paths, URLs or specialist files are opened.
"""

import argparse
import csv
import io
import os
import re
import stat
import sys
from dataclasses import dataclass
from datetime import date
from graphlib import CycleError, TopologicalSorter
from pathlib import Path

# Inclusive ceilings per artifact, per table/index (excluding headers), per decoded
# field or Markdown line, and per run respectively. Exceeding any fails validation.
MAX_ARTIFACT_BYTES = 8 * 1024 * 1024
MAX_RECORDS = 10_000
MAX_FIELD_LENGTH = 65_536
MAX_DIAGNOSTICS = 100

REPORT = "FINAL_AUDIT_REPORT.md"
COVERAGE = "AUDIT_COVERAGE.csv"
FINDINGS = "FINDINGS.csv"
EVIDENCE = "EVIDENCE_INDEX.md"
ROADMAP = "REMEDIATION_ROADMAP.md"
CATALOG = {f"{n:02}" for n in range(1, 59)}
FINAL_ID = re.compile(r"(?:E|F|WP)-(?!000$)(?:[0-9]{3}|[1-9][0-9]{3,})")
FORMULA = re.compile(r"[ \t\r\n]*[=+@-]")
NEGATIVE = re.compile(r"-[0-9]+(?:\.[0-9]+)?(?: ?(?:ms|s|%))?")
CLASSES = "E1 E2 E3 E4 E5".split()
EFFORT = "XS S M L XL unknown".split()
REVIEWED = {"reviewed_clear", "reviewed_findings"}
MANDATORY = {"fix_now", "before_dependency", "before_release"}
COLUMNS = {
    COVERAGE: "audit_id,title,owner,applicability,maturity,disposition,evidence_class,"
              "evidence_ids,finding_ids,limitations".split(","),
    FINDINGS: "finding_id,title,primary_audit_id,related_audit_ids,type,severity,confidence,"
              "evidence_class,requirement_ids,evidence_ids,affected_components,recommendation,"
              "effort,dependencies,disposition,acceptance_criteria".split(","),
}
ENUMS = {
    COVERAGE: {
        "owner": "Parent A B C D".split(),
        "applicability": "applicable not_applicable unknown".split(),
        "maturity": ("verified_implemented implemented_unverified partial planned blocked "
                     "deferred retired unknown mixed not_applicable").split(),
        "disposition": REVIEWED | {"partial", "blocked", "not_applicable"},
    },
    FINDINGS: {
        "type": ("defect design_risk security_privacy_risk unexpected_gap temporary_implementation "
                 "validation_gap blocker optimization optional_enhancement").split(),
        "severity": "P0 P1 P2 P3 P4".split(),
        "confidence": "high medium low".split(),
        "evidence_class": CLASSES,
        "effort": EFFORT,
        "disposition": MANDATORY | {"planned", "defer", "accept_risk", "decision_required"},
    },
}
FIELDS = {
    EVIDENCE: ("Class", "Source", "Revision", "Date", "Environment", "Command", "Result", "Limitations"),
    ROADMAP: ("Findings", "Requirements", "Prerequisites", "External gates", "Effort", "Risks", "Acceptance"),
    REPORT: ("Scope", "Selected IDs", "Coverage", "Release assessment", "Review independence",
             "Validation limits", "Code changes"),
}
SECTIONS = (
    "Executive summary", "Scope and baseline", "Current-state assessment", "Audit coverage summary",
    "Consolidated findings", "Detailed audit conclusions by area", "Cross-domain synthesis",
    "Prioritized remediation and development roadmap", "Requirements and release gates",
    "Verification record", "Outstanding decisions and residual risks",
    "Final independent review and conclusion",
)
NOTICE = "Structural checks only. These do not certify factual accuracy, depth or reviewer independence."


class Invalid(Exception):
    """Cannot reliably continue parsing."""


@dataclass(frozen=True)
class Location:
    file: str
    line: int = 1
    record: int = 0

    def message(self, field, fix):
        return f"{self.file} line {self.line} record {self.record} field {field} - {fix}"


class Checks:
    def __init__(self):
        self.count = 0

    def error(self, loc, field, fix):
        if self.count >= MAX_DIAGNOSTICS:
            raise Invalid(loc.message(field, "MAX_DIAGNOSTICS exceeded. Correct errors and rerun."))
        print(loc.message(field, fix), file=sys.stderr)
        self.count += 1

    def require(self, condition, loc, field, fix):
        if not condition:
            self.error(loc, field, fix)


def linked(info):
    return stat.S_ISLNK(info.st_mode) or bool(
        getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
    )


def directory(path):
    # Inspect path components before resolving anything through a link.
    for part in (*reversed(path.parents), path):
        if linked(part.lstat()):
            raise Invalid(Location("report").message("directory", "Use a directory without links or reparse points."))
    if not path.is_dir():
        raise NotADirectoryError
    return path.resolve(strict=True)


def read(root, name):
    path = root / name
    loc = Location(name)
    unsafe = loc.message("file", "Supply a regular file directly in the report directory without links.")
    too_big = loc.message("file", "MAX_ARTIFACT_BYTES exceeded. Reduce artifact size and revalidate.")
    try:
        info = path.lstat()
        if linked(info) or not stat.S_ISREG(info.st_mode) or path.resolve(strict=True).parent != root:
            raise Invalid(unsafe)
        if info.st_size > MAX_ARTIFACT_BYTES:
            raise Invalid(too_big)
        flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
        with os.fdopen(os.open(path, flags | getattr(os, "O_BINARY", 0)), "rb") as stream:
            actual = os.fstat(stream.fileno())
            if not stat.S_ISREG(actual.st_mode) or (os.name != "nt" and not os.path.samestat(info, actual)):
                raise Invalid(unsafe)
            data = stream.read(MAX_ARTIFACT_BYTES + 1)
    except FileNotFoundError:
        raise Invalid(loc.message("file", "Provide the missing required artifact.")) from None
    if len(data) > MAX_ARTIFACT_BYTES:
        raise Invalid(too_big)
    try:
        text = data.decode("utf-8-sig").replace("\r\n", "\n")
    except UnicodeDecodeError:
        raise Invalid(loc.message("encoding", "Encode as UTF-8 with optional BOM.")) from None
    bad = re.search(r"[\0\r]", text)
    if bad:
        raise Invalid(Location(name, text.count("\n", 0, bad.start()) + 1).message(
            "text", "Remove NUL and use LF or CRLF line endings."))
    return text


def valid_id(value, kind):
    if kind == "audit":
        return value in CATALOG
    return value.startswith(kind + "-") and FINAL_ID.fullmatch(value) is not None


def safe_cell(value):
    return not FORMULA.match(value) or NEGATIVE.fullmatch(value) is not None


def tokens(value, kind, loc, field):
    if not value:
        return []
    items = value.split(";")
    if len(set(items)) != len(items):
        raise Invalid(loc.message(field, "Remove duplicate list entries."))
    for item in items:
        if not item or item.strip() != item or re.search(r"[\r\n]", item):
            raise Invalid(loc.message(field, "Use nonempty, unpadded single-line IDs separated by semicolons."))
        if kind == "requirement":
            if not safe_cell(item) or re.fullmatch(r"[ABCD]-[EF]-.+", item) or item == "none":
                raise Invalid(loc.message(field, "Use a safe project requirement ID or stable alias."))
        elif not valid_id(item, kind):
            raise Invalid(loc.message(field, "Use canonical ASCII IDs of the required type."))
    return items


def csv_rows(text, name, checks):
    header = COLUMNS[name]
    reader = csv.reader(io.StringIO(text, newline=""), strict=True)
    loc = Location(name)
    seen = set()
    try:
        if next(reader, None) != header:
            raise Invalid(loc.message("header", "Use the exact ordered, unique CSV columns."))
        while True:
            loc = Location(name, reader.line_num + 1, len(seen) + 1)
            values = next(reader, None)
            if values is None:
                break
            if loc.record > MAX_RECORDS:
                raise Invalid(loc.message("row", "MAX_RECORDS exceeded. Reduce record count."))
            if len(values) != len(header) or not any(v.strip() for v in values):
                raise Invalid(loc.message("row", "Remove blank records and match the exact header width."))
            row = dict(zip(header, values))
            key = values[0]
            if not valid_id(key, "audit" if name == COVERAGE else "F") or key in seen:
                raise Invalid(loc.message(header[0], "Use a unique canonical ASCII record ID."))
            seen.add(key)
            for field, allowed in ENUMS[name].items():
                checks.require(row[field] in allowed, loc, field, "Use a canonical enum value.")
            for field in ("title", "limitations", "affected_components", "recommendation", "acceptance_criteria"):
                if field in row:
                    value = row[field]
                    if field != "limitations":
                        checks.require(value.strip(), loc, field, "Supply a nonempty description.")
                    checks.require(safe_cell(value), loc, field, "Prefix unsafe display text with an apostrophe.")
            yield loc, key, row
    except csv.Error as exc:
        fix = ("MAX_FIELD_LENGTH exceeded. Shorten the field." if "field larger" in str(exc)
               else "Repair CSV quoting or record syntax.")
        raise Invalid(loc.message("CSV", fix)) from None


def lines(text, name):
    for number, line in enumerate(io.StringIO(text), 1):
        line = line.removesuffix("\n")
        if len(line) > MAX_FIELD_LENGTH:
            raise Invalid(Location(name, number).message("line", "MAX_FIELD_LENGTH exceeded. Shorten the line."))
        if line.strip():
            yield number, line


def heading(source, name, title):
    number, line = next(source, (1, ""))
    if line != title:
        raise Invalid(Location(name, number).message("heading", f"Use the exact heading {title}."))


def fields(source, loc):
    row = {}
    places = {}
    for key in FIELDS[loc.file]:
        number, line = next(source, (loc.line, ""))
        place = Location(loc.file, number, loc.record)
        prefix = f"- {key}: "
        if not line.startswith(prefix) or not line[len(prefix):].strip():
            raise Invalid(place.message(key, "Supply this single-line field in order with a nonempty value."))
        row[key] = line[len(prefix):]
        places[key] = place
    return row, places


def records(text, name, title, kind):
    source = lines(text, name)
    heading(source, name, title)
    seen = set()
    for number, line in source:
        loc = Location(name, number, len(seen) + 1)
        if loc.record > MAX_RECORDS:
            raise Invalid(loc.message("heading", "MAX_RECORDS exceeded. Reduce record count."))
        key, _, label = line.removeprefix("### ").partition(": ")
        if not line.startswith("### ") or not label.strip() or not valid_id(key, kind) or key in seen:
            raise Invalid(loc.message("heading", "Use a unique canonical level-three ID and title. Remove extra lines."))
        seen.add(key)
        row, places = fields(source, loc)
        yield key, row, places


def substantive(value):
    return value.strip().casefold() not in {"", "none"}


def evidence(text, checks):
    index = {}
    for key, row, places in records(text, EVIDENCE, "# Evidence index", "E"):
        index[key] = row["Class"]
        checks.require(row["Class"] in CLASSES, places["Class"], "Class", "Use E1 through E5.")
        try:
            if not re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}", row["Date"]):
                raise ValueError
            date.fromisoformat(row["Date"])
        except ValueError:
            checks.error(places["Date"], "Date", "Use a valid calendar date in YYYY-MM-DD format.")
        if row["Class"] == "E5":
            for field in ("Result", "Limitations"):
                checks.require(substantive(row[field]), places[field], field, "Describe the missing check and limitation.")
    return index


def observations(row, loc, index, checks):
    ids = tokens(row["evidence_ids"], "E", loc, "evidence_ids")
    checks.require(all(key in index for key in ids), loc, "evidence_ids", "Link only indexed evidence.")
    return {index[key] for key in ids if key in index}


def acyclic(graph, places, field, checks):
    for key, deps in graph.items():
        checks.require(key not in deps and all(dep in graph for dep in deps), places[key], field,
                       "Use existing prerequisites other than this record.")
    try:
        # graphlib uses an iterative traversal, including for cycle detection.
        TopologicalSorter(graph).prepare()
    except CycleError as exc:
        checks.error(places[exc.args[1][0]], field, "Break the prerequisite cycle.")


def findings(text, scope, index, checks):
    graph, places, backlinks, required = {}, {}, {key: set() for key in scope}, set()
    for loc, key, row in csv_rows(text, FINDINGS, checks):
        primary = row["primary_audit_id"]
        related = tokens(row["related_audit_ids"], "audit", loc, "related_audit_ids")
        checks.require(primary in scope, loc, "primary_audit_id", "Choose an audit ID in declared scope.")
        checks.require(primary not in related, loc, "related_audit_ids", "Remove the primary audit ID.")
        for area in [primary, *related]:
            if area in scope:
                backlinks[area].add(key)
        tokens(row["requirement_ids"], "requirement", loc, "requirement_ids")
        classes = observations(row, loc, index, checks)
        checks.require(classes, loc, "evidence_ids", "Link at least one observation.")
        claim = row["evidence_class"]
        if claim in CLASSES[:3]:
            checks.require(claim in classes, loc, "evidence_class", "Link an observation supporting this claim class.")
        if row["type"] == "defect":
            checks.require(classes != {"E5"}, loc, "type", "Provide evidence beyond E5 or reclassify the claim.")
        graph[key] = tokens(row["dependencies"], "F", loc, "dependencies")
        places[key] = loc
        if row["disposition"] in MANDATORY:
            required.add(key)
    acyclic(graph, places, "dependencies", checks)
    return graph, places, backlinks, required


def coverage(text, scope, index, backlinks, checks):
    seen = set()
    dispositions = set()
    for loc, key, row in csv_rows(text, COVERAGE, checks):
        seen.add(key)
        checks.require(key in scope, loc, "audit_id", "Remove rows outside the declared scope.")
        classes = observations(row, loc, index, checks)
        checks.require(row["evidence_class"] == ";".join(sorted(classes)), loc, "evidence_class",
                       "List exactly the distinct linked classes in canonical order.")
        links = tokens(row["finding_ids"], "F", loc, "finding_ids")
        checks.require(set(links) == backlinks.get(key, set()), loc, "finding_ids",
                       "Reconcile both directions of all in-scope finding links.")
        status, applies = row["disposition"], row["applicability"]
        checks.require((status == "not_applicable") == (applies == "not_applicable"), loc, "applicability",
                       "Match exclusion to not_applicable applicability and disposition.")
        if status in REVIEWED:
            checks.require(applies == "applicable", loc, "applicability", "Resolve applicability before claiming review.")
            checks.require(classes.intersection(CLASSES[:3]) and "E5" not in classes, loc, "evidence_ids",
                           "Require E1/E2/E3 and no E5 for either fully reviewed disposition.")
            checks.require(bool(links) == (status == "reviewed_findings"), loc, "finding_ids",
                           "Match finding count to the reviewed disposition.")
        else:
            checks.require(substantive(row["limitations"]), loc, "limitations", "Give a limitation or exclusion rationale.")
        if status != "not_applicable":
            dispositions.add(status)
    checks.require(seen == scope, Location(COVERAGE), "audit_id", "Supply exactly the declared audit IDs.")
    if not dispositions and seen == scope:
        print("Warning - zero applicable areas. Complete coverage gives no substantive assurance.", file=sys.stderr)
    if dispositions <= REVIEWED:
        return "complete"
    return "blocked" if dispositions == {"blocked"} else "partial"


def roadmap(text, graph, places, required, checks):
    packages, locations, assignment = {}, {}, {}
    # Integer bit sets keep transitive reachability compact even for long chains.
    ancestors = {}
    for key, row, pos in records(text, ROADMAP, "# Remediation roadmap", "WP"):
        def links(field, kind):
            value = row[field]
            return tokens("" if value == "none" else value, kind, pos[field], field)

        for finding in links("Findings", "F"):
            checks.require(finding in graph and finding not in assignment, pos["Findings"], "Findings",
                           "Assign each existing finding to at most one primary resolution package.")
            assignment[finding] = key
        links("Requirements", "requirement")
        deps = links("Prerequisites", "WP")
        checks.require(row["Effort"] in EFFORT, pos["Effort"], "Effort", "Use a canonical effort value.")
        locations[key] = pos["Prerequisites"]
        packages[key] = deps
        mask = 1 << (len(packages) - 1)
        for dep in deps:
            if dep not in ancestors:
                checks.error(locations[key], "Prerequisites", "List each prerequisite package earlier in the roadmap.")
            else:
                mask |= ancestors[dep]
        ancestors[key] = mask
    acyclic(packages, locations, "Prerequisites", checks)
    bits = {key: i for i, key in enumerate(packages)}
    pending = list(required)
    visited = set()
    while pending:
        finding = pending.pop()
        if finding in visited or finding not in graph:
            continue
        visited.add(finding)
        package = assignment.get(finding)
        checks.require(package, places[finding], "disposition", "Assign mandatory work and its closure in roadmap Findings.")
        for dep in graph[finding]:
            pending.append(dep)
            other = assignment.get(dep)
            if package and other:
                checks.require(ancestors[package] & (1 << bits[other]), locations[package], "Prerequisites",
                               "Resolve finding dependencies here or in transitive prerequisite packages.")


def summary(text, mode, scope, status, checks):
    source = lines(text, REPORT)
    heading(source, REPORT, "# Final audit report")
    heading(source, REPORT, "## Audit summary")
    row, pos = fields(source, Location(REPORT, 1, 1))
    expected = {
        "Scope": {mode}, "Selected IDs": {"01-58" if mode == "full" else ";".join(sorted(scope))},
        "Coverage": {status}, "Release assessment": {"ready", "not_ready", "not_assessed"},
        "Review independence": {"independent", "limited", "none"}, "Code changes": {"none", "authorized"},
    }
    for field, allowed in expected.items():
        checks.require(row[field] in allowed, pos[field], field, "Use the canonical value matching scope and coverage.")
    checks.require(substantive(row["Validation limits"]), pos["Validation limits"], "Validation limits",
                   "State the limits of structural validation.")
    sections = {}
    current = None
    for number, line in source:
        loc = Location(REPORT, number, len(sections) + 1)
        if line.startswith("## "):
            current = line[3:]
            if current in sections or current == "Audit summary":
                raise Invalid(loc.message("section", "Remove duplicate section headings."))
            sections[current] = [loc, False]
        elif current is None:
            raise Invalid(loc.message("summary", "End the seven ordered fields with a section heading."))
        elif not line.startswith("#"):
            sections[current][1] = True
    for title in SECTIONS:
        loc, body = sections.get(title, (Location(REPORT), False))
        checks.require(body, loc, title, "Include this exact level-two heading and a nonempty body.")


class Once(argparse.Action):
    def __call__(self, parser, namespace, values, option_string=None):
        if getattr(namespace, self.dest) is not None:
            parser.error(f"Supply {option_string} only once.")
        setattr(namespace, self.dest, values)


def main(argv=None):
    parser = argparse.ArgumentParser(allow_abbrev=False, description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--scope", choices=("full", "focused"), action=Once, help="Default is full.")
    parser.add_argument("--ids", action=Once, help="Independently declared comma-separated focused IDs.")
    args = parser.parse_args(argv)
    mode = args.scope or "full"
    scope = CATALOG
    if mode == "full":
        if args.ids is not None:
            parser.error("--ids requires --scope focused")
    else:
        ids = (args.ids or "").split(",")
        scope = set(ids)
        if not scope <= CATALOG or len(ids) != len(scope):
            parser.error("Focused scope requires --ids with distinct comma-separated IDs from 01 through 58.")
    checks = Checks()
    name = "report"
    previous = csv.field_size_limit(MAX_FIELD_LENGTH)
    try:
        root = directory(args.directory.absolute())
        name = EVIDENCE
        index = evidence(read(root, name), checks)
        name = FINDINGS
        graph, places, backlinks, required = findings(read(root, name), scope, index, checks)
        name = COVERAGE
        status = coverage(read(root, name), scope, index, backlinks, checks)
        name = ROADMAP
        roadmap(read(root, name), graph, places, required, checks)
        name = REPORT
        summary(read(root, name), mode, scope, status, checks)
    except Invalid as exc:
        print(exc, file=sys.stderr)
        return 1
    except (OSError, ValueError, RuntimeError):
        print(Location(name).message("input", "Check directory, file access and input stability."), file=sys.stderr)
        return 2
    finally:
        csv.field_size_limit(previous)
    if checks.count:
        return 1
    print("Report structure valid.")
    return 0


if __name__ == "__main__":
    print(NOTICE, file=sys.stderr)
    sys.exit(main())
