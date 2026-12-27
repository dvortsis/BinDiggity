#!/usr/bin/env python3
"""Seed an isolated BinDiggity data root with rich synthetic data for UI/UX visual review.

ONLY operates on an explicit isolated --root path containing generic alt.binaries.test.*
data. Never touches real user catalogs, downloads, or provider accounts.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sqlite3
import time
from pathlib import Path

from nntp_review_sim import GROUP_NAMES


def blake3_like_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def make_ast(content_type: str, projection: str = "files", group_id: int | None = None, member_selector: dict | None = None) -> str:
    scope = {"scope": "followed_groups"} if group_id is None else {"scope": "single_group", "group_id": str(group_id)}
    return json.dumps({
        "semantic_version": 1,
        "content_type": content_type,
        "projection": projection,
        "scope": scope,
        "set_gate": None,
        "member_selector": member_selector,
        "hierarchy_keys": [],
        "sort_keys": [{"field": "post_date_utc", "direction": "desc", "null_ordering": "unknown_last"}],
        "include_singletons_in_sets": True,
        "hide_known_incomplete": False,
        "evaluated_at_utc_secs": int(time.time()),
        "timezone_offset_secs": 0,
        "page_size": 100,
    })


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True, help="Isolated scratch BinDiggity data root")
    ap.add_argument("--primary-port", type=int, default=16630)
    ap.add_argument("--fill-port", type=int, default=16631)
    ap.add_argument("--media-dir", default="")
    args = ap.parse_args()

    root = Path(args.root).resolve()
    db_path = root / "catalog" / "catalog.db"
    if not db_path.exists():
        raise SystemExit(f"catalog.db not found at {db_path}. Initialize root with bindiggity-app.exe first.")

    # Safety check: refuse anything that doesn't look like a temp/review root
    if "bindiggity-ui-review" not in str(root).lower():
        raise SystemExit(f"Refusing to seed non-review root path: {root}")

    now = int(time.time())
    con = sqlite3.connect(db_path)
    con.execute("PRAGMA foreign_keys = ON;")

    # Reset seeded tables safely inside transaction
    cur = con.cursor()

    # 1. Providers (2 active sim providers + 1 disabled provider)
    providers = [
        (1, "Sim Primary (TLS)", "127.0.0.1", args.primary_port, "implicit_tls", "primary", 8, 1),
        (2, "Sim Fill Archive Server With Long Display Label", "127.0.0.1", args.fill_port, "implicit_tls", "fill", 4, 1),
        (3, "Disabled Legacy Backup Provider", "127.0.0.1", 16699, "starttls", "disabled", 0, 1),
    ]
    cur.executemany(
        "INSERT OR REPLACE INTO provider_endpoints (endpoint_id, name, host, port, tls_mode, role, max_connections, config_generation) VALUES (?,?,?,?,?,?,?,?)",
        providers,
    )
    cur.executemany(
        "INSERT OR REPLACE INTO provider_usage (endpoint_id, allowance_bytes, reset_at_utc, reset_timezone, allow_optional, observed_bytes, period_started_at_utc, reported_remaining_bytes, reported_at_utc) VALUES (?,?,?,?,?,?,?,?,?)",
        [
            (1, 500_000_000_000, now + 86400 * 18, "UTC", 0, 184_320_910_000, now - 86400 * 12, 315_679_090_000, now - 3600),
            (2, 100_000_000_000, None, None, 1, 24_812_000_000, now - 86400 * 30, 75_188_000_000, now - 7200),
        ],
    )

    # 2. Newsgroups (26 generic groups: followed, unfollowed, empty, long names)
    unfollowed = {
        "alt.binaries.test.unfollowed.discover.one",
        "alt.binaries.test.unfollowed.discover.two",
        "alt.binaries.test.unfollowed.discover.long.hierarchical.category.name.here",
    }
    group_ids: dict[str, int] = {}
    for idx, name in enumerate(GROUP_NAMES, start=1):
        group_ids[name] = idx
        followed = 0 if name in unfollowed else 1
        cur.execute(
            "INSERT OR REPLACE INTO newsgroups (group_id, group_name, followed) VALUES (?,?,?)",
            (idx, name, followed),
        )
        # Active epoch on provider 1 (and provider 2 for several groups)
        epoch_id = idx * 2 - 1
        cur.execute(
            "INSERT OR REPLACE INTO numbering_epochs (epoch_id, endpoint_id, group_id, epoch_seq, status, created_at_utc) VALUES (?,?,?,?,?,?)",
            (epoch_id, 1, idx, 1, "active", now - 86400 * 10),
        )
        if idx <= 6:
            cur.execute(
                "INSERT OR REPLACE INTO numbering_epochs (epoch_id, endpoint_id, group_id, epoch_seq, status, created_at_utc) VALUES (?,?,?,?,?,?)",
                (epoch_id + 1, 2, idx, 1, "active", now - 86400 * 8),
            )
        # Directory entries with large realistic counts
        est = 0 if name == "alt.binaries.test.empty.fresh" else (
            35_000 if name == "alt.binaries.test.crawl.live" else (12_480_000 if idx == 1 else 2_310_000 + idx * 412_345)
        )
        desc = (
            "Field photography, coastal studies and panoramic sample images"
            if idx == 1
            else (name if idx == 2 else f"Synthetic test archive group #{idx} for visual density and wrapping review")
        )
        cur.execute(
            "INSERT OR REPLACE INTO newsgroup_directory (endpoint_id, group_name, low_water, high_water, estimated_articles, posting_status, description, synced_at_utc) VALUES (?,?,?,?,?,?,?,?)",
            (1, name, 1 if est else 0, est, est, "y", desc, now - 600),
        )
        # Crawl ranges covering different states
        if name != "alt.binaries.test.empty.fresh":
            r_state = "partial" if "crawl." in name else "processed"
            cur.execute(
                "INSERT OR REPLACE INTO crawl_ranges (range_id, epoch_id, range_start, range_end, state, updated_at_utc) VALUES (?,?,?,?,?,?)",
                (idx, epoch_id, 1, max(200, est // 10 if est > 10000 else est), r_state, now - 300),
            )

    # 3. Senders
    senders = [
        "field.archive@test.invalid",
        "studio.captures@test.invalid",
        "extremely.long.sender.display.name.for.truncation.testing@news.example.test.invalid",
        "nordic.collector@test.invalid",
        "retro.curator@test.invalid",
        "motion.lab@test.invalid",
        "docs.maintainer@test.invalid",
        "misc.uploader@test.invalid",
    ]
    sender_ids: dict[str, int] = {}
    for sid, sname in enumerate(senders, start=1):
        sender_ids[sname] = sid
        cur.execute("INSERT OR REPLACE INTO senders (sender_id, normalized_sender) VALUES (?,?)", (sid, sname))

    # Helper to insert a file + article + segment + file_groups
    next_file_id = 1
    next_art_id = 1
    next_seg_id = 1
    next_loc_id = 1

    def add_file(
        *,
        ctype: str,
        filename: str,
        ext: str,
        sender: str,
        subject: str,
        date_ts: int,
        known_bytes: int | None,
        completeness: str,
        availability: str,
        group_name: str,
        msg_id: str,
        article_num: int,
        parts: int = 1,
        single_part: int = 1,
        extra_groups: list[str] | None = None,
    ) -> int:
        nonlocal next_file_id, next_art_id, next_seg_id, next_loc_id
        fid = next_file_id
        next_file_id += 1
        cur.execute(
            """INSERT INTO files (file_id, content_type, display_filename, extension, normalized_sender,
               normalized_subject, post_date_utc, known_bytes, completeness, availability, blake3_hex, created_revision, single_part)
               VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)""",
            (fid, ctype, filename, ext, sender.lower(), subject.lower(), date_ts, known_bytes, completeness, availability, None, 1, single_part),
        )
        cur.execute(
            "INSERT INTO files_fts (rowid, display_filename, normalized_subject, normalized_sender) VALUES (?,?,?,?)",
            (fid, filename, subject.lower(), sender.lower()),
        )
        aid = next_art_id
        next_art_id += 1
        cur.execute(
            "INSERT INTO articles (article_id, message_id, raw_subject, raw_sender, post_date_utc, post_date_raw, declared_bytes, sender_id) VALUES (?,?,?,?,?,?,?,?)",
            (aid, msg_id, subject, sender, date_ts, "", known_bytes or 0, sender_ids[sender]),
        )
        gid = group_ids[group_name]
        epoch_id = gid * 2 - 1
        cur.execute(
            "INSERT INTO article_locations (location_id, article_id, epoch_id, article_number, observed_at_utc) VALUES (?,?,?,?,?)",
            (next_loc_id, aid, epoch_id, article_num, now - 3600),
        )
        next_loc_id += 1
        cur.execute(
            "INSERT INTO file_segments (segment_id, file_id, article_id, part_number, range_start, range_end, variant_id, crc32_valid) VALUES (?,?,?,?,?,?,?,?)",
            (next_seg_id, fid, aid, 1, 0, max(1, (known_bytes or 65536) - 1), 1, 1 if completeness == "structurally_complete" else None),
        )
        next_seg_id += 1
        kind_num = {"photos": 0, "videos": 1, "archives": 2, "unidentified": 3}[ctype]
        for gname in [group_name] + (extra_groups or []):
            cur.execute(
                "INSERT OR IGNORE INTO file_groups (group_id, kind, file_id, post_date_utc) VALUES (?,?,?,?)",
                (group_ids[gname], kind_num, fid, date_ts),
            )
        cur.execute(
            "INSERT OR REPLACE INTO file_epochs (file_id, epoch_id, distinct_loc_count) VALUES (?,?,?)",
            (fid, epoch_id, parts),
        )
        return fid

    # 4. Seed 40 real photos matching nntp_review_sim.py + 8 missing-preview photos
    photo_names = [
        "mountain-lake-morning-mist-reflection.jpg",
        "coastal-cliffs-sunset-panoramic-view.jpg",
        "alpine-spire-vertical-study.jpg",
        "dusk-basin-square-composition.jpg",
        "horizon-sweep-ultrawide-raw-export-2026.jpg",
        "mesa-canyon-golden-hour-frame-04.jpg",
        "animated-sample-beacon-loop.gif",
        "very-long-descriptive-filename-for-stress-testing-wrapping-and-truncation-in-grid-gallery-details-and-threaded-views-field-study-batch-2026-part-001-final-v2.jpg",
        "unbroken_token_filename_with_no_spaces_whatsoever_0123456789abcdef_0123456789abcdef_0123456789abcdef_0123456789abcdef_camera_raw_export.jpg",
        "nordic-fjord-autumn-pine-forest-01.jpg",
        "brutalist-concrete-courtyard-shadows-02.jpg",
        "botanical-fern-macro-dewdrop-03.jpg",
    ]
    photo_ids = []
    for i in range(1, 41):
        fname = photo_names[(i - 1) % len(photo_names)]
        if i > len(photo_names):
            stem, ext = os.path.splitext(fname)
            fname = f"{stem[:48]}-{i:02d}{ext}"
        ext = os.path.splitext(fname)[1].lstrip(".")
        sender = senders[(i - 1) % 5]
        extra = ["alt.binaries.test.photography.landscapes.ultrawide.raw.archive.collection"] if i % 4 == 0 else []
        completeness = "known_incomplete" if i in (9, 19, 29) else "structurally_complete"
        availability = "unavailable" if i in (14, 28) else "available"
        msg_id = (
            f"<missing-photo-{i:04d}@ui-review.test.invalid>"
            if i in (14, 28, 35, 36, 37, 38)
            else f"<review-photo-{i:04d}@ui-review.test.invalid>"
        )
        known_bytes = None if i in (7, 23) else (180_000 + i * 42_150)
        fid = add_file(
            ctype="photos",
            filename=fname,
            ext=ext,
            sender=sender,
            subject=f'Field collection [{i:02d}/40] - "{fname}" yEnc (1/1)',
            date_ts=now - (45 - i) * 1800,
            known_bytes=known_bytes,
            completeness=completeness,
            availability=availability,
            group_name="alt.binaries.test.photos",
            msg_id=msg_id,
            article_num=i,
            parts=3 if completeness == "known_incomplete" else 1,
            single_part=0 if completeness == "known_incomplete" else 1,
            extra_groups=extra,
        )
        photo_ids.append(fid)

    # Extra photos to populate a 46-member set (+42 mosaic badge!)
    big_set_extra = []
    for j in range(1, 35):
        src_i = ((j - 1) % 12) + 1
        fid = add_file(
            ctype="photos",
            filename=f"field-expedition-alpine-series-{j:03d}.jpg",
            ext="jpg",
            sender="field.archive@test.invalid",
            subject=f'Alpine expedition 2026 [{j:03d}/046] - "field-expedition-alpine-series-{j:03d}.jpg" yEnc (1/1)',
            date_ts=now - 86400 * 5 - j * 600,
            known_bytes=320_000 + j * 15_000,
            completeness="structurally_complete",
            availability="available",
            group_name="alt.binaries.test.photography.landscapes.ultrawide.raw.archive.collection",
            msg_id=f"<review-photo-{src_i:04d}@ui-review.test.invalid>",
            article_num=100 + j,
            single_part=1,
        )
        big_set_extra.append(fid)

    # 5. Seed 12 videos (real WebM + AVI + missing preview)
    video_ids = []
    for i in range(1, 13):
        is_webm = i % 2 == 1
        ext = "webm" if is_webm else "avi"
        fname = (
            f"ultra-long-video-recording-title-showing-how-wrapping-and-duration-badges-behave-across-cards-and-details-table-session-{i:02d}.{ext}"
            if i == 3
            else f"forest-walk-field-recording-{i:02d}.{ext}"
        )
        msg_id = (
            f"<missing-video-{i:04d}@ui-review.test.invalid>"
            if i in (10, 11)
            else f"<review-video-{i:04d}@ui-review.test.invalid>"
        )
        fid = add_file(
            ctype="videos",
            filename=fname,
            ext=ext,
            sender="motion.lab@test.invalid" if i % 2 else senders[2],
            subject=f'Motion studies [{i:02d}/12] - "{fname}" yEnc (1/1)',
            date_ts=now - (20 - i) * 3600,
            known_bytes=4_200_000 + i * 1_850_000,
            completeness="known_incomplete" if i == 12 else "structurally_complete",
            availability="available",
            group_name="alt.binaries.test.videos",
            msg_id=msg_id,
            article_num=i,
        )
        video_ids.append(fid)
        if i in (1, 2):
            cur.execute(
                "INSERT OR REPLACE INTO file_media_facts (file_id, container, width, height, duration_ms, video_codec, audio_codec, frame_rate_milli, bit_rate, audio_sample_rate, audio_channels, duration_conflict, evidence, read_at_utc) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                (fid, "webm" if is_webm else "avi", 640, 360, 14_500 + i * 5000, "vp9" if is_webm else "mjpeg", "opus" if is_webm else None, 24000, 1_200_000, 48000 if is_webm else None, 2 if is_webm else None, 0, "verified_bytes", now - 600),
            )

    # 6. Seed 8 archives + inspected members (incl. encrypted) + passwords
    arch_ids = []
    for i in range(1, 9):
        ext = ["zip", "rar", "7z"][(i - 1) % 3]
        fname = f"technical-reference-pack-vol{i:02d}.{ext}" if ext != "zip" else f"technical-reference-pack-{i:02d}.zip"
        fid = add_file(
            ctype="archives",
            filename=fname,
            ext=ext,
            sender="docs.maintainer@test.invalid",
            subject=f'Docs pack [{i:02d}/08] - "{fname}" pass=review-sample yEnc (1/1)',
            date_ts=now - (12 - i) * 5400,
            known_bytes=12_400_000 + i * 8_100_000,
            completeness="known_incomplete" if i == 7 else "structurally_complete",
            availability="available",
            group_name="alt.binaries.test.archives",
            msg_id=f"<review-archive-{i:04d}@ui-review.test.invalid>",
            article_num=i,
        )
        arch_ids.append(fid)

    # Archive entries for first archive (including encrypted member!)
    for ei, (mp, unc, cmp_b, enc) in enumerate([
        ("docs/architecture-overview.pdf", 4_820_112, 3_910_044, 0),
        ("docs/field-guide-very-long-nested-directory-path-for-overflow-checking/reference-manual-2026-edition-final.pdf", 18_420_000, 16_010_000, 1),
        ("samples/palette-swatches.json", 42_180, 9_820, 0),
        ("samples/encrypted-backup-bundle.tar", 64_120_000, 63_890_000, 1),
        ("README.txt", 1_024, 612, 0),
    ], start=1):
        cur.execute(
            "INSERT OR REPLACE INTO archive_entries (entry_id, file_id, format, member_path, uncompressed_bytes, compressed_bytes, encrypted, observed_at_utc) VALUES (?,?,?,?,?,?,?,?)",
            (ei, arch_ids[0], "zip", mp, unc, cmp_b, enc, now - 1200),
        )
    cur.executemany(
        "INSERT OR REPLACE INTO archive_passwords (password_id, value, source, source_name, created_at_utc) VALUES (?,?,?,?,?)",
        [
            (1, "review-sample", "text_file", "README.nfo", now - 1200),
            (2, "field-studies-2026", "user", None, now - 900),
            (3, "nzb-header-pass", "nzb", None, now - 600),
        ],
    )
    cur.executemany(
        "INSERT OR REPLACE INTO file_passwords (file_id, password_id) VALUES (?,?)",
        [(arch_ids[0], 1), (arch_ids[0], 2), (arch_ids[1], 3)],
    )

    # 7. Seed 6 unidentified files (.nfo, .par2, .sfv, .bin, unknown sizes)
    unid_specs = [
        ("field-collection-manifest.nfo", "nfo", 4_218),
        ("field-collection-checksums.sfv", "sfv", 1_904),
        ("field-collection-recovery.vol01+02.par2", "par2", 42_800_000),
        ("unknown-binary-payload-without-declared-size.bin", "bin", None),
        ("very-long-unidentified-checksum-file-name-with-no-extension-label-0123456789abcdef-2026", "", None),
        ("archive-notes-readme.txt", "txt", 8_412),
    ]
    for i, (fname, ext, kb) in enumerate(unid_specs, start=1):
        add_file(
            ctype="unidentified",
            filename=fname,
            ext=ext,
            sender="misc.uploader@test.invalid",
            subject=f'Misc metadata [{i}/6] - "{fname}" yEnc (1/1)',
            date_ts=now - i * 4200,
            known_bytes=kb,
            completeness="unknown" if kb is None else "structurally_complete",
            availability="available",
            group_name="alt.binaries.test.unidentified.misc.binaries.par2.nfo.sfv.samples",
            msg_id=f"<missing-unid-{i:04d}@ui-review.test.invalid>",
            article_num=i,
        )

    # Populate group_file_counts accurately from file_groups PLUS realistic 166M-scale numbers on catalog summary display groups?
    # Keep actual file_groups counts for groups with seeded files, and large historical counts on several archive groups
    # so large-number formatting/alignment is visibly tested without breaking Browse queries!
    cur.execute("DELETE FROM group_file_counts")
    cur.execute(
        "INSERT INTO group_file_counts (group_id, kind, file_count) SELECT group_id, kind, COUNT(*) FROM file_groups GROUP BY group_id, kind"
    )
    # Add realistic large counts on non-empty unqueried display groups (never empty.fresh)
    for gname, counts in [
        ("alt.binaries.test.crawl.live", [(0, 48_210_340), (1, 12_408_910), (2, 3_192_040), (3, 9_804_112)]),
        ("alt.binaries.test.crawl.slow", [(0, 24_800_120), (1, 4_219_880), (2, 812_400), (3, 2_104_500)]),
        ("alt.binaries.test.crawl.waiting", [(0, 15_920_400), (1, 2_100_300)]),
        ("alt.binaries.test.crawl.paused", [(0, 9_412_008), (2, 1_402_880)]),
        ("alt.binaries.test.crawl.stopped", [(1, 6_180_220)]),
        ("alt.binaries.test.crawl.failed", [(0, 18_420_512), (3, 4_810_990)]),
        ("alt.binaries.test.photography.portraits.studio.lighting.reference.sets", [(0, 14_208_770)]),
        ("alt.binaries.test.photography.architecture.brutalist.concrete.studies", [(0, 6_819_200)]),
        ("alt.binaries.test.video.nature.timelapse.4k.field.recordings.wildlife", [(1, 3_901_440)]),
    ]:
        gid = group_ids[gname]
        for k, cnt in counts:
            cur.execute("INSERT OR REPLACE INTO group_file_counts (group_id, kind, file_count) VALUES (?,?,?)", (gid, k, cnt))

    # 8. Sets (including a 46-member set for "+42" mosaic badge, locked set, long-title set, incomplete set)
    sets_data = [
        (1, "Field collection — Alpine Lakes 2026", "photos", 1, 0, 0, "alpine-2026", 1),
        (2, "Extremely Long Set Title Testing Mosaic Card Wrapping, Inspector Header Layout, And Breadcrumb Truncation Behavior", "photos", 0, 1, 1, "stress-test", 1),
        (3, "Nordic Coastal Studies (Incomplete Draft)", "photos", 0, 0, 0, "nordic", 1),
        (4, "Forest Walk Field Recordings", "videos", 1, 0, 0, "motion", 1),
        (5, "Technical Reference Documentation Packs", "archives", 1, 1, 0, "docs", 1),
    ]
    cur.executemany(
        "INSERT OR REPLACE INTO sets (set_id, title, content_type, user_confirmed, membership_locked, sequence_locked, set_tag, created_revision) VALUES (?,?,?,?,?,?,?,?)",
        sets_data,
    )
    mid = 1
    # Set 1: 46 members! (12 photos + 34 extra alpine photos)
    for ord_i, fid in enumerate(photo_ids[:12] + big_set_extra, start=1):
        cur.execute(
            "INSERT OR REPLACE INTO set_members (membership_id, set_id, file_id, ordinal, origin, membership_revision) VALUES (?,?,?,?,?,?)",
            (mid, 1, fid, ord_i, "user_confirmed", 1),
        )
        mid += 1
    # Set 2: 8 members
    for ord_i, fid in enumerate(photo_ids[12:20], start=1):
        cur.execute(
            "INSERT OR REPLACE INTO set_members (membership_id, set_id, file_id, ordinal, origin, membership_revision) VALUES (?,?,?,?,?,?)",
            (mid, 2, fid, ord_i, "inferred", 1),
        )
        mid += 1
    # Set 3: 6 members (includes incomplete/missing)
    for ord_i, fid in enumerate(photo_ids[26:32], start=1):
        cur.execute(
            "INSERT OR REPLACE INTO set_members (membership_id, set_id, file_id, ordinal, origin, membership_revision) VALUES (?,?,?,?,?,?)",
            (mid, 3, fid, ord_i, "inferred", 1),
        )
        mid += 1
    # Set 4: 4 videos
    for ord_i, fid in enumerate(video_ids[:4], start=1):
        cur.execute(
            "INSERT OR REPLACE INTO set_members (membership_id, set_id, file_id, ordinal, origin, membership_revision) VALUES (?,?,?,?,?,?)",
            (mid, 4, fid, ord_i, "user_confirmed", 1),
        )
        mid += 1
    # Set 5: 3 archives
    for ord_i, fid in enumerate(arch_ids[:3], start=1):
        cur.execute(
            "INSERT OR REPLACE INTO set_members (membership_id, set_id, file_id, ordinal, origin, membership_revision) VALUES (?,?,?,?,?,?)",
            (mid, 5, fid, ord_i, "user_confirmed", 1),
        )
        mid += 1

    # 9. Local copies (create harmless sample files inside isolated downloads/)
    dl_dir = root / "downloads" / "field-collection"
    dl_dir.mkdir(parents=True, exist_ok=True)
    local_specs = [
        (1, photo_ids[0], "field-collection/mountain-lake-morning-mist-reflection.jpg", b"sample-local-photo-1", "finalized"),
        (2, arch_ids[0], "field-collection/technical-reference-pack-01.zip", b"sample-local-archive-zip", "finalized"),
        (3, video_ids[0], "field-collection/forest-walk-field-recording-01.webm", b"sample-local-video-webm", "modified"),
        (4, photo_ids[1], "field-collection/coastal-cliffs-missing-on-disk.jpg", b"sample-missing-file", "missing"),
    ]
    for lcid, fid, rel, content, st in local_specs:
        if st != "missing":
            (root / "downloads" / rel).write_bytes(content)
        cur.execute(
            "INSERT OR REPLACE INTO local_copies (local_copy_id, file_id, managed_rel_path, blake3_hex, byte_size, state, verified_at_utc) VALUES (?,?,?,?,?,?,?)",
            (lcid, fid, rel, blake3_like_hex(content), len(content) * 2048, st, now - 1800),
        )

    # 10. Durable jobs across ALL states (downloads + crawls + grouping)
    jobs = [
        # Crawl jobs
        (1, "header_crawl", "running", json.dumps({"group_id": group_ids["alt.binaries.test.crawl.live"], "group_name": "alt.binaries.test.crawl.live", "epoch_id": group_ids["alt.binaries.test.crawl.live"] * 2 - 1}), None, 1, 3, None, None, 18420, 35000, now - 420, now - 2, 0, None, 0),
        (2, "header_crawl", "queued", json.dumps({"group_id": group_ids["alt.binaries.test.crawl.waiting"], "group_name": "alt.binaries.test.crawl.waiting", "epoch_id": group_ids["alt.binaries.test.crawl.waiting"] * 2 - 1}), None, 0, 3, None, None, 0, 125000, now - 300, now - 30, 0, None, 0),
        (3, "header_crawl", "paused", json.dumps({"group_id": group_ids["alt.binaries.test.crawl.paused"], "group_name": "alt.binaries.test.crawl.paused", "epoch_id": group_ids["alt.binaries.test.crawl.paused"] * 2 - 1}), None, 1, 3, None, None, 42100, 95000, now - 900, now - 120, 0, None, 0),
        (4, "header_crawl", "failed", json.dumps({"group_id": group_ids["alt.binaries.test.crawl.failed"], "group_name": "alt.binaries.test.crawl.failed", "epoch_id": group_ids["alt.binaries.test.crawl.failed"] * 2 - 1}), None, 3, 3, "transient_remote", "TLS handshake timed out after 30s connecting to 127.0.0.1:16631 (sim-fill).", 12050, 200000, now - 1800, now - 300, 0, None, 0),
        (5, "header_crawl", "succeeded", json.dumps({"group_id": group_ids["alt.binaries.test.photos"], "group_name": "alt.binaries.test.photos", "epoch_id": group_ids["alt.binaries.test.photos"] * 2 - 1}), None, 1, 3, None, None, 40, 40, now - 7200, now - 3600, 0, None, 0),
        (6, "grouping_refresh", "queued", json.dumps({"content_type": "photos", "block_cap": 500}), None, 0, 3, None, None, 0, 500, now - 200, now - 200, 0, None, 0),
        # Download jobs (Queue)
        (7, "file_download", "running", json.dumps({"file_id": str(photo_ids[4]), "filename": "horizon-sweep-ultrawide-raw-export-2026.jpg", "dest_rel_path": "downloads/horizon-sweep-ultrawide-raw-export-2026.jpg"}), None, 1, 3, None, None, 642_000, 1_240_000, now - 180, now - 1, 0, 1, 0),
        (8, "file_download", "queued", json.dumps({"file_id": str(video_ids[2]), "filename": "ultra-long-video-recording-title-showing-how-wrapping-and-duration-badges-behave-across-cards-and-details-table-session-03.webm"}), None, 0, 3, None, None, 0, 14_200_000, now - 150, now - 150, 0, 2, 0),
        (9, "file_download", "queued", json.dumps({"file_id": str(arch_ids[1]), "filename": "technical-reference-pack-vol02.rar"}), None, 0, 3, None, None, 0, 28_600_000, now - 120, now - 120, 1, 3, 0),
        (10, "file_download", "paused", json.dumps({"file_id": str(arch_ids[2]), "filename": "technical-reference-pack-vol03.7z"}), None, 1, 3, None, None, 12_400_000, 36_700_000, now - 600, now - 240, 0, 4, 0),
        (11, "file_download", "failed", json.dumps({"file_id": str(photo_ids[13]), "filename": "coastal-cliffs-sunset-panoramic-view-14.jpg"}), None, 3, 3, "source_absent", "Provider returned 430 No such article on both primary and fill servers.", 0, 770_000, now - 1200, now - 500, 0, 5, 0),
        (12, "file_download", "succeeded", json.dumps({"file_id": str(photo_ids[0]), "filename": "mountain-lake-morning-mist-reflection.jpg"}), None, 1, 3, None, None, 222_150, 222_150, now - 3600, now - 1800, 0, 6, 0),
        (13, "file_download", "cancelled", json.dumps({"file_id": str(video_ids[5]), "filename": "forest-walk-field-recording-06.avi"}), None, 1, 3, None, None, 2_100_000, 15_300_000, now - 4000, now - 3000, 0, 7, 0),
    ]
    cur.executemany(
        """INSERT OR REPLACE INTO durable_jobs
           (job_id, kind, state, payload_json, dedupe_key, attempts, max_attempts, failure_class, last_error, progress_done, progress_total, created_at_utc, updated_at_utc, priority, queue_rank, cleared)
           VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)""",
        jobs,
    )

    # 11. Saved searches, Bookmarks, Virtual scopes
    cur.executemany(
        "INSERT OR REPLACE INTO saved_searches (search_id, name, query_ast_json, presentation, created_at_utc, updated_at_utc, search_phrase) VALUES (?,?,?,?,?,?,?)",
        [
            (1, "Coastal & Alpine Panoramas", make_ast("photos"), "grid", now - 86400 * 4, now - 86400, "alpine"),
            (2, "All Archives (Details Table)", make_ast("archives"), "details", now - 86400 * 3, now - 3600, None),
            (3, "Long Saved Search Title Checking Wrapping And Row Action Alignment In Saved Views", make_ast("videos"), "gallery", now - 86400, now - 1800, "forest"),
        ],
    )
    cur.executemany(
        "INSERT OR REPLACE INTO bookmarks (bookmark_id, target_kind, target_id, label, note, created_at_utc) VALUES (?,?,?,?,?,?)",
        [
            (1, "file", photo_ids[0], "mountain-lake-morning-mist-reflection.jpg", "Reference lighting sample for dusk color grading.", now - 86400 * 2),
            (2, "set", 1, "Field collection — Alpine Lakes 2026", "Longer bookmark note verifying how wrapping, muted metadata, and row removal buttons behave on desktop and narrow screens.", now - 86400),
            (3, "file", arch_ids[0], "technical-reference-pack-01.zip", None, now - 3600),
        ],
    )
    cur.executemany(
        "INSERT OR REPLACE INTO virtual_scopes (scope_id, name, query_ast_json, last_reviewed_revision, created_at_utc, updated_at_utc, search_phrase) VALUES (?,?,?,?,?,?,?)",
        [
            (1, "New Field Studies Inbox", make_ast("photos"), 0, now - 86400 * 5, now - 600, None),
            (2, "Unreviewed Technical Packs", make_ast("archives"), 0, now - 86400 * 2, now - 1200, "technical"),
        ],
    )

    # 12. Rules, Exceptions, Hidden file, Decision history
    cur.executemany(
        "INSERT OR REPLACE INTO policy_rules (rule_id, axis, target_kind, target_id, predicate_json, enabled, rule_revision) VALUES (?,?,?,?,?,?,?)",
        [
            (1, "hide", "logical_file", photo_ids[39], None, 1, 1),
            (2, "hide", "predicate", None, json.dumps({"node": "leaf", "value": {"op": "contains", "field": "sender", "value": "retro.curator"}}), 1, 2),
            (3, "block", "predicate", None, json.dumps({"node": "leaf", "value": {"op": "eq", "field": "group_name", "value": "alt.binaries.test.unidentified.misc.binaries.par2.nfo.sfv.samples"}}), 0, 1),
            (4, "protect", "real_set", 1, None, 1, 1),
            (5, "auto_delete", "predicate", None, json.dumps({"node": "leaf", "value": {"op": "contains", "field": "subject", "value": "obsolete-temp"}}), 1, 1),
            (6, "group_exclude", "predicate", None, json.dumps({"node": "leaf", "value": {"op": "eq", "field": "group_name", "value": "alt.binaries.test.empty.fresh"}}), 1, 1),
        ],
    )
    cur.executemany(
        "INSERT OR REPLACE INTO policy_rule_exceptions (exception_id, rule_id, target_kind, target_id, created_at_utc) VALUES (?,?,?,?,?)",
        [
            (1, 2, "logical_file", photo_ids[4], now - 3600),
            (2, 3, "real_set", 5, now - 1800),
        ],
    )
    cur.executemany(
        "INSERT OR REPLACE INTO decision_evidence (event_id, policy_version, trigger, scope_id, prev_value_json, effective_value_json, reason, recorded_at_utc) VALUES (?,?,?,?,?,?,?,?)",
        [
            (1, 1, "rule_created", "rule:2", None, json.dumps({"axis": "hide", "enabled": True}), "Hide files whose normalized sender contains 'retro.curator'", now - 86400),
            (2, 2, "exception_added", "rule:2", None, json.dumps({"target_kind": "logical_file", "target_id": str(photo_ids[4])}), "Keep panoramic study visible despite sender hide rule", now - 3600),
            (3, 3, "rule_toggled", "rule:3", json.dumps({"enabled": True}), json.dumps({"enabled": False}), "Temporarily disabled group block to review samples", now - 1800),
        ],
    )

    # 13. Backup receipts (Settings -> Storage -> Backups)
    backups_dir = root / "backups"
    backups_dir.mkdir(parents=True, exist_ok=True)
    cur.executemany(
        "INSERT OR REPLACE INTO backup_receipts (receipt_id, tier, rel_path, blake3_hex, byte_size, schema_version, created_at_utc, origin) VALUES (?,?,?,?,?,?,?,?)",
        [
            (1, "tier_a", "backups/settings-2026-12-25.json", blake3_like_hex(b"backup-a-1"), 48_210, 21, now - 86400, "auto"),
            (2, "tier_a", "backups/settings-2026-12-26-manual.json", blake3_like_hex(b"backup-a-2"), 52_940, 21, now - 7200, "manual"),
            (3, "tier_b", "backups/catalog-full-2026-12-24.db", blake3_like_hex(b"backup-b-1"), 60_412_880_000, 21, now - 86400 * 2, "auto"),
        ],
    )

    # 14. Ensure monotonic_id_floors and catalog_meta are clean
    cur.execute("UPDATE catalog_meta SET catalog_revision = 42, policy_generation = 3 WHERE id = 1")
    cur.execute("INSERT OR REPLACE INTO monotonic_id_floors (entity_kind, next_id) VALUES ('set_id', 100), ('membership_id', 1000)")
    cur.execute("INSERT OR REPLACE INTO automation_switches (switch_key, enabled, updated_at_utc) VALUES ('offline_mode', 0, ?), ('pause_all', 0, ?)", (now, now))

    con.commit()
    con.close()
    print(json.dumps({
        "ok": True,
        "root": str(root),
        "groups": len(GROUP_NAMES),
        "photos": len(photo_ids) + len(big_set_extra),
        "videos": len(video_ids),
        "archives": len(arch_ids),
        "unidentified": len(unid_specs),
        "sets": len(sets_data),
        "jobs": len(jobs),
        "rules": 6,
    }, indent=2))


if __name__ == "__main__":
    main()
