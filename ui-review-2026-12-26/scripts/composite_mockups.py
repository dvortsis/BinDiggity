#!/usr/bin/env python3
"""Composite Before/After mockup PNGs from render_mockups.mjs manifest.json."""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont


def load_font(size: int, bold: bool = False) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    candidates = (
        [r"C:\Windows\Fonts\segoeuib.ttf", r"C:\Windows\Fonts\arialbd.ttf"]
        if bold
        else [r"C:\Windows\Fonts\segoeui.ttf", r"C:\Windows\Fonts\arial.ttf"]
    )
    for path in candidates:
        if os.path.exists(path):
            return ImageFont.truetype(path, size)
    return ImageFont.load_default()


def fit_to_height(img: Image.Image, target_h: int) -> Image.Image:
    if img.height == target_h:
        return img.convert("RGB")
    ratio = target_h / img.height
    target_w = max(1, round(img.width * ratio))
    return img.convert("RGB").resize((target_w, target_h), Image.Resampling.LANCZOS)


def composite_one(item: dict, panel_h: int = 675, clean_after: bool = False) -> None:
    before_path = Path(item["before"])
    after_path = Path(item["after"])
    out_path = Path(item["out"])

    before = fit_to_height(Image.open(before_path), panel_h)
    after = fit_to_height(Image.open(after_path), panel_h)

    pad = 18
    gap = 20
    header_h = 74
    label_h = 34
    border = 3

    total_w = pad + (before.width + border * 2) + gap + (after.width + border * 2) + pad
    total_h = header_h + label_h + (panel_h + border * 2) + pad

    canvas = Image.new("RGB", (total_w, total_h), "#F2F3F8")
    draw = ImageDraw.Draw(canvas)

    # Top header bar (#0B1235)
    draw.rectangle([0, 0, total_w, header_h], fill="#0B1235")

    f_id = load_font(22, bold=True)
    f_title = load_font(24, bold=True)
    f_sub = load_font(15, bold=False)
    f_badge = load_font(14, bold=True)

    # Accent ID pill (#BA5A10)
    pill_box = [pad, 17, pad + 72, 55]
    draw.rounded_rectangle(pill_box, radius=10, fill="#BA5A10")
    bbox = draw.textbbox((0, 0), item["id"], font=f_id)
    tw, th = bbox[2] - bbox[0], bbox[3] - bbox[1]
    draw.text((pill_box[0] + (72 - tw) // 2, pill_box[1] + (38 - th) // 2 - 2), item["id"], fill="#FFFFFF", font=f_id)

    title_x = pad + 88
    draw.text((title_x, 12), item["title"], fill="#FFFFFF", font=f_title)
    draw.text((title_x, 44), f"Resolves: {item['resolves']} · Design System Modern Light tokens", fill="#C9D1E6", font=f_sub)

    y_label = header_h + 6
    y_img = header_h + label_h

    # BEFORE panel (#B42318)
    bx = pad
    draw.rounded_rectangle([bx, y_label, bx + 150, y_label + 24], radius=6, fill="#B42318")
    draw.text((bx + 12, y_label + 3), "BEFORE (actual)", fill="#FFFFFF", font=f_badge)
    draw.rectangle([bx, y_img, bx + before.width + border * 2 - 1, y_img + panel_h + border * 2 - 1], outline="#B42318", width=border)
    canvas.paste(before, (bx + border, y_img + border))

    # AFTER panel (#17703E)
    ax = bx + before.width + border * 2 + gap
    draw.rounded_rectangle([ax, y_label, ax + 148, y_label + 24], radius=6, fill="#17703E")
    draw.text((ax + 12, y_label + 3), "AFTER (mockup)", fill="#FFFFFF", font=f_badge)
    draw.rectangle([ax, y_img, ax + after.width + border * 2 - 1, y_img + panel_h + border * 2 - 1], outline="#17703E", width=border)
    canvas.paste(after, (ax + border, y_img + border))

    out_path.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(out_path, format="PNG")
    print(f"[composite] {item['id']} -> {out_path} ({total_w}x{total_h})")

    if clean_after and after_path.exists():
        after_path.unlink()


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--manifest",
        default=os.path.join(os.environ.get("TEMP", ""), "bindiggity-mockup-chrome", "manifest.json"),
    )
    parser.add_argument("--panel-height", type=int, default=675)
    parser.add_argument("--clean-after", action="store_true")
    args = parser.parse_args()

    manifest = json.loads(Path(args.manifest).read_text(encoding="utf-8"))
    for item in manifest:
        composite_one(item, panel_h=args.panel_height, clean_after=args.clean_after)


if __name__ == "__main__":
    main()
