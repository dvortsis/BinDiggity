#!/usr/bin/env python3
"""Write THIRD_PARTY_NOTICES.txt and a CycloneDX SBOM for what BinDiggity ships.

Covers the normal and build dependencies of the two shipped binaries for one
target, the C/C++ sources vendored inside those crates (their licence files are
found recursively), and the production npm packages bundled into the UI.
Test-only packages are left out. Standard library only; needs `cargo` with the
dependencies already fetched and `npm ci` already run.
"""
import argparse
import hashlib
import json
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
BINARIES = ("bindiggity-desktop", "bindiggity-media-worker")
PREFIXES = ("license", "licence", "copying", "notice", "copyright", "unlicense")
SOURCE_SUFFIXES = {".rs", ".c", ".h", ".cc", ".cpp", ".py", ".go", ".pl", ".js", ".ts"}


def licence_texts(directory):
    """Distinct licence texts under a package, vendored sources included."""
    found = {}
    for path in sorted(directory.rglob("*")):
        relative = path.relative_to(directory)
        if (
            path.name.lower().startswith(PREFIXES)
            and path.suffix.lower() not in SOURCE_SUFFIXES
            and path.is_file()
            and "node_modules" not in relative.parts
        ):
            text = path.read_text("utf-8", "replace").strip()
            if text:
                found.setdefault(text, relative.as_posix())
    return [(name, text) for text, name in found.items()]


def cargo_packages(target):
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target],
            cwd=ROOT,
        )
    )
    packages = {p["id"]: p for p in meta["packages"]}
    # `cargo tree` resolves features for the shipped binaries alone. The metadata
    # graph would also include crates that only the test simulator switches on.
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "--target", target, "-e", "normal,build"]
        + ["--prefix", "none", "--format", "{p}"]
        + [arg for name in BINARIES for arg in ("-p", name)],
        cwd=ROOT,
        text=True,
    )
    shipped = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    seen = {i for i, p in packages.items() if (p["name"], "v" + p["version"]) in shipped}
    if not {p["name"] for p in map(packages.get, seen)}.issuperset(BINARIES):
        sys.exit("shipped binaries not found in cargo metadata")
    checksums = lock_checksums()
    for package in (packages[i] for i in seen):
        if package["source"] is not None:
            yield {
                "name": package["name"],
                "version": package["version"],
                "license": package["license"] or f"see {package['license_file']}",
                "purl": f"pkg:cargo/{package['name']}@{package['version']}",
                "sha256": checksums.get((package["name"], package["version"])),
                "texts": licence_texts(pathlib.Path(package["manifest_path"]).parent),
            }


def lock_checksums():
    import tomllib

    lock = tomllib.loads((ROOT / "Cargo.lock").read_text("utf-8"))
    return {(p["name"], p["version"]): p.get("checksum") for p in lock["package"]}


def npm_packages():
    frontend = ROOT / "frontend"
    lock = json.loads((frontend / "package-lock.json").read_text("utf-8"))
    for key, entry in lock["packages"].items():
        if not key or entry.get("dev") or entry.get("devOptional"):
            continue
        directory = frontend / key
        if not directory.is_dir():
            if entry.get("optional"):
                continue
            sys.exit(f"{key} is not installed; run npm ci in frontend/ first")
        name = key.rpartition("node_modules/")[2]
        yield {
            "name": name,
            "version": entry["version"],
            "license": entry.get("license", "unknown"),
            "purl": f"pkg:npm/{name.replace('@', '%40')}@{entry['version']}",
            "sha256": None,
            "texts": licence_texts(directory),
        }


# Licences approved for software from outside Cargo and npm. cargo-deny holds the crates to the
# list in deny.toml. Add one here only after reading its terms.
APPROVED_EXTRA = {
    "BSD-3-Clause",
    "GPL-3.0-or-later WITH GCC-exception-3.1",
    "LGPL-2.1-or-later",
    "MIT AND BSD-3-Clause",
    "ZPL-2.1",
}


def extra_packages(path):
    """Software added to an image outside Cargo and npm, such as Debian builds.

    The file is a JSON list of objects with `name`, `version`, `license` and
    `purl`, and `texts`: licence files relative to that JSON file.
    """
    for entry in json.loads(path.read_text("utf-8")):
        if not entry["texts"]:
            sys.exit(f"{path}: {entry['name']} lists no licence text")
        if entry["license"] not in APPROVED_EXTRA:
            sys.exit(f"{path}: the licence of {entry['name']}, {entry['license']}, is not approved")
        texts = [(n, (path.parent / n).read_text("utf-8", "replace").strip()) for n in entry["texts"]]
        yield {**{k: entry[k] for k in ("name", "version", "license", "purl")}, "sha256": None, "texts": texts}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--target", default="x86_64-unknown-linux-gnu")
    parser.add_argument("--out", type=pathlib.Path, required=True)
    parser.add_argument(
        "--extra", type=pathlib.Path, action="append", default=[], help="JSON list of other shipped software"
    )
    args = parser.parse_args()
    packages = [*cargo_packages(args.target), *npm_packages()]
    for path in args.extra:
        packages.extend(extra_packages(path))
    packages.sort(key=lambda p: (p["name"], p["version"]))
    args.out.mkdir(parents=True, exist_ok=True)

    # Identical texts are printed once and referenced by number.
    numbers, lines = {}, []
    lines += [
        "Third-party software in BinDiggity",
        "==================================",
        "",
        f"{len(packages)} packages. Each lists its declared licence and the numbered texts below.",
        "",
    ]
    for package in packages:
        refs = [
            str(numbers.setdefault(text, len(numbers) + 1)) for _, text in package["texts"]
        ]
        where = ", ".join(refs) or "none included in the package"
        lines.append(f"{package['name']} {package['version']} - {package['license']} - texts: {where}")
    for text, number in numbers.items():
        lines += ["", "-" * 78, f"[{number}]", "", text]
    (args.out / "THIRD_PARTY_NOTICES.txt").write_text("\n".join(lines) + "\n", "utf-8")

    components = []
    for package in packages:
        component = {
            "type": "library",
            "bom-ref": package["purl"],
            "name": package["name"],
            "version": package["version"],
            "purl": package["purl"],
            "licenses": [{"license": {"name": package["license"]}}],
        }
        if package["sha256"]:
            component["hashes"] = [{"alg": "SHA-256", "content": package["sha256"]}]
        components.append(component)
    # No timestamp or random serial, so the same lockfiles give the same file.
    lock_digest = hashlib.sha256(
        (ROOT / "Cargo.lock").read_bytes() + (ROOT / "frontend/package-lock.json").read_bytes()
    ).hexdigest()
    sbom = {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "component": {
                "type": "application",
                "name": "bindiggity",
                "version": "0.1.0",
                "licenses": [{"license": {"id": "GPL-3.0-or-later"}}],
            },
            "properties": [
                {"name": "bindiggity:target", "value": args.target},
                {"name": "bindiggity:lockfiles-sha256", "value": lock_digest},
            ],
        },
        "components": components,
    }
    (args.out / "sbom.cdx.json").write_text(json.dumps(sbom, indent=1) + "\n", "utf-8")
    missing = [p["name"] for p in packages if not p["texts"]]
    print(f"{len(packages)} packages, {len(numbers)} distinct licence texts")
    if missing:
        print("no licence file in package (declared licence recorded):", ", ".join(missing))


if __name__ == "__main__":
    main()
