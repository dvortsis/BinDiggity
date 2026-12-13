# Product Requirements Index

Authoritative prose lives in [USENET_BROWSER_MASTER_PLAN_v21.md](specifications/USENET_BROWSER_MASTER_PLAN_v21.md) (§1, Appendices A–K) and machine-readable status lives in [registry.yaml](requirements/registry.yaml).

## Summary of 401 Requirements
- **PRD-001..014 (14):** Core browser, reconstruction, shared attribute registry, universal viewer, multi-group crawl/search, bulk downloads, archive metadata discovery, reversible policies, private storage root, Windows + Docker/Unraid parity, 30 WCAG 2.2 AA themes, billion-scale architecture, reuse-first, NZB import/export.
- **DAT-001..022 (22), SEC-001..025 (25), NNT-001..025 (25), ALG-001..028 (28), QA-001..030 (30), DEP-001..020 (20):** 150 mandatory inherited invariants.
- **EFM-001..039 (39):** Failure-aware provider discovery, exceptional postings, grouping ambiguity, stale selections, idempotent recovery, filesystem publication.
- **FIC-001..054 (54):** Cross-feature identity, field contract, set gate vs member selector, 3-valued `UNKNOWN` logic, nonempty `ALL`, correlated `ANY`, known-empty `NONE`, branch refinement, frozen action manifests, policy axes.
- **MRC-001..038 (38):** Single-flight media retrieval, priority/prefetch, extent mapping, lazy thumbnails, RFC 9110 Range playback/seek, cache eviction & privacy. *(MRC-025 SuperGreen QSV/Plex is conditional on `hw_accel_shipped`.)*
- **SRL-001..038 (38):** Physical catalog growth, write-on-change, WAL lifecycle, unified per-volume reservations, scratch/cache cleanup, pruning, tiered backup/restore.
- **AID-001..038 (38):** Safe enrichment, grouping evidence ladder, bounded adaptive controller, pause/schedule semantics, progressive onboarding.
- **CFW-001..030 (30):** Provider contribution dashboard, primary/fill limits, virtual scopes, saved searches, bookmarks, new-since-reviewed, duplicate comparison, offline browsing, supplemental NZB recovery. *(CFW-006, CFW-018, CFW-020 conditional on shipped feature flags.)*
