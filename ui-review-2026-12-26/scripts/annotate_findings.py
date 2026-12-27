#!/usr/bin/env python3
"""Annotate raw screenshots with high-contrast callout boxes, labels, and a clean
header banner that never obscures the defect area.

Usage:
  python annotate_findings.py --captures <dir> --spec <annotations.json> --out-dir <dir>
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont


COLORS = {
    "High": (180, 35, 24),      # DS danger #B42318
    "Blocking": (180, 35, 24),
    "Medium": (186, 90, 16),    # DS accent #BA5A10
    "Important": (186, 90, 16),
    "Low": (23, 112, 62),       # DS success #17703E
    "Polish": (56, 82, 130),
}


def load_font(size: int, bold: bool = False) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    candidates = [
        r"C:\Windows\Fonts\segoeuib.ttf" if bold else r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arialbd.ttf" if bold else r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\DejaVuSans-Bold.ttf" if bold else r"C:\Windows\Fonts\DejaVuSans.ttf",
    ]
    for p in candidates:
        if Path(p).exists():
            try:
                return ImageFont.truetype(p, size)
            except Exception:
                pass
    return ImageFont.load_default()


def annotate_one(src_path: Path, dst_path: Path, spec: dict) -> None:
    im = Image.open(src_path).convert("RGBA")
    w, h = im.size

    # Crop optional region (keeps full-context screenshots readable when inspecting fine details)
    crop = spec.get("crop")
    ox = oy = 0
    if crop:
        x0, y0, x1, y1 = [int(v) for v in crop]
        x0, y0 = max(0, x0), max(0, y0)
        x1, y1 = min(w, x1), min(h, y1)
        im = im.crop((x0, y0, x1, y1))
        ox, oy = x0, y0
        w, h = im.size

    # Banner height sits ABOVE the screenshot so it never hides any pixel of the defect
    banner_h = 64
    canvas = Image.new("RGBA", (w, h + banner_h), (11, 18, 53, 255))
    canvas.paste(im, (0, banner_h))

    overlay = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    dr = ImageDraw.Draw(overlay)

    f_id = load_font(22, bold=True)
    f_sub = load_font(16, bold=False)
    f_tag = load_font(15, bold=True)

    pri = spec.get("priority", "Medium")
    accent = COLORS.get(pri, (186, 90, 16))
    fid = spec.get("id", "F??")
    title = spec.get("title", "")
    meta = spec.get("meta", "")

    # Banner badge + title + metadata
    badge_w = 104
    dr.rounded_rectangle([14, 12, 14 + badge_w, 52], radius=8, fill=accent + (255,))
    dr.text((26, 19), fid, font=f_id, fill=(255, 255, 255, 255))
    dr.text((134, 10), f"{title[:96]}", font=f_id, fill=(255, 255, 255, 255))
    dr.text((134, 37), f"{pri}  ·  {meta}", font=f_sub, fill=(208, 214, 232, 255))

    # Draw callout boxes on image area (offset by banner_h - oy)
    for idx, box in enumerate(spec.get("boxes", []), start=1):
        bx0, by0, bx1, by1 = [int(v) for v in box["rect"]]
        rx0, ry0 = bx0 - ox, by0 - oy + banner_h
        rx1, ry1 = bx1 - ox, by1 - oy + banner_h
        col = COLORS.get(box.get("tone", pri), accent)

        # Subtle translucent tint only on edges/stroke; keep interior readable
        dr.rectangle([rx0 - 3, ry0 - 3, rx1 + 3, ry1 + 3], outline=(255, 255, 255, 220), width=4)
        dr.rectangle([rx0, ry0, rx1, ry1], outline=col + (255,), width=4)

        label = box.get("label", "")
        if label:
            text = f"{idx}. {label}" if len(spec.get("boxes", [])) > 1 else label
            tb = dr.textbbox((0, 0), text, font=f_tag)
            tw, th = tb[2] - tb[0], tb[3] - tb[1]
            # Place pill above box if room, else below box
            ly = ry0 - th - 14
            if ly < banner_h + 6:
                ly = min(h + banner_h - th - 12, ry1 + 6)
            lx = max(8, min(w - tw - 22, rx0))
            dr.rounded_rectangle([lx, ly, lx + tw + 16, ly + th + 10], radius=6, fill=col + (245,), outline=(255, 255, 255, 230), width=2)
            dr.text((lx + 8, ly + 4), text, font=f_tag, fill=(255, 255, 255, 255))

    merged = Image.alpha_composite(canvas, overlay).convert("RGB")

    # Downscale gracefully if wider than 1600px so markdown previews stay crisp & compact in git
    if merged.width > 1600:
        nh = int(merged.height * (1600 / merged.width))
        merged = merged.resize((1600, nh), Image.Resampling.LANCZOS)

    dst_path.parent.mkdir(parents=True, exist_ok=True)
    merged.save(dst_path, format="PNG", optimize=True)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--captures", required=True)
    ap.add_argument("--spec", required=True)
    ap.add_argument("--out-dir", required=True)
    args = ap.parse_args()

    cap_dir = Path(args.captures)
    out_dir = Path(args.out_dir)
    specs = json.loads(Path(args.spec).read_text(encoding="utf-8"))
    for entry in specs:
        src = cap_dir / entry["source"]
        if not src.exists():
            print(f"[MISS] {entry['id']}: {src}")
            continue
        dst = out_dir / entry["output"]
        annotate_one(src, dst, entry)
        print(f"[OK]   {entry['id']} -> {dst.name}")


if __name__ == "__main__":
    main()
