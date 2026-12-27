#!/usr/bin/env python3
"""Verify rendered pixel WCAG AA contrast for gradient, glass, and translucent regions
flagged in capture_ui_review.mjs telemetry.json."""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path

import numpy as np
from PIL import Image


def srgb_to_lin(c: np.ndarray) -> np.ndarray:
    c = c / 255.0
    return np.where(c <= 0.03928, c / 12.92, np.power((c + 0.055) / 1.055, 2.4))


def rel_lum(rgb: np.ndarray) -> float:
    lin = srgb_to_lin(rgb.astype(np.float64))
    return float(0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2])


def contrast_ratio(c1: np.ndarray, c2: np.ndarray) -> float:
    l1 = rel_lum(c1)
    l2 = rel_lum(c2)
    return (max(l1, l2) + 0.05) / (min(l1, l2) + 0.05)


def hex_to_rgb(h: str) -> np.ndarray:
    h = h.lstrip("#")
    return np.array([int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)], dtype=np.float64)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--telemetry", required=True)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    tel = json.loads(Path(args.telemetry).read_text(encoding="utf-8"))
    results = []
    failures = []

    for shot_name, entry in tel.get("shots", {}).items():
        probe = entry.get("probe") or {}
        img_path = Path(entry.get("file", ""))
        if not img_path.exists():
            continue
        dpr = float(probe.get("dpr") or 1.0)
        checks = probe.get("gradientChecks") or []
        if not checks:
            continue
        img = np.array(Image.open(img_path).convert("RGB"))
        ih, iw, _ = img.shape

        for item in checks:
            rect = item.get("rect") or {}
            x0 = max(0, int(rect.get("x", 0) * dpr))
            y0 = max(0, int(rect.get("y", 0) * dpr))
            x1 = min(iw, int((rect.get("x", 0) + rect.get("w", 0)) * dpr))
            y1 = min(ih, int((rect.get("y", 0) + rect.get("h", 0)) * dpr))
            if x1 - x0 < 6 or y1 - y0 < 6:
                continue
            crop = img[y0:y1, x0:x1]
            # Border ring pixels approximate the actual composited background behind the text
            ring = np.concatenate([
                crop[0:2, :, :].reshape(-1, 3),
                crop[-2:, :, :].reshape(-1, 3),
                crop[:, 0:2, :].reshape(-1, 3),
                crop[:, -2:, :].reshape(-1, 3),
            ], axis=0)
            med_bg = np.median(ring, axis=0)
            fg_rgb = hex_to_rgb(item.get("fg", "#000000"))
            cr = contrast_ratio(fg_rgb, med_bg)
            req = 3.0 if float(item.get("fontSize", 14)) >= 24 else 4.5
            rec = {
                "shot": shot_name,
                "skin": entry.get("skin"),
                "palette": entry.get("palette"),
                "text": item.get("text"),
                "sel": item.get("sel"),
                "fg": item.get("fg"),
                "sampled_bg": "#{:02x}{:02x}{:02x}".format(int(med_bg[0]), int(med_bg[1]), int(med_bg[2])),
                "ratio": round(cr, 2),
                "required": req,
                "pass": cr >= req,
                "rect": rect,
            }
            results.append(rec)
            if not rec["pass"]:
                failures.append(rec)

    summary = {
        "total_checked": len(results),
        "total_failures": len(failures),
        "failures": sorted(failures, key=lambda r: r["ratio"])[:80],
    }
    Path(args.out).write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(f"Pixel contrast checked={len(results)} failures={len(failures)} -> {args.out}")


if __name__ == "__main__":
    main()
