---
name: semantic-versioning
description: "Manage Semantic Versioning (SemVer 2.0.0), Conventional Commits, automated releases, build provenance, supply-chain attestations (SLSA/OIDC/Sigstore), OCI/Docker image traceability, prerelease channels, monorepo versioning, and safe commit-history audits. Use when defining or updating release policy, configuring CI/CD release workflows, exposing deployed build identity, or auditing and normalizing Git commit history."
metadata:
  version: "2.0.0"
  updated: "2026-12-25"
---

# Semantic Versioning and Build Provenance

Maintain a verifiable chain from source change to deployed artifact:

```text
Conventional Commit / PR title -> SemVer 2.0.0 -> protected tag & release -> attested artifact -> runtime provenance
```

## Core invariants

- **Single authoritative version source:** Keep one canonical version (for example `pyproject.toml`, `Cargo.toml`, or root `package.json`), derive it from Git tags (`hatch-vcs`, `setuptools-scm`, `MinVer`, Go modules), or use `version.json` + Git height (`Nerdbank.GitVersioning`). Never maintain two independent version sources.
- **SemVer 2.0.0 + explicit `0.y.z` policy:** Use `MAJOR.MINOR.PATCH[-prerelease][+build]`. Build metadata (`+build`) never affects precedence and is invalid in OCI/Docker tags. Explicitly align pre-`1.0.0` rules (npm/Cargo treat `0.y.z` minor bumps and `0.0.z` patch bumps as breaking).
- **Conventional Commits 1.0.0:** Use `type(scope): imperative description`; mark breaking changes with `!` or a `BREAKING CHANGE:` footer. On squash-merge repositories, enforce Conventional Commits on **PR titles**.
- **Separate product vs. internal manifests:** Assign an independent version and tag prefix (`<pkg>@X.Y.Z` or `<pkg>/vX.Y.Z`) only when an artifact ships on its own lifecycle.
- **Never commit a manual Git SHA:** Inject commit SHAs and timestamps at build time only.
- **Explicit approval before irreversible actions:** Inspect, plan, and propose first. Require explicit human approval before creating/pushing release tags, publishing packages or images, moving tags, or force-pushing rewritten history. In CI, merging the Release PR or approving a protected GitHub Environment satisfies this gate.

For commit types, scopes, `0.y.z`, PEP 440, Go `/v2+`, monorepos, and release checklists, read [references/release-policy.md](references/release-policy.md).

## Choose a release strategy

| Strategy | Best for | Examples | Protected-branch / CI fit |
|---|---|---|---|
| **Release-PR orchestrator (recommended default)** | Teams with protected `main`, rulesets, and required reviews | `release-please`, `Changesets`, `release-plz` | Opens a bot PR; use a scoped GitHub App token so PR checks and tag-triggered workflows run automatically (default `GITHUB_TOKEN` skips triggering downstream workflows) |
| **Commit-driven tagger/releaser** | Repos automating version calculation from commit history | `semantic-release`, `python-semantic-release` | Tag-only mode or scoped GitHub App token when rulesets block direct bot pushes |
| **Tag-derived / height-derived version** | Libraries removing version-bump commits | `hatch-vcs`, `setuptools-scm`, `MinVer`, Go modules; `Nerdbank.GitVersioning` (`version.json` + Git height) | Zero bump commits; `git-cliff` pairs well for changelogs and `goreleaser` publishes an existing tag |

## Build provenance and runtime exposure

Every deployable artifact captures immutable build identity:

- semantic version (`version`);
- full Git SHA (`gitSha`, 40-char SHA-1 or 64-char SHA-256) and short display form (`gitShaShort`);
- UTC ISO 8601 build timestamp (`builtAt`, derived from `SOURCE_DATE_EPOCH` when reproducible builds are required).

**Keep `environment` out of the artifact itself.** Inject `environment` (`development`, `staging`, `production`) at **deploy/runtime** so the exact same artifact/digest promotes cleanly across environments. Fail production builds if required build identity is missing; keep health/readiness endpoints (`/health/ready`) separate from build identity (`/api/version` or `<cli> --version`).

**Exposure policy:** Never return credentials, private repo URLs, or arbitrary environment variables. On public internet-facing routes, expose detailed build metadata only intentionally or gate it behind authentication/internal networks.

## Supply-chain and release automation invariants

- Release only after required CI passes on the protected branch; build and test in an **unprivileged job**, and publish in a **separate minimal-privilege job** that verifies artifact digests.
- Enforce default-deny `permissions: {}`, SHA-pinned actions, `cancel-in-progress: false` concurrency, protected Environments, **GitHub Immutable Releases**, and **OIDC Trusted Publishing** where supported (PyPI, npm, crates.io, NuGet). Note: GHCR uses `GITHUB_TOKEN` with `packages: write`, not external OIDC Trusted Publishing.
- Emit SLSA provenance and SBOM attestations (`actions/attest`, noting that GitHub artifact attestations alone reach SLSA Build L2; L3 requires isolated reusable-workflow builders).
- Use `X.Y.Z-dev.N` and `X.Y.Z-rc.N`. Keep release-channel labels outside container images so the **same digest** promotes cleanly; for packages whose manifest/filename embeds the version, cut final `X.Y.Z` on the release commit (or tag-derived rebuild from the exact tested commit), re-verify, and re-attest.

For hardened GitHub Actions workflows, BuildKit/OCI traceability, `cosign` signing & verification, SLSA attestations, and runtime metadata patterns, read [references/implementation.md](references/implementation.md).

## Historical commit audit vs. rewrite

Auditing history is always safe; rewriting changes SHAs and breaks trust. Never rewrite shared, public, signed, deployed, attested, or compliance-bound history. On squash-merge repos, enforce PR titles instead. When a rewrite is justified, follow [references/history-rewrite.md](references/history-rewrite.md) — using an external mirror/bundle backup before `git filter-repo` (which rewrites all refs and removes `origin`), never deprecated `git filter-branch`.

## Authoritative references

- [Semantic Versioning 2.0.0](https://semver.org/)
- [Conventional Commits 1.0.0](https://www.conventionalcommits.org/)
- [Python Packaging — Version Specifiers (PEP 440)](https://packaging.python.org/en/latest/specifications/version-specifiers/)
- [Go Modules — Major Version Suffixes](https://go.dev/doc/modules/major-version)
- [GitHub Actions — Artifact Attestations](https://docs.github.com/en/actions/concepts/security/artifact-attestations)
- [GitHub — Immutable Releases](https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases)
- [PyPI Trusted Publishing (OIDC)](https://docs.pypi.org/trusted-publishers/)
- [OCI Image Annotations](https://specs.opencontainers.org/image-spec/annotations/)
- [SLSA Specification v1.2](https://slsa.dev/spec/v1.2/)
- [Sigstore Cosign Documentation](https://docs.sigstore.dev/cosign/)
