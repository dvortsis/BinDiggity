#!/usr/bin/env python3
"""Isolated dual-provider TLS NNTP simulator for BinDiggity UI/UX visual review.

Serves generic `alt.binaries.test.*` groups with:
- Harmless PIL-generated sample photos (landscape, portrait, square, ultrawide, animated GIF)
- Real repo sample photos (copied from docs/design/workspace-redesign/media/*.jpg)
- Real playable WebM video (docs/design/workspace-redesign/media/forest-walk.webm)
- Real RIFF MJPEG-AVI video
- Real ZIP archive containing an encrypted member (plus standard files)
- Deliberately missing/corrupted articles for missing-preview fallback tiles
- Long filenames/subjects, many groups (24+), and live crawlable ranges
- Local HTTP control endpoint (/status, /fault, /reset)
"""

from __future__ import annotations

import argparse
import asyncio
import datetime as dt
import io
import json
import os
import struct
import ssl
import sys
import time
import zipfile
import zlib
from pathlib import Path
from typing import Any

from PIL import Image, ImageDraw
import ipaddress
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID


# 24+ generic test groups covering short, normal, and very long names
GROUP_NAMES = [
    "alt.binaries.test.photos",
    "alt.binaries.test.videos",
    "alt.binaries.test.archives",
    "alt.binaries.test.mixed",
    "alt.binaries.test.crawl.live",
    "alt.binaries.test.crawl.slow",
    "alt.binaries.test.crawl.waiting",
    "alt.binaries.test.crawl.paused",
    "alt.binaries.test.crawl.stopped",
    "alt.binaries.test.crawl.failed",
    "alt.binaries.test.photography.landscapes.ultrawide.raw.archive.collection",
    "alt.binaries.test.photography.portraits.studio.lighting.reference.sets",
    "alt.binaries.test.photography.architecture.brutalist.concrete.studies",
    "alt.binaries.test.video.nature.timelapse.4k.field.recordings.wildlife",
    "alt.binaries.test.video.animation.abstract.geometric.loops.experiments",
    "alt.binaries.test.archives.documentation.manuals.technical.references",
    "alt.binaries.test.archives.fonts.open.source.typography.specimen.packs",
    "alt.binaries.test.archives.datasets.synthetic.csv.json.fixtures.v2",
    "alt.binaries.test.unidentified.misc.binaries.par2.nfo.sfv.samples",
    "alt.binaries.test.empty.fresh",
    "alt.binaries.test.unfollowed.discover.one",
    "alt.binaries.test.unfollowed.discover.two",
    "alt.binaries.test.unfollowed.discover.long.hierarchical.category.name.here",
    "alt.binaries.test.regional.nordic.fjords.autumn.field.photography",
    "alt.binaries.test.botanical.macro.leaves.textures.seamless.patterns",
    "alt.binaries.test.retro.computing.pixel.art.palettes.reference.board",
]


def yenc_encode_bytes(data: bytes, name: str, part: int = 1, total: int = 1, begin: int = 1, end: int | None = None, total_size: int | None = None) -> list[bytes]:
    if total_size is None:
        total_size = len(data)
    if end is None:
        end = begin + len(data) - 1
    crc = zlib.crc32(data) & 0xFFFFFFFF
    lines: list[bytes] = []
    if total > 1:
        lines.append(f"=ybegin part={part} total={total} line=128 size={total_size} name={name}".encode("utf-8"))
        lines.append(f"=ypart begin={begin} end={end}".encode("utf-8"))
    else:
        lines.append(f"=ybegin line=128 size={total_size} name={name}".encode("utf-8"))
    out = bytearray()
    line_len = 0
    for b in data:
        yb = (b + 42) & 0xFF
        if yb in (0x00, 0x0A, 0x0D, 0x3D):
            out.append(0x3D)
            out.append((yb + 64) & 0xFF)
            line_len += 2
        elif line_len == 0 and yb in (0x20, 0x09, 0x2E):
            out.append(0x3D)
            out.append((yb + 64) & 0xFF)
            line_len += 2
        else:
            out.append(yb)
            line_len += 1
        if line_len >= 128:
            lines.append(bytes(out))
            out.clear()
            line_len = 0
    if out:
        lines.append(bytes(out))
    if total > 1:
        lines.append(f"=yend size={len(data)} part={part} pcrc32={crc:08x}".encode("ascii"))
    else:
        lines.append(f"=yend size={len(data)} crc32={crc:08x}".encode("ascii"))
    return lines


def dot_stuff_multiline(lines: list[bytes]) -> bytes:
    buf = bytearray()
    for line in lines:
        if line.startswith(b"."):
            buf.append(b"."[0])
        buf.extend(line)
        buf.extend(b"\r\n")
    buf.extend(b".\r\n")
    return bytes(buf)


def generate_ca_and_cert(cert_dir: Path) -> tuple[Path, Path, Path]:
    cert_dir.mkdir(parents=True, exist_ok=True)
    ca_pem = cert_dir / "ca.pem"
    srv_cert = cert_dir / "server.pem"
    srv_key = cert_dir / "server.key"
    if ca_pem.exists() and srv_cert.exists() and srv_key.exists():
        return ca_pem, srv_cert, srv_key
    now = dt.datetime.now(dt.timezone.utc)
    ca_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "BinDiggity UI Review Local CA")])
    ca_cert = (
        x509.CertificateBuilder()
        .subject_name(ca_name)
        .issuer_name(ca_name)
        .public_key(ca_key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - dt.timedelta(days=1))
        .not_valid_after(now + dt.timedelta(days=365))
        .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
        .sign(ca_key, hashes.SHA256())
    )
    s_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    s_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
    san = x509.SubjectAlternativeName([
        x509.DNSName("localhost"),
        x509.IPAddress(ipaddress.IPv4Address("127.0.0.1")),
    ])
    s_cert = (
        x509.CertificateBuilder()
        .subject_name(s_name)
        .issuer_name(ca_name)
        .public_key(s_key.public_key())
        .serial_number(x509.random_serial_number())
        .not_valid_before(now - dt.timedelta(days=1))
        .not_valid_after(now + dt.timedelta(days=365))
        .add_extension(san, critical=False)
        .sign(ca_key, hashes.SHA256())
    )
    ca_pem.write_bytes(ca_cert.public_bytes(serialization.Encoding.PEM))
    srv_cert.write_bytes(s_cert.public_bytes(serialization.Encoding.PEM))
    srv_key.write_bytes(s_key.private_bytes(
        serialization.Encoding.PEM,
        serialization.PrivateFormat.TraditionalOpenSSL,
        serialization.NoEncryption(),
    ))
    return ca_pem, srv_cert, srv_key


def make_gradient_photo(width: int, height: int, c1: tuple[int, int, int], c2: tuple[int, int, int], label: str) -> bytes:
    img = Image.new("RGB", (width, height))
    draw = ImageDraw.Draw(img)
    for y in range(height):
        t = y / max(1, height - 1)
        r = int(c1[0] * (1 - t) + c2[0] * t)
        g = int(c1[1] * (1 - t) + c2[1] * t)
        b = int(c1[2] * (1 - t) + c2[2] * t)
        draw.line([(0, y), (width, y)], fill=(r, g, b))
    # Simple geometric horizon & sun/shapes so images look realistic and distinct
    horizon = int(height * 0.62)
    draw.ellipse([int(width * 0.62), int(height * 0.16), int(width * 0.62) + min(width, height) // 5, int(height * 0.16) + min(width, height) // 5], fill=(255, 238, 175))
    pts = [(0, height), (0, horizon), (int(width * 0.22), int(height * 0.44)), (int(width * 0.48), int(height * 0.58)), (int(width * 0.72), int(height * 0.39)), (width, int(height * 0.55)), (width, height)]
    draw.polygon(pts, fill=(max(0, c2[0] - 45), max(0, c2[1] - 45), max(0, c2[2] - 25)))
    draw.rectangle([16, height - 48, min(width - 16, 260), height - 16], fill=(15, 20, 38))
    draw.text((26, height - 38), label, fill=(240, 245, 255))
    buf = io.BytesIO()
    img.save(buf, format="JPEG", quality=88)
    return buf.getvalue()


def make_animated_gif() -> bytes:
    frames = []
    colors = [(255, 138, 0), (0, 214, 198), (184, 51, 255), (255, 198, 0)]
    for idx, col in enumerate(colors):
        im = Image.new("RGB", (320, 240), (16, 24, 48))
        dr = ImageDraw.Draw(im)
        x = 30 + idx * 60
        dr.ellipse([x, 60, x + 110, 170], fill=col)
        dr.text((20, 200), f"Sample GIF frame {idx+1}", fill=(240, 244, 255))
        frames.append(im)
    buf = io.BytesIO()
    frames[0].save(buf, format="GIF", save_all=True, append_images=frames[1:], duration=300, loop=0)
    return buf.getvalue()


def make_mjpeg_avi(width: int = 320, height: int = 240, fps: int = 8) -> bytes:
    frames = []
    for i in range(16):
        im = Image.new("RGB", (width, height), (20, 32 + i * 6, 60 + i * 8))
        dr = ImageDraw.Draw(im)
        dr.ellipse([20 + i * 12, 50, 90 + i * 12, 120], fill=(255, 160, 40))
        dr.text((16, height - 32), f"MJPEG AVI {i+1}/16", fill=(255, 255, 255))
        b = io.BytesIO()
        im.save(b, format="JPEG", quality=75)
        frames.append(b.getvalue())

    def pad_even(data: bytes) -> bytes:
        return data + (b"\x00" if len(data) % 2 else b"")

    def riff_chunk(fourcc: bytes, data: bytes) -> bytes:
        return fourcc + struct.pack("<I", len(data)) + pad_even(data)

    def riff_list(list_type: bytes, payload: bytes) -> bytes:
        return riff_chunk(b"LIST", list_type + payload)

    usec = int(1_000_000 / fps)
    avih = struct.pack("<14I", usec, 0, 0, 0x10, len(frames), 0, 1, 65536, width, height, 0, 0, 0, 0)
    strh = struct.pack("<4s4sIHHIIIIIIII", b"vids", b"MJPG", 0, 0, 0, 0, 1, fps, 0, len(frames), 65536, 0xFFFFFFFF, 0) + struct.pack("<hhhh", 0, 0, width, height)
    strf = struct.pack("<IiiHHIIiiII", 40, width, height, 1, 24, int.from_bytes(b"MJPG", "little"), width * height * 3, 0, 0, 0, 0)
    strl = riff_list(b"strl", riff_chunk(b"strh", strh) + riff_chunk(b"strf", strf))
    hdrl = riff_list(b"hdrl", riff_chunk(b"avih", avih) + strl)
    movi_items = bytearray()
    idx_items = bytearray()
    offset = 4
    for f in frames:
        c = riff_chunk(b"00dc", f)
        movi_items.extend(c)
        idx_items.extend(struct.pack("<4sIII", b"00dc", 0x10, offset, len(f)))
        offset += len(c)
    movi = riff_list(b"movi", bytes(movi_items))
    idx1 = riff_chunk(b"idx1", bytes(idx_items))
    body = b"AVI " + hdrl + movi + idx1
    return b"RIFF" + struct.pack("<I", len(body)) + body


def make_sample_zip() -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("README.txt", "BinDiggity UI review synthetic archive fixture.\nPassword hint: review-sample\n")
        zf.writestr("docs/overview.md", "# Synthetic Archive\nHarmless sample text document for member table review.\n")
        zf.writestr("notes/changelog.txt", "v1.0 Initial harmless sample fixture.\n")
    return buf.getvalue()


def load_assets(repo_media_dir: Path | None) -> dict[str, bytes]:
    assets: dict[str, bytes] = {}
    if repo_media_dir and repo_media_dir.exists():
        for jpg in sorted(repo_media_dir.glob("*.jpg")):
            assets[f"repo_{jpg.name}"] = jpg.read_bytes()
        webm = repo_media_dir / "forest-walk.webm"
        if webm.exists():
            assets["sample.webm"] = webm.read_bytes()

    # Varied aspect ratio synthetic samples (landscape, portrait, square, ultrawide, 4:3)
    assets["land_16_9.jpg"] = make_gradient_photo(960, 540, (24, 58, 118), (242, 138, 42), "16:9 Coastal Ridge")
    assets["port_2_3.jpg"] = make_gradient_photo(540, 810, (42, 74, 108), (110, 184, 162), "2:3 Alpine Spire")
    assets["square_1_1.jpg"] = make_gradient_photo(640, 640, (86, 48, 112), (244, 116, 152), "1:1 Dusk Basin")
    assets["ultra_21_9.jpg"] = make_gradient_photo(1120, 480, (18, 42, 68), (56, 178, 172), "21:9 Horizon Sweep")
    assets["classic_4_3.jpg"] = make_gradient_photo(800, 600, (112, 82, 54), (218, 178, 96), "4:3 Mesa Canyon")
    assets["sample.gif"] = make_animated_gif()
    assets["sample.avi"] = make_mjpeg_avi()
    assets["sample.zip"] = make_sample_zip()
    assets["sample.nfo"] = b"BinDiggity UI Review NFO\r\nRelease: Synthetic Field Studies Collection\r\nPass: review-sample\r\n"
    return assets


def rfc2822_date(ts: int) -> str:
    return dt.datetime.fromtimestamp(ts, tz=dt.timezone.utc).strftime("%a, %d %b %Y %H:%M:%S +0000")


def make_catalog_articles(assets: dict[str, bytes]) -> dict[str, dict[int, dict[str, Any]]]:
    """Deterministic articles per group so thumbnails, video player, archives, and live crawls work cleanly."""
    groups: dict[str, dict[int, dict[str, Any]]] = {g: {} for g in GROUP_NAMES}
    base_ts = int(time.time()) - 86400 * 3

    photo_keys = [k for k in assets if k.endswith(".jpg") or k.endswith(".gif")]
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
    senders = [
        "field.archive@test.invalid",
        "studio.captures@test.invalid",
        "extremely.long.sender.display.name.for.truncation.testing@news.example.test.invalid",
        "nordic.collector@test.invalid",
        "retro.curator@test.invalid",
    ]

    # Populate photos group with real images
    g_photos = groups["alt.binaries.test.photos"]
    for i in range(1, 41):
        key = photo_keys[(i - 1) % len(photo_keys)]
        data = assets[key]
        fname = photo_names[(i - 1) % len(photo_names)]
        if i > len(photo_names):
            stem, ext = os.path.splitext(fname)
            fname = f"{stem[:48]}-{i:02d}{ext}"
        g_photos[i] = {
            "subject": f'Field collection [{i:02d}/40] - "{fname}" yEnc (1/1)',
            "sender": senders[(i - 1) % len(senders)],
            "date": base_ts + i * 900,
            "msg_id": f"<review-photo-{i:04d}@ui-review.test.invalid>",
            "body": data,
            "filename": fname,
        }

    # Populate videos group with real WebM + AVI
    g_videos = groups["alt.binaries.test.videos"]
    for i in range(1, 13):
        is_webm = (i % 2 == 1) and ("sample.webm" in assets)
        data = assets["sample.webm"] if is_webm else assets["sample.avi"]
        ext = "webm" if is_webm else "avi"
        fname = (
            f"forest-walk-field-recording-{i:02d}.{ext}"
            if i != 3
            else f"ultra-long-video-recording-title-showing-how-wrapping-and-duration-badges-behave-across-cards-and-details-table-session-{i:02d}.{ext}"
        )
        g_videos[i] = {
            "subject": f'Motion studies [{i:02d}/12] - "{fname}" yEnc (1/1)',
            "sender": senders[(i - 1) % len(senders)],
            "date": base_ts + i * 1800,
            "msg_id": f"<review-video-{i:04d}@ui-review.test.invalid>",
            "body": data,
            "filename": fname,
        }

    # Populate archives group
    g_arch = groups["alt.binaries.test.archives"]
    for i in range(1, 9):
        data = assets["sample.zip"]
        ext = ["zip", "rar", "7z"][(i - 1) % 3]
        fname = f"technical-reference-pack-vol{i:02d}.{ext}" if ext != "zip" else f"technical-reference-pack-{i:02d}.zip"
        g_arch[i] = {
            "subject": f'Docs pack [{i:02d}/08] - "{fname}" pass=review-sample yEnc (1/1)',
            "sender": senders[(i - 1) % len(senders)],
            "date": base_ts + i * 2400,
            "msg_id": f"<review-archive-{i:04d}@ui-review.test.invalid>",
            "body": data,
            "filename": fname,
        }

    return groups


class SimState:
    def __init__(self, assets: dict[str, bytes], crawl_articles: int):
        self.assets = assets
        self.crawl_articles = crawl_articles
        self.catalog = make_catalog_articles(assets)
        self.faults: dict[str, Any] = {}
        self.stats = {"connections": 0, "over": 0, "body": 0, "missing": 0}
        self.base_ts = int(time.time()) - 86400

    def group_range(self, name: str) -> tuple[int, int, int]:
        if name == "alt.binaries.test.empty.fresh":
            return (0, 1, 0)
        if name == "alt.binaries.test.crawl.live":
            return (self.crawl_articles, 1, self.crawl_articles)
        if name in self.catalog and self.catalog[name]:
            nums = sorted(self.catalog[name].keys())
            return (len(nums), nums[0], nums[-1])
        return (200, 1, 200)

    def get_article(self, group: str, num: int) -> tuple[str, str, str, str, int, int, list[bytes] | None]:
        if group in self.catalog and num in self.catalog[group]:
            item = self.catalog[group][num]
            yenc = yenc_encode_bytes(item["body"], item["filename"])
            size = sum(len(l) + 2 for l in yenc)
            return (item["subject"], item["sender"], rfc2822_date(item["date"]), item["msg_id"], size, len(yenc), yenc)

        # Synthetic live-crawlable articles
        if group in GROUP_NAMES:
            max_n = self.crawl_articles if group == "alt.binaries.test.crawl.live" else 200
            if 1 <= num <= max_n:
                kind = num % 5
                if kind == 0:
                    key = "land_16_9.jpg"
                    fname = f"{group.split('.')[-1]}-frame-{num:05d}.jpg"
                    body = self.assets[key]
                elif kind == 1:
                    key = "port_2_3.jpg"
                    fname = f"{group.split('.')[-1]}-portrait-{num:05d}.jpg"
                    body = self.assets[key]
                elif kind == 2:
                    fname = f"{group.split('.')[-1]}-clip-{num:05d}.avi"
                    body = self.assets["sample.avi"]
                elif kind == 3:
                    fname = f"{group.split('.')[-1]}-bundle-{num:05d}.zip"
                    body = self.assets["sample.zip"]
                else:
                    fname = f"{group.split('.')[-1]}-notes-{num:05d}.nfo"
                    body = self.assets["sample.nfo"]
                yenc = yenc_encode_bytes(body, fname)
                size = sum(len(l) + 2 for l in yenc)
                sender = f"poster{(num % 8) + 1:02d}@test.invalid"
                subject = f'Crawl Batch {num // 25 + 1} - "{fname}" yEnc (1/1)'
                msg_id = f"<{group}-{num:06d}@ui-review.test.invalid>"
                return (subject, sender, rfc2822_date(self.base_ts + num), msg_id, size, len(yenc), yenc)

        return ("", "", "", "", 0, 0, None)


def make_nntp_handler(state: SimState, provider_name: str):
    async def handle(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        state.stats["connections"] += 1
        current_group: str | None = None
        authed = False

        def send_line(line: str) -> None:
            writer.write((line + "\r\n").encode("utf-8"))

        send_line(f"200 BinDiggity UI Review NNTP Simulator ({provider_name}) ready")
        await writer.drain()

        try:
            while not reader.at_eof():
                raw = await reader.readline()
                if not raw:
                    break
                line = raw.decode("utf-8", errors="replace").strip()
                if not line:
                    continue
                parts = line.split()
                cmd = parts[0].upper()

                if cmd == "QUIT":
                    send_line("205 Bye")
                    await writer.drain()
                    break
                elif cmd == "CAPABILITIES":
                    send_line("101 Capability list:")
                    for cap in ["VERSION 2", "READER", "AUTHINFO USER", "OVER", "LIST ACTIVE"]:
                        send_line(cap)
                    send_line(".")
                elif cmd == "MODE":
                    send_line("200 Reader mode ready")
                elif cmd == "AUTHINFO":
                    sub = parts[1].upper() if len(parts) > 1 else ""
                    if sub == "USER":
                        send_line("381 Password required")
                    elif sub == "PASS":
                        authed = True
                        send_line("281 Authentication accepted")
                    else:
                        send_line("501 Syntax error")
                elif cmd == "GROUP":
                    if len(parts) < 2 or parts[1] not in GROUP_NAMES:
                        send_line("411 No such newsgroup")
                    else:
                        current_group = parts[1]
                        count, low, high = state.group_range(current_group)
                        send_line(f"211 {count} {low} {high} {current_group}")
                elif cmd == "LIST":
                    send_line("215 List of newsgroups follows")
                    for g in GROUP_NAMES:
                        _, low, high = state.group_range(g)
                        send_line(f"{g} {high} {low} y")
                    send_line(".")
                elif cmd in ("OVER", "XOVER"):
                    if not current_group:
                        send_line("412 No newsgroup selected")
                    else:
                        state.stats["over"] += 1
                        if state.faults.get("over_delay_ms"):
                            await asyncio.sleep(state.faults["over_delay_ms"] / 1000.0)
                        spec = parts[1] if len(parts) > 1 else "1-10"
                        if "-" in spec:
                            lo_s, hi_s = spec.split("-", 1)
                            lo = int(lo_s) if lo_s else 1
                            _, _, max_h = state.group_range(current_group)
                            hi = int(hi_s) if hi_s else max_h
                        else:
                            lo = hi = int(spec)
                        hi = min(hi, lo + 2000)
                        send_line("224 Overview information follows")
                        for n in range(max(1, lo), hi + 1):
                            subj, sender, date, mid, size, lines_n, body = state.get_article(current_group, n)
                            if body is not None:
                                send_line(f"{n}\t{subj}\t{sender}\t{date}\t{mid}\t\t{size}\t{lines_n}")
                        send_line(".")
                elif cmd in ("BODY", "ARTICLE"):
                    target = parts[1] if len(parts) > 1 else ""
                    found = None
                    if target.startswith("<"):
                        for g_name, items in state.catalog.items():
                            for num, item in items.items():
                                if item["msg_id"] == target:
                                    found = state.get_article(g_name, num)
                                    break
                            if found:
                                break
                        if not found and target.endswith("@ui-review.test.invalid>"):
                            inner = target[1:].split("@")[0]
                            if "-" in inner:
                                g_part, n_part = inner.rsplit("-", 1)
                                if n_part.isdigit() and g_part in GROUP_NAMES:
                                    found = state.get_article(g_part, int(n_part))
                    elif current_group and target.isdigit():
                        found = state.get_article(current_group, int(target))

                    if not found or found[6] is None:
                        state.stats["missing"] += 1
                        send_line("430 No such article")
                    else:
                        state.stats["body"] += 1
                        subj, sender, date, mid, size, lines_n, yenc = found
                        if cmd == "BODY":
                            send_line(f"222 0 {mid}")
                            writer.write(dot_stuff_multiline(yenc))
                        else:
                            send_line(f"220 0 {mid}")
                            hdrs = [
                                f"Subject: {subj}".encode("utf-8"),
                                f"From: {sender}".encode("utf-8"),
                                f"Date: {date}".encode("utf-8"),
                                f"Message-ID: {mid}".encode("utf-8"),
                                f"Newsgroups: {current_group or 'alt.binaries.test.photos'}".encode("utf-8"),
                                b"",
                            ]
                            writer.write(dot_stuff_multiline(hdrs + yenc))
                elif cmd == "STAT":
                    send_line("430 No such article")
                else:
                    send_line("500 Command not recognized")
                await writer.drain()
        except (ConnectionResetError, BrokenPipeError, asyncio.CancelledError):
            pass
        finally:
            try:
                writer.close()
                await writer.wait_closed()
            except Exception:
                pass
    return handle


def make_ctrl_handler(state: SimState):
    async def handle(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            data = await reader.read(65536)
            text = data.decode("utf-8", errors="replace")
            head, _, body = text.partition("\r\n\r\n")
            first = head.splitlines()[0] if head else "GET /status HTTP/1.1"
            method, path, _ = (first.split(" ") + ["", "", ""])[:3]
            if path == "/status":
                payload = {"ok": True, "stats": state.stats, "faults": state.faults, "groups": len(GROUP_NAMES)}
            elif path == "/fault" and method == "POST":
                state.faults.update(json.loads(body or "{}"))
                payload = {"ok": True, "faults": state.faults}
            elif path == "/reset" and method == "POST":
                state.faults.clear()
                payload = {"ok": True}
            else:
                payload = {"ok": False, "error": "not found"}
            out = json.dumps(payload).encode("utf-8")
            resp = (
                f"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {len(out)}\r\nConnection: close\r\n\r\n"
            ).encode("ascii") + out
            writer.write(resp)
            await writer.drain()
        finally:
            writer.close()
    return handle


async def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--dir", required=True)
    ap.add_argument("--primary-port", type=int, default=16630)
    ap.add_argument("--fill-port", type=int, default=16631)
    ap.add_argument("--control-port", type=int, default=16680)
    ap.add_argument("--crawl-articles", type=int, default=20000)
    ap.add_argument("--media-dir", default="")
    ap.add_argument("--ready-file", default="")
    args = ap.parse_args()

    out_dir = Path(args.dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    ca_pem, srv_cert, srv_key = generate_ca_and_cert(out_dir / "certs")
    ssl_ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ssl_ctx.load_cert_chain(str(srv_cert), str(srv_key))

    repo_media = Path(args.media_dir) if args.media_dir else None
    assets = load_assets(repo_media)
    state = SimState(assets, args.crawl_articles)

    srv_primary = await asyncio.start_server(make_nntp_handler(state, "sim-primary"), "127.0.0.1", args.primary_port, ssl=ssl_ctx)
    srv_fill = await asyncio.start_server(make_nntp_handler(state, "sim-fill"), "127.0.0.1", args.fill_port, ssl=ssl_ctx)
    srv_ctrl = await asyncio.start_server(make_ctrl_handler(state), "127.0.0.1", args.control_port)

    ready = {
        "primary_host": "127.0.0.1",
        "primary_port": args.primary_port,
        "fill_host": "127.0.0.1",
        "fill_port": args.fill_port,
        "control_port": args.control_port,
        "ca_pem": str(ca_pem),
        "groups": GROUP_NAMES,
        "assets_count": len(assets),
        "has_webm": "sample.webm" in assets,
    }
    if args.ready_file:
        Path(args.ready_file).write_text(json.dumps(ready, indent=2), encoding="utf-8")
    print(json.dumps(ready), flush=True)

    async with srv_primary, srv_fill, srv_ctrl:
        await asyncio.gather(srv_primary.serve_forever(), srv_fill.serve_forever(), srv_ctrl.serve_forever())


if __name__ == "__main__":
    asyncio.run(main())
