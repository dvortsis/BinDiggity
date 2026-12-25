# Implementation patterns

Read this reference when setting up automated releases, GitHub Actions workflows, OIDC Trusted Publishing, SLSA attestations, Docker/OCI signing, prerelease promotion, or runtime provenance endpoints. Replace placeholders and pin exact SHAs/versions for your repository.

## Release orchestrators and protected branches

Modern repositories protect `main` with GitHub Rulesets (required PRs, status checks, signed commits, no force-pushes):

- **Release-PR orchestrators (recommended):**
  - `release-please` (Google): opens/updates a Release PR with version bumps + changelog. **Important:** commits/tags/releases created with the default `GITHUB_TOKEN` do **not** trigger downstream workflows (CI checks on the Release PR may stall, and tag-triggered publish jobs won't fire). Use a narrowly scoped **GitHub App token** (`actions/create-github-app-token`), or run publish steps inside the same workflow **run** (chained via `needs:`).
  - `Changesets` (JS/TS monorepos): authors declare bump intent per PR via markdown files; a Release PR aggregates bumps and changelogs.
  - `release-plz` (Rust): opens Release PRs, checks API compatibility (`cargo-semver-checks`), and publishes crates.
- **Direct commit-driven tools (`semantic-release`, `python-semantic-release`):**
  - If `main` forbids direct bot pushes, run in tag-only mode (no version-bump commit back to `main`) or use a narrowly scoped GitHub App token allowed by the ruleset — never a personal classic PAT.
- **Tag-publishing / changelog helpers:**
  - `goreleaser` builds and publishes artifacts for an **existing** Git tag (it does not decide the next SemVer version itself).
  - `git-cliff` generates changelogs (and can compute a recommended bump) from Conventional Commits.

## Build inputs and reproducibility

Derive build-time provenance once in CI and reuse it across every build, label, and attestation step:

```text
APP_VERSION        canonical semantic version (e.g., 1.4.2; omit prerelease channel suffix from OCI labels if promoting the same digest)
GIT_SHA            full checked-out revision (40-char SHA-1 or 64-char SHA-256)
GIT_SHA_SHORT      display form (typically 7–12 hex chars)
SOURCE_DATE_EPOCH  Unix epoch seconds of the commit/release (for reproducible builds)
BUILD_TIMESTAMP    UTC ISO 8601 timestamp (derive from SOURCE_DATE_EPOCH when reproducibility matters)
```

- Inject `DEPLOY_ENVIRONMENT` at deploy/runtime rather than baking it into the artifact (see `SKILL.md`).

In GitHub Actions, verify checkout semantics on every event: on `pull_request`, `github.sha` points to the synthetic merge commit, not the PR head commit. Release jobs must check out the exact release tag/commit.

Never write the Git SHA back into tracked source files. Pass non-secret provenance via build args, linker flags (`-ldflags "-X ..."`), or untracked generated metadata.

## Runtime provenance exposure

Expose build identity via a dedicated endpoint (for example `/api/version`) or CLI flag (`--version --json`), separate from health/readiness probes (`/api/health/ready`):

```json
{
  "version": "1.4.2",
  "gitSha": "a13f9c2d741a3855d41b6f22a576f79349ad3051",
  "gitShaShort": "a13f9c2",
  "builtAt": "2026-12-25T18:00:00Z",
  "environment": "staging"
}
```

- Validate at startup/compile time: `gitSha` is 40 or 64 hex chars, `builtAt` is UTC ISO 8601, `environment` is injected at runtime and belongs to the allowed set.
- Local dev may use clearly marked defaults (`environment: "development"`, `gitSha: "unknown"`, `dirty: true` if uncommitted changes exist). Production builds must fail if required build identity is missing.
- Apply the exposure policy from `SKILL.md` (no secrets, private URLs, or internal dependency details; consider auth/internal routing for detailed fields on public services).

## Hardened GitHub Actions release workflows

Apply these invariants to all release workflows:

- Top-level `permissions: {}` (deny by default); grant minimal permissions per job only.
- `actions/checkout` with `persist-credentials: false` unless the job explicitly pushes tags/commits, and `fetch-depth: 0` when deriving versions or changelogs from history.
- Pin every third-party action to a full 40-char commit SHA with a version comment (kept current via Dependabot/Renovate). Never assume a moving major tag is immutable.
- `concurrency` group with `cancel-in-progress: false` on release jobs so in-flight releases are never aborted half-published.
- Publish through a protected GitHub **Environment** with required reviewers or deployment branch rules.
- Use **OIDC Trusted Publishing** (`id-token: write`) for PyPI, npm, crates.io, and NuGet. For **GHCR**, use `GITHUB_TOKEN` with `packages: write` (and `artifact-metadata: write` only if pushing artifact metadata).
- Enable GitHub **Immutable Releases** and tag protection rulesets covering **every** tag convention the repo emits (`refs/tags/v*`, `refs/tags/**/*@*` for scoped npm tags like `@acme/ui@1.2.3`, `refs/tags/**/v*` for Go submodules, and `refs/tags/*-v*` for `release-please` component tags).

### Variant A: Packages and binaries (split build & publish)

Gate `build` and `publish` on the release job's `release_created` output so routine merges to `main` never publish:

```yaml
permissions: {}

concurrency:
  group: release-${{ github.ref }}
  cancel-in-progress: false

jobs:
  release:
    if: github.ref == 'refs/heads/main' && github.event_name == 'push'
    runs-on: ubuntu-latest
    permissions:
      contents: write
      pull-requests: write
      issues: write
    outputs:
      release_created: ${{ steps.rp.outputs.release_created }}
      tag_name: ${{ steps.rp.outputs.tag_name }}
    steps:
      - id: rp
        uses: googleapis/release-please-action@<pinned-sha> # pin current release SHA
        # with:
        #   token: ${{ steps.app-token.outputs.token }} # scoped GitHub App token so checks/tag workflows fire
        # Configure draft: true + force-tag-creation: true when using Immutable Releases

  build:
    needs: release
    if: needs.release.outputs.release_created == 'true'
    runs-on: ubuntu-latest
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@<pinned-sha>
        with:
          ref: ${{ needs.release.outputs.tag_name }}
          fetch-depth: 0
          persist-credentials: false
      # Run tests, derive SOURCE_DATE_EPOCH + version, build artifact once, upload artifact + SHA-256 digest

  publish:
    needs: [release, build]
    runs-on: ubuntu-latest
    environment: production-release
    permissions:
      contents: write
      id-token: write
      attestations: write
    steps:
      # Download artifact, verify SHA-256 matches build job output
      # Attest provenance & SBOM via actions/attest
      # Upload assets to DRAFT GitHub Release -> publish release (Immutable Releases)
      # Publish package via OIDC Trusted Publishing
```

### Variant B: Multi-arch OCI / Docker images

Extends Variant A's top-level `permissions: {}`, `concurrency`, and `release` job. Tests run in an unprivileged job first. Then one isolated build-and-push job builds once, pushes, captures the returned manifest **digest** (`@sha256:...`), attests, and signs that exact pushed digest:

```yaml
jobs:
  test:
    runs-on: ubuntu-latest
    permissions:
      contents: read
    steps:
      - uses: actions/checkout@<pinned-sha>
        with:
          persist-credentials: false
      # Run tests, lint, and security checks (no registry write permissions)

  image:
    needs: [release, test]
    if: needs.release.outputs.release_created == 'true'
    runs-on: ubuntu-latest
    environment: production-release
    permissions:
      contents: read
      packages: write
      id-token: write
      attestations: write
      artifact-metadata: write # needed by actions/attest when push-to-registry is enabled
    steps:
      - uses: actions/checkout@<pinned-sha>
        with:
          ref: ${{ needs.release.outputs.tag_name }}
          persist-credentials: false
      # 1. docker/login-action to ghcr.io with GITHUB_TOKEN
      # 2. docker/build-push-action (push: true, provenance: mode=max, sbom: true)
      #    Tag with <version> (no +build) AND sha-<full-sha>; capture steps.push.outputs.digest
      # 3. Attest pushed digest with actions/attest (optional alongside BuildKit provenance)
      # 4. Sign pushed digest with keyless cosign:
      #    cosign sign --yes ghcr.io/<owner>/<app>@${{ steps.push.outputs.digest }}
```

## SLSA v1.2 attestations and SBOMs

- Prefer **`actions/attest`** for new implementations (it supersedes the legacy separate `actions/attest-build-provenance` and `actions/attest-sbom` workflow pattern; check current docs when adopting).
- **SLSA levels:** GitHub artifact attestations alone establish **SLSA Build Level 2**. Reaching **SLSA Build Level 3** requires an isolated, non-tamperable reusable workflow builder (for example the `slsa-framework` SLSA GitHub generator).
- **Private repo note:** GitHub artifact attestations availability depends on your GitHub plan/visibility (public repos are free; private repos require supported Enterprise/plan features).
- Document consumer verification pinned to the **exact release workflow**:
  ```bash
  gh attestation verify <artifact-file> \
    --repo <owner>/<repo> \
    --signer-workflow <owner>/<repo>/.github/workflows/release.yml

  gh attestation verify oci://ghcr.io/<owner>/<app>@sha256:<digest> \
    --repo <owner>/<repo> \
    --signer-workflow <owner>/<repo>/.github/workflows/release.yml
  ```

## Docker / OCI annotations, signing, and verification

Build once (multi-arch manifest index for `linux/amd64` + `linux/arm64`) and tag the **same manifest digest** with SemVer and a full-SHA tag (note: full-SHA tags are unique by convention — **digests `@sha256:...` are the only truly immutable identifiers**):

```text
ghcr.io/<owner>/<app>:1.4.2
ghcr.io/<owner>/<app>:sha-a13f9c2d741a3855d41b6f22a576f79349ad3051
```

- `provenance: mode=max` and `sbom: true` in `docker/build-push-action`.
  - **Security warning:** Docker BuildKit `mode=max` exposes **all** build argument (`ARG`) values in the provenance attestation — there is no automatic secret filter. **Never pass secrets, tokens, or credentials via `ARG` / `--build-arg`.** Use BuildKit secret mounts (`--mount=type=secret,...`) instead.
- Standard OCI labels:
  ```text
  org.opencontainers.image.version=<semantic version without +build or channel suffix if promoting digests>
  org.opencontainers.image.revision=<full Git SHA>
  org.opencontainers.image.created=<UTC ISO 8601 timestamp>
  org.opencontainers.image.source=<repository URL>
  org.opencontainers.image.title=<image title>
  org.opencontainers.image.licenses=<SPDX expression>
  ```
- **Digest verification with exact release workflow identity:**
  ```bash
  cosign verify ghcr.io/<owner>/<app>@sha256:<digest> \
    --certificate-identity="https://github.com/<owner>/<repo>/.github/workflows/release.yml@refs/heads/main" \
    --certificate-oidc-issuer="https://token.actions.githubusercontent.com"
  ```
  (Match `@refs/tags/<tag>` when the signing workflow runs from a tag ref.)
- **Base images:** Pin base images by digest (`FROM python:3.12-slim@sha256:<digest>`) in production and keep them updated via Renovate/Dependabot.
- **No `:latest` reliance:** Never deploy, roll back, or verify provenance using `:latest`.

## Prerelease channels and promotion

- Development channel: `X.Y.Z-dev.N` (Python PEP 440: `X.Y.Z.devN`).
- Release candidate channel: `X.Y.Z-rc.N` (Python PEP 440: `X.Y.ZrcN`).
- Final release: `X.Y.Z`.

Increment `N` monotonically per release line. Publish prereleases with the GitHub prerelease flag and separate registry dist-tags (`next`, `rc`). Handle promotion honestly by artifact type:

- **OCI containers:** Keep release-channel names (`rc`, `stable`) in **tags only**, not baked into image labels or binaries. Promoting an RC digest means tagging the **RC commit itself** as final (avoiding a separate version-bump commit whose `gitSha` differs from the image); set the final tag explicitly if your release tool expects a bump commit.
- **Versioned packages (Python wheels, npm tarballs, Cargo crates):** Package filenames and internal metadata embed the version string, so an RC artifact cannot be renamed to final.
  - With **tag-derived versioning** (`hatch-vcs`, `setuptools-scm`, `MinVer`, Go), tag the **exact tested commit** as `vX.Y.Z` and rebuild/verify/attest from that tag.
  - With a **static manifest** (`package.json`, `Cargo.toml`, `pyproject.toml`), merge the final `X.Y.Z` bump PR from the tested code (zero functional changes), run CI, build once, verify, and attest.
