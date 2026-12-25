# Release policy

Read this reference when classifying changes, designing version rules, setting up monorepo or ecosystem policies, or running a release checklist.

## Source of truth

Define one canonical application version source:

- **Static manifest:** `[project].version` (`pyproject.toml`), `[package].version` (`Cargo.toml`), `version` (root `package.json`), or `<Version>` (`Directory.Build.props`). Automate bumps through one release tool.
- **Tag-derived dynamic version:** `hatch-vcs` / `setuptools-scm` (Python), `MinVer` (.NET), or Git tags directly (Go). Removes release-bump commits entirely.
- **Version file + Git height:** `Nerdbank.GitVersioning` derives versions from `version.json` and commit height (no dependency on Git tags).

Treat auxiliary manifests (private frontend bundles, test harnesses, docs sites, internal packages) as internal metadata unless an artifact has its own independent release lifecycle and consumers.

## SemVer 2.0.0 rules and edge cases

Format: `MAJOR.MINOR.PATCH[-prerelease][+build]`

- **Precedence:** `1.0.0-alpha < 1.0.0-alpha.1 < 1.0.0-beta < 1.0.0-rc.1 < 1.0.0`.
- **Build metadata (`+build`):** Ignored when comparing version precedence (`1.0.0+001 == 1.0.0+20261225`). Many registries and Docker/OCI tags reject `+`, so keep `+build` out of container tags and use separate OCI labels instead.
- **Pre-`1.0.0` (`0.y.z`) policy:** Strict SemVer allows breaking changes at any `0.y.z` bump, while package resolvers add stricter caret rules:
  - npm and Cargo treat `^0.y.z` (`y > 0`) as `>=0.y.z <0.(y+1).0` (**minor** bump is breaking), and `^0.0.z` as `>=0.0.z <0.0.(z+1)` (**patch** bump is breaking).
  - Default `release-please` bumps `0.y.z` to `1.0.0` on a breaking change unless you explicitly set `"bump-minor-pre-major": true` (and `"bump-patch-for-minor-pre-major": true` if desired).
  - Explicitly document your `0.y.z` breaking-change policy and align every release tool to it.
- **CalVer vs. SemVer:** Use SemVer for libraries, SDKs, APIs, and apps with compatibility contracts. CalVer (`YYYY.MM.PATCH`) fits rolling-release distributions, data snapshots, or SaaS apps without backward-compatibility guarantees; document the choice clearly rather than mixing schemes.

## Conventional Commits 1.0.0

Format:

```text
type(scope): imperative description
```

| Type | Default release effect | Use |
|---|---|---|
| `feat` | `MINOR` | Backward-compatible user or API capability |
| `fix` | `PATCH` | User-visible or operational defect correction |
| `perf` | `PATCH` (or none; document) | Measurable performance improvement |
| `revert` | `PATCH` (depends on reverted commit) | Revert of a prior change |
| `refactor` | none | Internal restructuring without behavior change |
| `test` | none | Test-only changes |
| `docs` | none | Documentation-only changes |
| `build` | none | Dependencies, Docker, packaging, or build system |
| `ci` | none | GitHub Actions and delivery automation |
| `chore` | none | Maintenance that fits no more precise type |

- Mark breaking changes with `!` (`feat(api)!: drop v1 endpoints`) **or** a `BREAKING CHANGE: <reason>` footer (triggers `MAJOR` on `>=1.0.0`, or your configured `0.y.z` rule).
- Scopes name durable architectural subsystems (`api`, `auth`, `cli`, `config`, `core`, `db`, `docker`, `jobs`, `net`, `search`, `storage`, `ui`, `deploy`, `github`). Avoid mirroring every directory.
- **Squash-merge repositories:** Because individual PR commits are discarded when squashed, validate **PR titles** in CI (for example `amannn/action-semantic-pull-request` — set `on.pull_request.types: [opened, edited, synchronize, reopened]` because GitHub's default excludes `edited`) and set GitHub's squash commit message default to PR title + body/description.

## Ecosystem-specific rules

| Ecosystem | Requirement / difference | Recommended approach |
|---|---|---|
| **Python (PEP 440)** | Strict SemVer `-rc.1` / `-dev.1` normalize to `1.2.3rc1` / `1.2.3.dev1`; `+build` creates local versions rejected by PyPI | Use PEP 440-compliant tools (`hatch-vcs`, `setuptools-scm`, `python-semantic-release`, `release-please`) and match Git tags cleanly |
| **Go Modules** | Major versions `>= v2` **must** append `/v2`, `/v3`, ... to the module path in `go.mod` and imports; never retag or delete a published version | Tag `v2.0.0` (or `submod/v2.0.0`) only when module path matches; use a new patch or `retract` directive for a bad release |
| **Rust / Cargo** | Workspaces may share a version (`version.workspace = true`) or version crates independently | Use `release-plz` or `cargo-release`; verify `cargo semver-checks` for public libraries |
| **npm / pnpm monorepos** | Lockstep (single repo version) vs. independent per-package versions | Use `Changesets` or `release-please` monorepo mode; use unambiguous tags (`<pkg>@X.Y.Z` or `<pkg>/vX.Y.Z`) |
| **Docker / OCI** | `+` is illegal in OCI image tags; `:latest` is mutable | Tag `<version>` (without `+`) + `sha-<full-sha>`; deploy by digest `@sha256:...` |

## Modern release checklist

1. Verify clean tree, protected release branch, up-to-date remote, and current version.
2. Confirm CI checks (tests, lint, type checks, security/dependency scans) passed on the exact commit.
3. Verify Conventional Commit / PR title classification and breaking-change migration notes.
4. Derive or bump the canonical version once via the release tool; **get explicit approval** before tagging or publishing.
5. Build once with injected provenance (`SOURCE_DATE_EPOCH` when reproducible; keep `environment` out of the artifact).
6. For OCI images: push once (capturing `@sha256:...`), attest provenance/SBOM (`actions/attest`), and sign the **pushed** digest with `cosign`. For packages/binaries: generate checksums and attestations before release publication.
7. For GitHub **Immutable Releases**: create a **draft** release first, upload/attach all release assets (and verify digests), then **publish** (immutable releases lock assets on publish; with `release-please`, use `draft: true` and `force-tag-creation: true` if uploading assets before publishing).
8. Publish packages via OIDC Trusted Publishing (or `GITHUB_TOKEN` + `packages: write` for GHCR).
9. Deploy with runtime `environment` injected; verify `/api/version` provenance and `/health/ready` separately.
10. Retain the previous rollback digest or full Git SHA.

Never include secrets, credentials, personal data, local databases, logs, diagnostics, or source backups in release artifacts or Git history.
