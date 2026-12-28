#!/usr/bin/env python3
"""
Part 4 Prototype 1 — Group-scoped incremental WITHOUT ROWID rollup tables.
Runs strictly outside app code against an isolated COPY of a seeded SQLite catalog
(never modifies the source DB or application code).

Compares Before (full scan over file_groups JOIN files) vs After (rollup tables) for:
  Q1: Top 100 extensions by file count + bytes
  Q2: Top 100 senders by file count + latest date
  Q3: Daily counts + bytes (last 90 days)
Plus: exactness check vs group_file_counts, dbstat byte overhead, backfill wall time,
and simulated crawl-ingest batch write amplification (50 batches x 5,000 files).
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


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src-db", required=True)
    ap.add_argument("--work-db", required=True)
    ap.add_argument("--group-id", type=int, default=1)
    ap.add_argument("--small-group-id", type=int, default=2)
    ap.add_argument("--kind", type=int, default=0)
    ap.add_argument("--reps", type=int, default=3)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    os.makedirs(os.path.dirname(os.path.abspath(args.work_db)), exist_ok=True)
    if os.path.exists(args.work_db):
        os.remove(args.work_db)
    print(f"[proto1] Copying {args.src_db} -> {args.work_db}...")
    shutil.copy2(args.src_db, args.work_db)

    conn = sqlite3.connect(args.work_db)
    conn.execute("PRAGMA journal_mode = WAL")
    conn.execute("PRAGMA cache_size = -65536")
    conn.execute("PRAGMA temp_store = MEMORY")
    conn.execute("PRAGMA busy_timeout = 10000")

    base_db_bytes = os.path.getsize(args.work_db)
    results = {"src_db": args.src_db, "base_db_bytes": base_db_bytes, "groups": {}}

    # Measure max day for Q3
    max_ts = conn.execute("SELECT MAX(post_date_utc) FROM file_groups WHERE group_id=? AND kind=?", (args.group_id, args.kind)).fetchone()[0] or 0
    cutoff_day = (max_ts // 86400) - 90

    # BEFORE queries
    q1_before = """
        SELECT COALESCE(f.extension, ''), COUNT(*), COALESCE(SUM(f.known_bytes), 0)
        FROM file_groups fg JOIN files f ON f.file_id = fg.file_id
        WHERE fg.group_id = ? AND fg.kind = ?
        GROUP BY COALESCE(f.extension, '') ORDER BY COUNT(*) DESC LIMIT 100
    """
    q2_before = """
        SELECT f.normalized_sender, COUNT(*), MAX(fg.post_date_utc)
        FROM file_groups fg JOIN files f ON f.file_id = fg.file_id
        WHERE fg.group_id = ? AND fg.kind = ?
        GROUP BY f.normalized_sender ORDER BY COUNT(*) DESC LIMIT 100
    """
    q3_before = """
        SELECT fg.post_date_utc / 86400, COUNT(*), COALESCE(SUM(f.known_bytes), 0)
        FROM file_groups fg JOIN files f ON f.file_id = fg.file_id
        WHERE fg.group_id = ? AND fg.kind = ? AND fg.post_date_utc >= ?
        GROUP BY fg.post_date_utc / 86400 ORDER BY fg.post_date_utc / 86400 DESC
    """

    for label, gid in [("massive", args.group_id), ("small", args.small_group_id)]:
        print(f"[proto1] Running BEFORE queries for {label} group_id={gid}...")
        b1, r1 = timed(conn, q1_before, (gid, args.kind), args.reps)
        b2, r2 = timed(conn, q2_before, (gid, args.kind), args.reps)
        b3, r3 = timed(conn, q3_before, (gid, args.kind, cutoff_day * 86400), args.reps)
        results["groups"][label] = {"group_id": gid, "before": {"q1_ext": b1, "q2_sender": b2, "q3_90d": b3}, "_r1": r1[:5], "_r2": r2[:5], "_r3_len": len(r3)}

    # Create & backfill rollup tables
    print("[proto1] Creating and backfilling rollup tables...")
    t_bf = time.perf_counter()
    conn.executescript("""
        CREATE TABLE proto_rollup_day_ext (
            group_id INTEGER NOT NULL,
            kind INTEGER NOT NULL,
            utc_day INTEGER NOT NULL,
            ext TEXT NOT NULL,
            file_count INTEGER NOT NULL,
            known_bytes_sum INTEGER NOT NULL,
            unknown_size_count INTEGER NOT NULL,
            latest_date INTEGER,
            PRIMARY KEY (group_id, kind, utc_day, ext)
        ) STRICT, WITHOUT ROWID;

        CREATE TABLE proto_rollup_sender (
            group_id INTEGER NOT NULL,
            kind INTEGER NOT NULL,
            sender_id INTEGER NOT NULL,
            file_count INTEGER NOT NULL,
            known_bytes_sum INTEGER NOT NULL,
            unknown_size_count INTEGER NOT NULL,
            latest_date INTEGER,
            PRIMARY KEY (group_id, kind, sender_id)
        ) STRICT, WITHOUT ROWID;

        INSERT INTO proto_rollup_day_ext
        SELECT fg.group_id, fg.kind,
               COALESCE(fg.post_date_utc / 86400, -999999999),
               COALESCE(f.extension, ''),
               COUNT(*), COALESCE(SUM(f.known_bytes), 0),
               SUM(CASE WHEN f.known_bytes IS NULL THEN 1 ELSE 0 END),
               MAX(fg.post_date_utc)
        FROM file_groups fg JOIN files f ON f.file_id = fg.file_id
        GROUP BY fg.group_id, fg.kind, COALESCE(fg.post_date_utc / 86400, -999999999), COALESCE(f.extension, '');

        INSERT INTO proto_rollup_sender
        SELECT fg.group_id, fg.kind,
               COALESCE(s.sender_id, 0),
               COUNT(*), COALESCE(SUM(f.known_bytes), 0),
               SUM(CASE WHEN f.known_bytes IS NULL THEN 1 ELSE 0 END),
               MAX(fg.post_date_utc)
        FROM file_groups fg JOIN files f ON f.file_id = fg.file_id
        LEFT JOIN senders s ON s.normalized_sender = f.normalized_sender
        GROUP BY fg.group_id, fg.kind, COALESCE(s.sender_id, 0);

        CREATE INDEX idx_proto_rollup_sender_count
            ON proto_rollup_sender(group_id, kind, file_count DESC, sender_id);
        ANALYZE;
    """)
    backfill_sec = round(time.perf_counter() - t_bf, 2)
    results["backfill_sec"] = backfill_sec

    b_day_ext = table_bytes(conn, "proto_rollup_day_ext")
    b_sender = table_bytes(conn, "proto_rollup_sender")
    b_sender_idx = table_bytes(conn, "idx_proto_rollup_sender_count")
    total_rollup_bytes = (b_day_ext or 0) + (b_sender or 0) + (b_sender_idx or 0)
    results["size_overhead"] = {
        "proto_rollup_day_ext_bytes": b_day_ext,
        "proto_rollup_sender_bytes": b_sender,
        "idx_proto_rollup_sender_count_bytes": b_sender_idx,
        "total_rollup_bytes": total_rollup_bytes,
        "pct_of_base_db": round((total_rollup_bytes / max(1, base_db_bytes)) * 100.0, 3),
    }

    # AFTER queries
    q1_after = """
        SELECT ext, SUM(file_count), SUM(known_bytes_sum)
        FROM proto_rollup_day_ext WHERE group_id = ? AND kind = ?
        GROUP BY ext ORDER BY SUM(file_count) DESC LIMIT 100
    """
    q2_after = """
        SELECT s.normalized_sender, r.file_count, r.latest_date
        FROM proto_rollup_sender r LEFT JOIN senders s ON s.sender_id = r.sender_id
        WHERE r.group_id = ? AND r.kind = ?
        ORDER BY r.file_count DESC LIMIT 100
    """
    q3_after = """
        SELECT utc_day, SUM(file_count), SUM(known_bytes_sum)
        FROM proto_rollup_day_ext WHERE group_id = ? AND kind = ? AND utc_day >= ?
        GROUP BY utc_day ORDER BY utc_day DESC
    """

    for label, gid in [("massive", args.group_id), ("small", args.small_group_id)]:
        print(f"[proto1] Running AFTER queries for {label} group_id={gid}...")
        a1, ar1 = timed(conn, q1_after, (gid, args.kind), args.reps)
        a2, ar2 = timed(conn, q2_after, (gid, args.kind), args.reps)
        a3, ar3 = timed(conn, q3_after, (gid, args.kind, cutoff_day), args.reps)
        gfc = conn.execute("SELECT file_count FROM group_file_counts WHERE group_id=? AND kind=?", (gid, args.kind)).fetchone()
        rsum = conn.execute("SELECT SUM(file_count) FROM proto_rollup_day_ext WHERE group_id=? AND kind=?", (gid, args.kind)).fetchone()
        g = results["groups"][label]
        g["after"] = {"q1_ext": a1, "q2_sender": a2, "q3_90d": a3}
        g["exact_match"] = {
            "group_file_counts": gfc[0] if gfc else 0,
            "rollup_sum": rsum[0] if rsum else 0,
            "q1_top5_match": g.pop("_r1") == ar1[:5],
            "q2_top5_match": g.pop("_r2") == ar2[:5],
            "q3_rows_match": g.pop("_r3_len") == len(ar3),
        }
        g["speedup_median_x"] = {
            "q1_ext": round(g["before"]["q1_ext"]["median_ms"] / max(0.001, a1["median_ms"]), 1),
            "q2_sender": round(g["before"]["q2_sender"]["median_ms"] / max(0.001, a2["median_ms"]), 1),
            "q3_90d": round(g["before"]["q3_90d"]["median_ms"] / max(0.001, a3["median_ms"]), 1),
        }

    # Simulate crawl batch write amplification (50 batches x 5,000 files)
    print("[proto1] Measuring simulated crawl-ingest write overhead (50 x 5,000 files)...")
    base_max_fid = conn.execute("SELECT COALESCE(MAX(file_id), 0) FROM files").fetchone()[0]
    base_times = []
    rollup_times = []
    for b in range(50):
        ts = 1790000000 + b * 60
        batch_day = ts // 86400
        # Baseline insert (files + file_groups only inside tx)
        t0 = time.perf_counter()
        conn.execute("BEGIN IMMEDIATE")
        for j in range(5000):
            fid = base_max_fid + b * 10000 + j + 1
            sid = (j % 500) + 1
            conn.execute(
                "INSERT INTO files(file_id, content_type, display_filename, extension, normalized_sender, normalized_subject, post_date_utc, known_bytes, completeness, availability, blake3_hex, created_revision, single_part) VALUES (?, 'photos', ?, 'jpg', ?, ?, ?, 250000, 'structurally_complete', 'available', NULL, 1, 1)",
                (fid, f"proto_{fid}.jpg", f"poster{sid:03d}@test.invalid", f"proto {fid}", ts, ),
            )
            conn.execute("INSERT INTO file_groups(group_id, kind, file_id, post_date_utc) VALUES (1, 0, ?, ?)", (fid, ts))
        conn.execute("COMMIT")
        base_times.append((time.perf_counter() - t0) * 1000.0)

        # Rollup batched upsert overhead (in-memory aggregated, 1 row per day+ext + 500 sender rows)
        t1 = time.perf_counter()
        conn.execute("BEGIN IMMEDIATE")
        conn.execute(
            """INSERT INTO proto_rollup_day_ext(group_id, kind, utc_day, ext, file_count, known_bytes_sum, unknown_size_count, latest_date)
               VALUES (1, 0, ?, 'jpg', 5000, 1250000000, 0, ?)
               ON CONFLICT(group_id, kind, utc_day, ext) DO UPDATE SET
                 file_count = file_count + excluded.file_count,
                 known_bytes_sum = known_bytes_sum + excluded.known_bytes_sum,
                 latest_date = MAX(latest_date, excluded.latest_date)""",
            (batch_day, ts),
        )
        conn.executemany(
            """INSERT INTO proto_rollup_sender(group_id, kind, sender_id, file_count, known_bytes_sum, unknown_size_count, latest_date)
               VALUES (1, 0, ?, 10, 2500000, 0, ?)
               ON CONFLICT(group_id, kind, sender_id) DO UPDATE SET
                 file_count = file_count + excluded.file_count,
                 known_bytes_sum = known_bytes_sum + excluded.known_bytes_sum,
                 latest_date = MAX(latest_date, excluded.latest_date)""",
            [(sid, ts) for sid in range(1, 501)],
        )
        conn.execute("COMMIT")
        rollup_times.append((time.perf_counter() - t1) * 1000.0)

    b_med = statistics.median(base_times)
    r_med = statistics.median(rollup_times)
    results["write_overhead_50x5000"] = {
        "baseline_batch": stats(base_times),
        "rollup_upsert_only": stats(rollup_times),
        "overhead_pct_median": round((r_med / max(0.001, b_med)) * 100.0, 2),
    }

    conn.close()
    os.remove(args.work_db)
    for ext in ("-wal", "-shm"):
        if os.path.exists(args.work_db + ext):
            os.remove(args.work_db + ext)

    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as fh:
        json.dump(results, fh, indent=2)
    print(f"[proto1] Saved {args.out}")


if __name__ == "__main__":
    main()
