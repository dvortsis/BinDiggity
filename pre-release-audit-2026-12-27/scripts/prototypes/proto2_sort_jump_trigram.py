#!/usr/bin/env python3
"""
Part 4 Prototype 2 — Group-scoped sort/jump-seek WITHOUT ROWID tables + FTS5 trigram vs unicode61.
Runs strictly outside app code against an isolated COPY of a seeded SQLite catalog.
"""
import argparse
import json
import os
import shutil
import sqlite3
import statistics
import time


def stats(vals):
    s = sorted(vals)
    return {
        "n": len(s),
        "median_ms": round(statistics.median(s), 3),
        "p95_ms": round(s[min(len(s) - 1, int(len(s) * 0.95))], 3),
        "worst_ms": round(max(s), 3),
        "samples_ms": [round(v, 3) for v in vals],
    }


def timed(conn, sql, params=(), reps=3):
    vals = []
    rows = None
    for _ in range(reps):
        t0 = time.perf_counter()
        rows = conn.execute(sql, params).fetchall()
        vals.append((time.perf_counter() - t0) * 1000.0)
    return stats(vals), rows


def table_bytes(conn, name):
    try:
        r = conn.execute("SELECT SUM(pgsize) FROM dbstat WHERE name = ?", (name,)).fetchone()
        return int(r[0] or 0)
    except Exception:
        return None


def db_allocated_bytes(conn):
    try:
        conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    except Exception:
        pass
    pc = conn.execute("PRAGMA page_count").fetchone()[0]
    ps = conn.execute("PRAGMA page_size").fetchone()[0]
    fc = conn.execute("PRAGMA freelist_count").fetchone()[0]
    return int((pc - fc) * ps)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src-db", required=True)
    ap.add_argument("--work-db", required=True)
    ap.add_argument("--massive-group-id", type=int, default=1)
    ap.add_argument("--small-group-id", type=int, default=2)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--reuse-work-db", action="store_true")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    os.makedirs(os.path.dirname(os.path.abspath(args.work_db)), exist_ok=True)
    if args.reuse_work_db and os.path.exists(args.work_db):
        print(f"[proto2] Reusing existing {args.work_db}...")
    else:
        if os.path.exists(args.work_db):
            os.remove(args.work_db)
        print(f"[proto2] Copying {args.src_db} -> {args.work_db}...")
        shutil.copy2(args.src_db, args.work_db)

    conn = sqlite3.connect(args.work_db)
    conn.execute("PRAGMA journal_mode = WAL")
    conn.execute("PRAGMA cache_size = -65536")
    conn.execute("PRAGMA temp_store = MEMORY")
    conn.execute("PRAGMA busy_timeout = 10000")

    # Drop any leftover prototype objects when reusing a work DB
    conn.executescript("""
        DROP TABLE IF EXISTS proto_fg_size;
        DROP TABLE IF EXISTS proto_fg_name;
        DROP TABLE IF EXISTS proto_fts_trigram;
    """)

    base_db_bytes = os.path.getsize(args.work_db)
    alloc0 = db_allocated_bytes(conn)
    senders_count = conn.execute("SELECT COUNT(*) FROM senders").fetchone()[0]
    results = {"src_db": args.src_db, "base_db_bytes": base_db_bytes, "senders_table_rows": int(senders_count)}

    # Variant A: group-scoped size sort table (sentinel -1 for NULL known_bytes in WITHOUT ROWID PK)
    print("[proto2] Building proto_fg_size...")
    t0 = time.perf_counter()
    conn.executescript("""
        CREATE TABLE proto_fg_size (
            group_id INTEGER NOT NULL,
            kind INTEGER NOT NULL,
            known_bytes INTEGER NOT NULL,
            file_id INTEGER NOT NULL,
            PRIMARY KEY (group_id, kind, known_bytes DESC, file_id)
        ) STRICT, WITHOUT ROWID;
        INSERT INTO proto_fg_size
        SELECT fg.group_id, fg.kind, COALESCE(f.known_bytes, -1), fg.file_id
        FROM file_groups fg JOIN files f ON f.file_id = fg.file_id;
    """)
    t_size_build = round(time.perf_counter() - t0, 2)
    alloc1 = db_allocated_bytes(conn)

    # Variant B: group-scoped filename prefix/jump-to-letter table (sentinel '' for NULL filename)
    print("[proto2] Building proto_fg_name...")
    t1 = time.perf_counter()
    conn.executescript("""
        CREATE TABLE proto_fg_name (
            group_id INTEGER NOT NULL,
            kind INTEGER NOT NULL,
            display_filename TEXT NOT NULL,
            file_id INTEGER NOT NULL,
            PRIMARY KEY (group_id, kind, display_filename, file_id)
        ) STRICT, WITHOUT ROWID;
        INSERT INTO proto_fg_name
        SELECT fg.group_id, fg.kind, COALESCE(f.display_filename, ''), fg.file_id
        FROM file_groups fg JOIN files f ON f.file_id = fg.file_id;
    """)
    t_name_build = round(time.perf_counter() - t1, 2)
    alloc2 = db_allocated_bytes(conn)

    # Variant C: FTS5 trigram on up to 1M rows
    print("[proto2] Building proto_fts_trigram (1M rows)...")
    t2 = time.perf_counter()
    conn.executescript("""
        CREATE VIRTUAL TABLE proto_fts_trigram USING fts5(
            display_filename, normalized_subject, normalized_sender,
            content='files', content_rowid='file_id',
            tokenize='trigram'
        );
        INSERT INTO proto_fts_trigram(rowid, display_filename, normalized_subject, normalized_sender)
        SELECT file_id, display_filename, normalized_subject, normalized_sender
        FROM files WHERE file_id <= 1000000;
    """)
    t_tri_build = round(time.perf_counter() - t2, 2)
    alloc3 = db_allocated_bytes(conn)

    conn.execute("ANALYZE")

    size_bytes = table_bytes(conn, "proto_fg_size")
    name_bytes = table_bytes(conn, "proto_fg_name")
    tri_bytes = sum(table_bytes(conn, t) or 0 for t in ("proto_fts_trigram_data", "proto_fts_trigram_idx", "proto_fts_trigram_docsize", "proto_fts_trigram_config"))
    if size_bytes is None:
        size_bytes = max(0, alloc1 - alloc0)
    if name_bytes is None:
        name_bytes = max(0, alloc2 - alloc1)
    if not tri_bytes:
        tri_bytes = max(0, alloc3 - alloc2)

    results["build_sec"] = {"proto_fg_size": t_size_build, "proto_fg_name": t_name_build, "proto_fts_trigram_1m": t_tri_build}
    results["size_method"] = "dbstat_or_page_count_delta"
    results["size_overhead"] = {
        "proto_fg_size_bytes": size_bytes,
        "proto_fg_size_pct": round((size_bytes or 0) / max(1, base_db_bytes) * 100, 2),
        "proto_fg_name_bytes": name_bytes,
        "proto_fg_name_pct": round((name_bytes or 0) / max(1, base_db_bytes) * 100, 2),
        "proto_fts_trigram_1m_bytes": tri_bytes,
    }

    # Benchmark Sort by Size DESC on SMALL group (where global partial index scans wasted massive rows!)
    before_size_small, _ = timed(conn, """
        SELECT f.file_id, f.known_bytes FROM files f INDEXED BY idx_files_browse_size
        WHERE f.content_type='photos' AND f.content_type<>'unidentified'
          AND EXISTS (SELECT 1 FROM file_groups fg WHERE fg.file_id=f.file_id AND fg.group_id=?)
        ORDER BY f.known_bytes DESC, f.file_id DESC LIMIT 100
    """, (args.small_group_id,), args.reps)
    after_size_small, _ = timed(conn, """
        SELECT file_id, known_bytes FROM proto_fg_size
        WHERE group_id=? AND kind=0 AND known_bytes >= 0
        ORDER BY known_bytes DESC, file_id LIMIT 100
    """, (args.small_group_id,), args.reps)

    # Benchmark Jump-to-letter 'm' on massive group
    before_name_m, _ = timed(conn, """
        SELECT f.file_id, f.display_filename FROM files f INDEXED BY idx_files_browse_name
        WHERE f.content_type='photos' AND f.content_type<>'unidentified' AND f.display_filename >= 'm'
          AND EXISTS (SELECT 1 FROM file_groups fg WHERE fg.file_id=f.file_id AND fg.group_id=?)
        ORDER BY f.display_filename ASC, f.file_id ASC LIMIT 100
    """, (args.massive_group_id,), args.reps)
    after_name_m, _ = timed(conn, """
        SELECT file_id, display_filename FROM proto_fg_name
        WHERE group_id=? AND kind=0 AND display_filename >= 'm'
        ORDER BY display_filename ASC, file_id ASC LIMIT 100
    """, (args.massive_group_id,), args.reps)

    # Jump-to-date using existing idx_file_groups_date
    mid_ts = conn.execute("SELECT (MIN(post_date_utc) + MAX(post_date_utc)) / 2 FROM file_groups WHERE group_id=? AND kind=0", (args.massive_group_id,)).fetchone()[0] or 0
    jump_date, _ = timed(conn, """
        SELECT post_date_utc, file_id FROM file_groups INDEXED BY idx_file_groups_date
        WHERE group_id=? AND kind=0 AND post_date_utc <= ?
        ORDER BY post_date_utc DESC, file_id DESC LIMIT 100
    """, (args.massive_group_id, mid_ts), args.reps)

    # Substring search: instr() vs FTS5 trigram (on 1M file window)
    sub_instr, _ = timed(conn, """
        SELECT file_id FROM files WHERE file_id <= 1000000 AND instr(normalized_subject, 'scapes') > 0 LIMIT 100
    """, (), args.reps)
    sub_trigram, _ = timed(conn, """
        SELECT rowid FROM proto_fts_trigram WHERE proto_fts_trigram MATCH 'scapes' LIMIT 100
    """, (), args.reps)

    results["benchmarks"] = {
        "sort_size_small_group_before": before_size_small,
        "sort_size_small_group_after": after_size_small,
        "jump_letter_m_massive_before": before_name_m,
        "jump_letter_m_massive_after": after_name_m,
        "jump_to_date_existing_idx": jump_date,
        "substring_instr_1m": sub_instr,
        "substring_trigram_1m": sub_trigram,
    }

    conn.close()
    os.remove(args.work_db)
    for ext in ("-wal", "-shm"):
        if os.path.exists(args.work_db + ext):
            os.remove(args.work_db + ext)

    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as fh:
        json.dump(results, fh, indent=2)
    print(f"[proto2] Saved {args.out}")


if __name__ == "__main__":
    main()
