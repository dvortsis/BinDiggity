# BinDiggity

A private, single-user Usenet binaries browser. It crawls newsgroup headers from your own NNTP provider, reconstructs and groups the posted files, and lets you browse, preview and download them from one web interface. It runs as a hardened Docker/Unraid container, as a service on Linux, or as a local Windows process.

**Status: pre-release, in active development.** The core journey (add provider, follow group, crawl, browse, preview, download) works end to end. Several plan requirements are not built yet and there is no signed installer or published image. See [what is and is not implemented](docs/specifications/PLAN_AMENDMENTS_v21.1.md) and the latest [audit report](audit-report-2026-12-26/FINAL_AUDIT_REPORT.md) with [what became of its findings](audit-report-2026-12-26/REVIEW.md). A later report measured [daily use with 100 million posts](audit-report-2026-12-26-daily-use/EXECUTIVE_SUMMARY.md) and has [its own review](audit-report-2026-12-26-daily-use/REVIEW.md).

## Known limits today

- NZB export is the only handoff to SABnzbd or NZBGet; there is no direct connection to them.
- The catalog is SQLite only. It is fast to about 100k files per query population and slows beyond that; the RocksDB cold tier that fixes this is built but not connected.
- Provider passwords are always encrypted at rest on Windows (DPAPI). On Linux and Docker they are encrypted only if you set `BINDIGGITY_VAULT_KEY_FILE`; otherwise file permissions protect them.
- Videos that the browser cannot play directly are repackaged or converted, by a sandboxed FFmpeg. Conversion is off until you allow it in Settings.

## Layout

| Path | Contents |
|---|---|
| `crates/contracts` | Shared IDs, wire DTOs, error taxonomy (frozen) |
| `crates/engine` | NNTP client, catalog, reconstruction, query, grouping, retrieval, media, jobs, policies, storage |
| `crates/cold-store` | RocksDB cold tier (built, not yet used by the runtime) |
| `crates/media-worker` | Sandboxed image decoder (AppContainer + Job Object on Windows; Landlock + seccomp on Linux) |
| `crates/video-job` | FFmpeg jobs and their arguments, shared by the worker and the launcher |
| `crates/server` | HTTP, SSE and Range API with same-origin authentication |
| `crates/desktop` | `bindiggity-app` launcher binary |
| `frontend` | React + TypeScript + Vite user interface |
| `migrations` | SQLite schema, forward-only |
| `docs` | Plan, architecture, security model, deployment guide |

## Build and test

Requires Rust 1.99.1 (pinned in `rust-toolchain.toml`), a C++ toolchain with `clang` for RocksDB, Node 22 and Python 3.12 with PyYAML.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --workspace --bins --locked   # the test suites launch these binaries
cargo test --workspace --locked
python scripts/validate_traceability.py
python scripts/audit_lockfiles.py
cd frontend && npm ci && npm run build && npm test
```

## Run

[Install BinDiggity](docs/INSTALL.md) helps you choose between Windows, Linux, Docker and Unraid, with steps for each. Environment variables, backup and upgrade steps are in [docs/DEPLOYMENT.md](docs/DEPLOYMENT.md). To create the administrator password hash:

```sh
printf '%s\n' 'your password' | bindiggity-app --hash-password > admin.hash
```

Logs go to standard error. Set `BINDIGGITY_LOG` to `warn`, `info` (default) or `debug`.

## Documentation

- [Master plan v21](docs/specifications/USENET_BROWSER_MASTER_PLAN_v21.md) and its [amendments and current status](docs/specifications/PLAN_AMENDMENTS_v21.1.md)
- [Architecture](docs/ARCHITECTURE.md), [data model](docs/DATA_MODEL.md), [security model](docs/SECURITY_MODEL.md)
- [Installation](docs/INSTALL.md) and [deployment](docs/DEPLOYMENT.md)
- [Contributor and agent rules](AGENTS.md)

## Licence

BinDiggity is free software under the [GNU General Public License, version 3](LICENSE) or, at your option, any later version. It comes with no warranty.

The Docker image also contains third-party software under its own licences. They are listed in `/app/third-party/THIRD_PARTY_NOTICES.txt`, and FFmpeg's licence and source are in `/app/third-party/ffmpeg/`.

## Security

Report vulnerabilities privately to the repository owner through GitHub's private vulnerability reporting rather than a public issue.
