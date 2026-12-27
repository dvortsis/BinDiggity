#!/usr/bin/env python3
"""Calibrated slow-drive contention simulator for BinDiggity daily-use audits.

Generates concurrent random 4 KiB read/write + FlushFileBuffers (fsync) load
against scratch files in a target directory on the same physical volume as the
synthetic catalog, approximating encrypted exFAT overhead without modifying OS
settings or requiring Administrator privileges.
"""

from __future__ import annotations

import argparse
import json
import os
import random
import signal
import statistics
import sys
import threading
import time
from pathlib import Path


BLOCK_SIZE = 4096


def percentile(values: list[float], p: float) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    idx = min(len(ordered) - 1, max(0, int(round((p / 100.0) * (len(ordered) - 1)))))
    return ordered[idx]


def ensure_probe_file(path: Path, size_mb: int) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    target = size_mb * 1024 * 1024
    if path.exists() and path.stat().st_size == target:
        return
    chunk = os.urandom(1024 * 1024)
    with open(path, "wb") as f:
        for _ in range(size_mb):
            f.write(chunk)
        f.flush()
        os.fsync(f.fileno())


def probe_latency(path: Path, reads: int = 200, syncs: int = 30) -> dict[str, float]:
    size = path.stat().st_size
    max_block = max(1, (size // BLOCK_SIZE) - 1)
    rng = random.Random(42)

    read_ms: list[float] = []
    with open(path, "r+b", buffering=0) as f:
        for _ in range(reads):
            off = rng.randint(0, max_block) * BLOCK_SIZE
            t0 = time.perf_counter()
            f.seek(off)
            f.read(BLOCK_SIZE)
            read_ms.append((time.perf_counter() - t0) * 1000.0)

        payload = os.urandom(BLOCK_SIZE)
        sync_ms: list[float] = []
        for _ in range(syncs):
            off = rng.randint(0, max_block) * BLOCK_SIZE
            t0 = time.perf_counter()
            f.seek(off)
            f.write(payload)
            os.fsync(f.fileno())
            sync_ms.append((time.perf_counter() - t0) * 1000.0)

    return {
        "rand_read_p50_ms": round(percentile(read_ms, 50), 3),
        "rand_read_p95_ms": round(percentile(read_ms, 95), 3),
        "rand_read_max_ms": round(max(read_ms) if read_ms else 0.0, 3),
        "write_fsync_p50_ms": round(percentile(sync_ms, 50), 3),
        "write_fsync_p95_ms": round(percentile(sync_ms, 95), 3),
        "write_fsync_max_ms": round(max(sync_ms) if sync_ms else 0.0, 3),
    }


def worker_loop(
    file_path: Path,
    stop: threading.Event,
    read_ratio: float,
    fsync_every: int,
    seed: int,
    sleep_ms: float,
) -> None:
    rng = random.Random(seed)
    size = file_path.stat().st_size
    max_block = max(1, (size // BLOCK_SIZE) - 1)
    payload = os.urandom(BLOCK_SIZE)
    writes = 0
    with open(file_path, "r+b", buffering=0) as f:
        while not stop.is_set():
            off = rng.randint(0, max_block) * BLOCK_SIZE
            f.seek(off)
            if rng.random() < read_ratio:
                f.read(BLOCK_SIZE)
            else:
                f.write(payload)
                writes += 1
                if fsync_every > 0 and writes % fsync_every == 0:
                    os.fsync(f.fileno())
            if sleep_ms > 0:
                stop.wait(sleep_ms / 1000.0)


def run_calibrate(args: argparse.Namespace) -> int:
    work_dir = Path(args.dir)
    work_dir.mkdir(parents=True, exist_ok=True)
    probe_file = work_dir / "probe.bin"
    ensure_probe_file(probe_file, args.probe_mb)

    worker_files = []
    for i in range(args.workers):
        wf = work_dir / f"load-{i}.bin"
        ensure_probe_file(wf, args.worker_mb)
        worker_files.append(wf)

    baseline = probe_latency(probe_file, reads=args.reads, syncs=args.syncs)

    stop = threading.Event()
    threads = [
        threading.Thread(
            target=worker_loop,
            args=(wf, stop, args.read_ratio, args.fsync_every, 1000 + i, args.sleep_ms),
            daemon=True,
        )
        for i, wf in enumerate(worker_files)
    ]
    for t in threads:
        t.start()
    time.sleep(0.5)
    stressed = probe_latency(probe_file, reads=args.reads, syncs=args.syncs)
    stop.set()
    for t in threads:
        t.join(timeout=5.0)

    result = {
        "dir": str(work_dir),
        "workers": args.workers,
        "worker_mb": args.worker_mb,
        "probe_mb": args.probe_mb,
        "read_ratio": args.read_ratio,
        "fsync_every": args.fsync_every,
        "sleep_ms": args.sleep_ms,
        "baseline": baseline,
        "stressed": stressed,
    }
    text = json.dumps(result, indent=2)
    if args.out:
        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(text + "\n", encoding="utf-8")
    print(text)
    return 0


def run_load(args: argparse.Namespace) -> int:
    work_dir = Path(args.dir)
    work_dir.mkdir(parents=True, exist_ok=True)
    worker_files = []
    for i in range(args.workers):
        wf = work_dir / f"load-{i}.bin"
        ensure_probe_file(wf, args.worker_mb)
        worker_files.append(wf)

    stop = threading.Event()

    def handle_stop(_signum: int, _frame: object) -> None:
        stop.set()

    signal.signal(signal.SIGINT, handle_stop)
    signal.signal(signal.SIGTERM, handle_stop)

    stop_file = Path(args.stop_file) if args.stop_file else None

    threads = [
        threading.Thread(
            target=worker_loop,
            args=(wf, stop, args.read_ratio, args.fsync_every, 2000 + i, args.sleep_ms),
            daemon=True,
        )
        for i, wf in enumerate(worker_files)
    ]
    for t in threads:
        t.start()
    print(
        json.dumps({"event": "slow_io_started", "workers": args.workers, "pid": os.getpid()}),
        flush=True,
    )

    t0 = time.monotonic()
    while not stop.is_set():
        if args.duration_sec > 0 and (time.monotonic() - t0) >= args.duration_sec:
            break
        if stop_file and stop_file.exists():
            break
        stop.wait(0.25)

    stop.set()
    for t in threads:
        t.join(timeout=5.0)
    print(json.dumps({"event": "slow_io_stopped", "elapsed_sec": round(time.monotonic() - t0, 2)}), flush=True)
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Calibrated slow-drive I/O contention tool")
    sub = parser.add_subparsers(dest="cmd", required=True)

    for name in ("calibrate", "run"):
        p = sub.add_parser(name)
        p.add_argument("--dir", required=True, help="Scratch directory for load/probe files")
        p.add_argument("--workers", type=int, default=4)
        p.add_argument("--worker-mb", type=int, default=128)
        p.add_argument("--read-ratio", type=float, default=0.6)
        p.add_argument("--fsync-every", type=int, default=2)
        p.add_argument("--sleep-ms", type=float, default=0.0)
        if name == "calibrate":
            p.add_argument("--probe-mb", type=int, default=128)
            p.add_argument("--reads", type=int, default=250)
            p.add_argument("--syncs", type=int, default=40)
            p.add_argument("--out", default="")
        else:
            p.add_argument("--duration-sec", type=float, default=0.0)
            p.add_argument("--stop-file", default="")

    args = parser.parse_args()
    if args.cmd == "calibrate":
        return run_calibrate(args)
    return run_load(args)


if __name__ == "__main__":
    raise SystemExit(main())
