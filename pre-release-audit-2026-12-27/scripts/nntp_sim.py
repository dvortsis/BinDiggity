#!/usr/bin/env python3
"""Dual-provider TLS NNTP simulator with deterministic articles, real yEnc media,
and live HTTP fault-injection controls for BinDiggity daily-use audits.

Supports RFC 3977 / RFC 4643 / RFC 8054:
  CAPABILITIES, MODE READER, AUTHINFO USER/PASS, COMPRESS DEFLATE,
  GROUP, OVER, XOVER, XZVER, BODY, ARTICLE, STAT, QUIT.

Uses only generic newsgroup names (alt.binaries.test.*).
Generates a self-signed CA + localhost server cert using Python `cryptography`.
"""

from __future__ import annotations

import argparse
import asyncio
import datetime as dt
import hashlib
import json
import os
import socket
import ssl
import struct
import subprocess
import sys
import tempfile
import time
import zlib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID
import ipaddress


def yenc_encode_bytes(data: bytes, name: str, part: int = 1, total: int = 1, begin: int = 1, end: int | None = None, total_size: int | None = None) -> list[bytes]:
    """Encode raw bytes into yEnc CRLF-free lines (caller adds dot-stuffing & CRLF)."""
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
        if yb in (0x00, 0x0A, 0x0D, 0x3D):  # NUL, LF, CR, '='
            out.append(0x3D)
            out.append((yb + 64) & 0xFF)
            line_len += 2
        elif line_len == 0 and yb in (0x20, 0x09, 0x2E):  # leading space/tab/dot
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
    """Generate a self-signed CA and server cert valid for 127.0.0.1 and localhost."""
    cert_dir.mkdir(parents=True, exist_ok=True)
    ca_pem = cert_dir / "ca.pem"
    srv_cert = cert_dir / "server.pem"
    srv_key = cert_dir / "server.key"
    if ca_pem.exists() and srv_cert.exists() and srv_key.exists():
        return ca_pem, srv_cert, srv_key

    now = dt.datetime.now(dt.timezone.utc)
    ca_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "BinDiggity Audit Local CA")])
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
    srv_key.write_bytes(
        s_key.private_bytes(
            serialization.Encoding.PEM,
            serialization.PrivateFormat.TraditionalOpenSSL,
            serialization.NoEncryption(),
        )
    )
    return ca_pem, srv_cert, srv_key


def make_fallback_png(seed: int) -> bytes:
    """Tiny valid RGB PNG with no external dependencies."""
    w, h = 64, 64
    r = (seed * 53) & 0xFF
    g = (seed * 97) & 0xFF
    b = (seed * 193) & 0xFF
    raw = bytearray()
    for y in range(h):
        raw.append(0)
        for x in range(w):
            raw.extend([(r + x * 3) & 0xFF, (g + y * 3) & 0xFF, b])

    def chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def make_mjpeg_avi(frames: list[bytes], width: int, height: int, fps: int = 10) -> bytes:
    """Build a minimal valid RIFF MJPEG AVI container from raw JPEG frames."""
    def pad_even(data: bytes) -> bytes:
        return data + (b"\x00" if len(data) % 2 else b"")

    def riff_chunk(fourcc: bytes, data: bytes) -> bytes:
        padded = pad_even(data)
        return fourcc + struct.pack("<I", len(data)) + padded

    def riff_list(list_type: bytes, payload: bytes) -> bytes:
        return b"LIST" + struct.pack("<I", 4 + len(payload)) + list_type + payload

    usec_per_frame = max(1, int(1_000_000 // fps))
    max_frame = max(len(f) for f in frames)
    n_frames = len(frames)

    avih = struct.pack(
        "<14I",
        usec_per_frame, max_frame * fps, 0, 0x10,
        n_frames, 0, 1, max_frame,
        width, height, 0, 0, 0, 0,
    )
    strh = struct.pack(
        "<4s4sIHHIIIIIIII4h",
        b"vids", b"MJPG", 0, 0, 0, 0,
        1, fps, 0, n_frames, max_frame, 0, 0,
        0, 0, width, height,
    )
    strf = struct.pack(
        "<IiiHH4sIiiII",
        40, width, height, 1, 24, b"MJPG", width * height * 3, 0, 0, 0, 0,
    )
    strl = riff_list(b"strl", riff_chunk(b"strh", strh) + riff_chunk(b"strf", strf))
    hdrl = riff_list(b"hdrl", riff_chunk(b"avih", avih) + strl)

    movi_body = bytearray()
    idx_body = bytearray()
    offset = 4
    for frame in frames:
        chunk = riff_chunk(b"00dc", frame)
        movi_body.extend(chunk)
        idx_body.extend(struct.pack("<4sIII", b"00dc", 0x10, offset, len(frame)))
        offset += len(chunk)

    movi = riff_list(b"movi", bytes(movi_body))
    idx1 = riff_chunk(b"idx1", bytes(idx_body))
    body = b"AVI " + hdrl + movi + idx1
    return b"RIFF" + struct.pack("<I", len(body)) + body


def generate_media_assets(media_dir: Path, ffmpeg: str | None) -> dict[str, bytes]:
    """Create deterministic real image/video assets for preview & download verification."""
    media_dir.mkdir(parents=True, exist_ok=True)
    assets: dict[str, bytes] = {}

    try:
        from PIL import Image, ImageDraw
        has_pil = True
    except ImportError:
        has_pil = False

    colors = [(42, 111, 151), (188, 71, 73), (56, 102, 65), (212, 163, 115)]
    for i in range(4):
        jpg_path = media_dir / f"sample_{i}.jpg"
        if has_pil and not jpg_path.exists():
            img = Image.new("RGB", (640, 480), colors[i % 4])
            draw = ImageDraw.Draw(img)
            for k in range(0, 640, 64):
                draw.rectangle([k, 0, k + 32, 480], fill=(min(255, colors[i % 4][0] + 35), colors[i % 4][1], colors[i % 4][2]))
            draw.ellipse([180 + i * 20, 120, 420 + i * 20, 360], fill=(240, 240, 235))
            img.save(jpg_path, format="JPEG", quality=85)
        if jpg_path.exists():
            assets[f"sample_{i}.jpg"] = jpg_path.read_bytes()

    if has_pil:
        import io
        avi_path = media_dir / "sample_mjpeg.avi"
        if not avi_path.exists():
            frames: list[bytes] = []
            for fi in range(30):
                img = Image.new("RGB", (320, 180), (24, 34, 48))
                draw = ImageDraw.Draw(img)
                x = (fi * 10) % 260
                draw.rectangle([x, 40, x + 56, 140], fill=(235, 160, 52))
                draw.ellipse([260 - x, 20, 310 - x, 70], fill=(82, 190, 220))
                buf = io.BytesIO()
                img.save(buf, format="JPEG", quality=75)
                frames.append(buf.getvalue())
            avi_path.write_bytes(make_mjpeg_avi(frames, 320, 180, fps=10))
        if avi_path.exists():
            assets["sample_mjpeg.avi"] = avi_path.read_bytes()

        webm_path = media_dir / "sample_vp9.webm"
        if ffmpeg and Path(ffmpeg).is_file() and avi_path.exists() and not webm_path.exists():
            subprocess.run(
                [
                    ffmpeg, "-v", "error", "-y",
                    "-i", str(avi_path),
                    "-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8",
                    "-b:v", "200k", "-an", str(webm_path),
                ],
                check=False,
                timeout=30,
            )
        if webm_path.exists():
            assets["sample_vp9.webm"] = webm_path.read_bytes()

    for i in range(4):
        key = f"sample_{i}.png"
        p = media_dir / key
        if not p.exists():
            p.write_bytes(make_fallback_png(i + 1))
        assets[key] = p.read_bytes()

    # Deterministic 2 MiB binary archive payload for download/pause/resume/BLAKE3 tests
    arch = media_dir / "sample_payload.bin"
    if not arch.exists():
        # Compress-resistant deterministic bytes so throughput/resume behaves realistically
        buf = bytearray()
        for chunk_idx in range(64):
            buf.extend(hashlib.blake3(f"audit-chunk-{chunk_idx}".encode()).digest() * 1024 if hasattr(hashlib, "blake3") else hashlib.sha256(f"audit-chunk-{chunk_idx}".encode()).digest() * 1024)
        arch.write_bytes(bytes(buf))
    assets["sample_payload.bin"] = arch.read_bytes()

    # Write manifest with SHA256 hashes for verification
    manifest = {
        k: {"bytes": len(v), "sha256": hashlib.sha256(v).hexdigest()}
        for k, v in assets.items()
    }
    (media_dir / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return assets


@dataclass
class FaultState:
    drop_all: bool = False
    drop_on_command: str | None = None
    latency_ms: int = 0
    over_latency_ms: int = 0
    status_code: int | None = None
    status_text: str = "Simulated transient error"
    missing_every_primary: int = 0
    drop_body_after_bytes: int = 0
    truncated_over: bool = False
    connections_seen: int = 0
    commands_seen: int = 0
    over_rows_sent: int = 0
    body_bytes_sent: int = 0
    active_writers: set[asyncio.StreamWriter] = field(default_factory=set)

    def to_dict(self) -> dict[str, Any]:
        return {
            "drop_all": self.drop_all,
            "drop_on_command": self.drop_on_command,
            "latency_ms": self.latency_ms,
            "over_latency_ms": self.over_latency_ms,
            "status_code": self.status_code,
            "status_text": self.status_text,
            "missing_every_primary": self.missing_every_primary,
            "drop_body_after_bytes": self.drop_body_after_bytes,
            "truncated_over": self.truncated_over,
            "connections_seen": self.connections_seen,
            "commands_seen": self.commands_seen,
            "over_rows_sent": self.over_rows_sent,
            "body_bytes_sent": self.body_bytes_sent,
            "active_connections": len(self.active_writers),
        }


@dataclass
class GroupSpec:
    name: str
    low: int
    high: int


def make_group_specs(crawl_articles: int) -> dict[str, GroupSpec]:
    return {
        "alt.binaries.test.massive": GroupSpec("alt.binaries.test.massive", 1, 10000),
        "alt.binaries.test.photos": GroupSpec("alt.binaries.test.photos", 1, 10000),
        "alt.binaries.test.videos": GroupSpec("alt.binaries.test.videos", 1, 10000),
        "alt.binaries.test.archives": GroupSpec("alt.binaries.test.archives", 1, 10000),
        "alt.binaries.test.nzbs": GroupSpec("alt.binaries.test.nzbs", 1, 10000),
        "alt.binaries.test.mixed": GroupSpec("alt.binaries.test.mixed", 1, 10000),
        "alt.binaries.test.crawltarget": GroupSpec("alt.binaries.test.crawltarget", 1, crawl_articles),
    }


SENDERS = [f"poster{i:03d}@test.invalid" for i in range(1, 51)]
BASE_EPOCH = int(dt.datetime(2026, 6, 1, 12, 0, 0, tzinfo=dt.timezone.utc).timestamp())


def rfc2822_date(ts: int) -> str:
    return dt.datetime.fromtimestamp(ts, tz=dt.timezone.utc).strftime("%a, %d %b %Y %H:%M:%S +0000")


def deterministic_article(group: str, num: int, assets: dict[str, bytes]) -> tuple[str, str, str, str, int, int, list[bytes] | None]:
    """Return (subject, sender, date, msgid, declared_bytes, line_count, body_lines_or_None)."""
    sender = SENDERS[(num * 13) % len(SENDERS)]
    ts = BASE_EPOCH + (num % (180 * 86400))
    date = rfc2822_date(ts)
    gshort = group.rsplit(".", 1)[-1]
    msgid = f"<sim-{gshort}-{num}@audit.test.invalid>"

    # Deterministic preview/download fixtures live at article numbers 1..=64 in media groups
    if group == "alt.binaries.test.archives" and 1 <= num <= 64:
        file_idx = (num - 1) // 16 + 1
        sender = SENDERS[(file_idx * 13) % len(SENDERS)]
    if group in ("alt.binaries.test.photos", "alt.binaries.test.videos", "alt.binaries.test.archives", "alt.binaries.test.nzbs") and 1 <= num <= 64:
        if group == "alt.binaries.test.nzbs":
            fname = f"collection_{num:03d}.nzb"
            nzb_xml = (
                '<?xml version="1.0" encoding="UTF-8"?>\n'
                '<nzb xmlns="http://www.newzbin.com/DTD/2003/nzb">\n'
                f'  <file poster="{sender}" date="{ts}" subject="Sample &quot;sample_{num:03d}.jpg&quot; yEnc (1/1)">\n'
                '    <groups><group>alt.binaries.test.photos</group></groups>\n'
                f'    <segments><segment bytes="16384" number="1">sim-photos-{(num % 64) + 1}@audit.test.invalid</segment></segments>\n'
                '  </file>\n</nzb>\n'
            ).encode("utf-8")
            subject = f"[Audit NZB {num:03d}] \"{fname}\" yEnc (1/1)"
            lines = yenc_encode_bytes(nzb_xml, fname)
            return subject, sender, date, msgid, len(nzb_xml), len(lines), lines
        if group == "alt.binaries.test.photos":
            key = f"sample_{num % 4}.jpg" if f"sample_{num % 4}.jpg" in assets else f"sample_{num % 4}.png"
            data = assets[key]
            subject = f"[Audit Photo {num:03d}] \"photo_{num:03d}_{key}\" yEnc (1/1)"
            lines = yenc_encode_bytes(data, f"photo_{num:03d}_{key}")
            return subject, sender, date, msgid, len(data), len(lines), lines
        if group == "alt.binaries.test.videos":
            is_avi = (num % 2 == 0) and ("sample_mjpeg.avi" in assets)
            key = "sample_mjpeg.avi" if is_avi else ("sample_vp9.webm" if "sample_vp9.webm" in assets else "sample_payload.bin")
            data = assets[key]
            lines = yenc_encode_bytes(data, f"video_{num:03d}_{key}")
            subject = f"[Audit Video {num:03d}] \"video_{num:03d}_{key}\" yEnc (1/1)"
            return subject, sender, date, msgid, len(data), len(lines), lines
        if group == "alt.binaries.test.archives":
            data = assets["sample_payload.bin"]
            # Multi-part 16-segment archive starting at 1..16, 17..32, ...
            part = ((num - 1) % 16) + 1
            file_idx = (num - 1) // 16 + 1
            chunk_size = len(data) // 16
            start = (part - 1) * chunk_size
            end = len(data) if part == 16 else start + chunk_size
            chunk = data[start:end]
            fname = f"archive_bundle_{file_idx:02d}.bin"
            lines = yenc_encode_bytes(chunk, fname, part=part, total=16, begin=start + 1, end=end, total_size=len(data))
            subject = f"[Audit Archive {file_idx:02d}] \"{fname}\" yEnc ({part}/16)"
            return subject, sender, date, msgid, len(chunk), len(lines), lines

    # Crawl target: mix of single-part photos, 4-part photos, 10-part videos, 8-part archives, NZBs, obfuscated
    # Sender is kept consistent across all parts of a multipart file so reconstruction succeeds realistically.
    if group == "alt.binaries.test.crawltarget":
        bucket = num % 25
        grp_idx = num // 25
        mp_sender = SENDERS[(grp_idx * 13) % len(SENDERS)]
        if bucket < 10:
            part = bucket + 1
            fname = f"clip_{grp_idx:06d}.mp4"
            subject = f"TestSeries S01E{(grp_idx % 24) + 1:02d} \"{fname}\" yEnc ({part}/10)"
            return subject, mp_sender, date, msgid, 650_000, 5000, None
        if bucket < 18:
            part = (bucket - 10) + 1
            fname = f"bundle_{grp_idx:06d}.part01.rar"
            subject = f"TestPack_{grp_idx:06d} \"{fname}\" yEnc ({part}/8)"
            return subject, mp_sender, date, msgid, 520_000, 4000, None
        if bucket < 22:
            part = (bucket - 18) + 1
            fname = f"gallery_{grp_idx:06d}.jpg"
            subject = f"Gallery_{grp_idx // 5:05d} \"{fname}\" yEnc ({part}/4)"
            return subject, mp_sender, date, msgid, 320_000, 2400, None
        if bucket == 22:
            fname = f"index_{num:07d}.nzb"
            subject = f"IndexPack {(num % 200):03d} \"{fname}\" yEnc (1/1)"
            return subject, sender, date, msgid, 8_192, 100, None
        if bucket == 23:
            fname = f"snap_{num:07d}.jpg"
            subject = f"Snapshots {(num % 200):03d} \"{fname}\" yEnc (1/1)"
            return subject, sender, date, msgid, 180_000, 1400, None
        h = hashlib.md5(f"obf-{num}".encode()).hexdigest()[:24]
        return f"{h} yEnc (1/1)", sender, date, msgid, 96_000, 800, None

    # Generic fallback for other groups
    fname = f"item_{gshort}_{num:06d}.jpg"
    subject = f"Generic {gshort} \"{fname}\" yEnc (1/1)"
    return subject, sender, date, msgid, 64_000, 500, None


class NntpSession:
    def __init__(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter, provider: str, groups: dict[str, GroupSpec], assets: dict[str, bytes], fault: FaultState, require_auth: bool):
        self.reader = reader
        self.writer = writer
        self.provider = provider
        self.groups = groups
        self.assets = assets
        self.fault = fault
        self.require_auth = require_auth
        self.authenticated = not require_auth
        self.pending_user: str | None = None
        self.selected_group: str | None = None
        self.deflate_active = False
        self.compressor = zlib.compressobj(level=4, wbits=-zlib.MAX_WBITS)
        self.decompressor = zlib.decompressobj(wbits=-zlib.MAX_WBITS)
        self.plain_buf = bytearray()

    async def send(self, data: bytes) -> None:
        if self.deflate_active:
            out = self.compressor.compress(data) + self.compressor.flush(zlib.Z_SYNC_FLUSH)
            self.writer.write(out)
        else:
            self.writer.write(data)
        await self.writer.drain()

    async def read_line(self) -> str | None:
        while True:
            idx = self.plain_buf.find(b"\r\n")
            if idx != -1:
                line = bytes(self.plain_buf[:idx]).decode("utf-8", errors="replace")
                del self.plain_buf[: idx + 2]
                return line
            chunk = await self.reader.read(8192)
            if not chunk:
                return None
            if self.deflate_active:
                self.plain_buf.extend(self.decompressor.decompress(chunk))
            else:
                self.plain_buf.extend(chunk)

    def lookup_by_msgid(self, msgid: str) -> tuple[str, int] | None:
        # Format: <sim-{short}-{num}@audit.test.invalid>
        if not (msgid.startswith("<sim-") and msgid.endswith("@audit.test.invalid>")):
            return None
        core = msgid[len("<sim-") : -len("@audit.test.invalid>")]
        if "-" not in core:
            return None
        short, num_s = core.rsplit("-", 1)
        if not num_s.isdigit():
            return None
        num = int(num_s)
        gname = f"alt.binaries.test.{short}"
        if gname in self.groups and self.groups[gname].low <= num <= self.groups[gname].high:
            return gname, num
        return None

    async def handle(self) -> None:
        self.fault.connections_seen += 1
        self.fault.active_writers.add(self.writer)
        try:
            if self.fault.drop_all:
                return
            await self.send(f"200 {self.provider} audit-nntp-sim ready\r\n".encode("ascii"))
            while True:
                line = await self.read_line()
                if line is None:
                    break
                if self.fault.drop_all:
                    break
                line = line.strip()
                if not line:
                    continue
                self.fault.commands_seen += 1
                parts = line.split(" ", 1)
                cmd = parts[0].upper()
                arg = parts[1].strip() if len(parts) > 1 else ""

                if self.fault.latency_ms > 0:
                    await asyncio.sleep(self.fault.latency_ms / 1000.0)
                if self.fault.drop_on_command and cmd == self.fault.drop_on_command.upper():
                    return
                if self.fault.status_code is not None and cmd not in ("QUIT", "CAPABILITIES", "AUTHINFO", "MODE"):
                    await self.send(f"{self.fault.status_code} {self.fault.status_text}\r\n".encode("ascii"))
                    continue

                if cmd == "CAPABILITIES":
                    caps = ["VERSION 2", "READER", "OVER", "COMPRESS DEFLATE"]
                    if not self.authenticated:
                        caps.append("AUTHINFO USER")
                    body = b"101 Capability list:\r\n" + dot_stuff_multiline([c.encode("ascii") for c in caps])
                    await self.send(body)
                elif cmd == "MODE" and arg.upper() == "READER":
                    await self.send(b"200 Posting prohibited\r\n")
                elif cmd == "AUTHINFO":
                    sub = arg.split(" ", 1)
                    sc = sub[0].upper()
                    val = sub[1] if len(sub) > 1 else ""
                    if sc == "USER":
                        self.pending_user = val
                        await self.send(b"381 Password required\r\n")
                    elif sc == "PASS":
                        if self.pending_user == "audituser" and val == "auditpass":
                            self.authenticated = True
                            await self.send(b"281 Authentication accepted\r\n")
                        else:
                            await self.send(b"481 Authentication rejected\r\n")
                    else:
                        await self.send(b"501 Syntax error\r\n")
                elif cmd == "COMPRESS" and arg.upper() == "DEFLATE":
                    await self.send(b"206 Compression active\r\n")
                    self.deflate_active = True
                elif cmd == "QUIT":
                    await self.send(b"205 Closing connection\r\n")
                    break
                elif not self.authenticated:
                    await self.send(b"480 Authentication required\r\n")
                elif cmd == "GROUP":
                    spec = self.groups.get(arg)
                    if not spec:
                        await self.send(b"411 No such newsgroup\r\n")
                    else:
                        self.selected_group = arg
                        cnt = max(0, spec.high - spec.low + 1)
                        await self.send(f"211 {cnt} {spec.low} {spec.high} {arg}\r\n".encode("ascii"))
                elif cmd in ("OVER", "XOVER"):
                    if not self.selected_group:
                        await self.send(b"412 No newsgroup selected\r\n")
                        continue
                    if self.fault.over_latency_ms > 0:
                        await asyncio.sleep(self.fault.over_latency_ms / 1000.0)
                    spec = self.groups[self.selected_group]
                    if "-" in arg:
                        a, b = arg.split("-", 1)
                        lo = int(a) if a.strip().isdigit() else spec.low
                        hi = int(b) if b.strip().isdigit() else spec.high
                    elif arg.isdigit():
                        lo = hi = int(arg)
                    else:
                        lo, hi = spec.low, spec.high
                    lo = max(spec.low, lo)
                    hi = min(spec.high, hi)
                    if lo > hi:
                        await self.send(b"423 No articles in that range\r\n")
                        continue
                    # Cap single response burst size gently while streaming
                    await self.send(b"224 Overview information follows\r\n")
                    chunk_buf = bytearray()
                    sent = 0
                    for num in range(lo, hi + 1):
                        if self.fault.drop_all:
                            return
                        if self.provider == "sim-primary" and self.fault.missing_every_primary > 0 and (num % self.fault.missing_every_primary == 0):
                            continue
                        subj, sender, date, msgid, dec_bytes, lcnt, _ = deterministic_article(self.selected_group, num, self.assets)
                        line_b = f"{num}\t{subj}\t{sender}\t{date}\t{msgid}\t\t{dec_bytes}\t{lcnt}\r\n".encode("utf-8")
                        chunk_buf.extend(line_b)
                        sent += 1
                        if len(chunk_buf) >= 65536:
                            if self.fault.truncated_over:
                                await self.send(bytes(chunk_buf))
                                return
                            await self.send(bytes(chunk_buf))
                            chunk_buf.clear()
                    if chunk_buf:
                        await self.send(bytes(chunk_buf))
                    if self.fault.truncated_over:
                        return
                    await self.send(b".\r\n")
                    self.fault.over_rows_sent += sent
                elif cmd in ("BODY", "ARTICLE", "STAT"):
                    target: tuple[str, int] | None = None
                    if arg.startswith("<"):
                        target = self.lookup_by_msgid(arg)
                    elif arg.isdigit() and self.selected_group:
                        n = int(arg)
                        sp = self.groups[self.selected_group]
                        if sp.low <= n <= sp.high:
                            target = (self.selected_group, n)
                    if not target:
                        code = b"430 No such article\r\n" if arg.startswith("<") else b"423 No such article number\r\n"
                        await self.send(code)
                        continue
                    gname, num = target
                    if self.provider == "sim-primary" and self.fault.missing_every_primary > 0 and (num % self.fault.missing_every_primary == 0):
                        code = b"430 No such article\r\n" if arg.startswith("<") else b"423 No such article number\r\n"
                        await self.send(code)
                        continue
                    subj, sender, date, msgid, dec_bytes, _, body_lines = deterministic_article(gname, num, self.assets)
                    if body_lines is None:
                        # Deterministic small fallback body for crawltarget articles
                        sample = hashlib.sha256(f"{gname}:{num}".encode()).digest() * 256
                        body_lines = yenc_encode_bytes(sample, f"part_{num}.bin")
                    if cmd == "STAT":
                        await self.send(f"223 {num} {msgid}\r\n".encode("ascii"))
                    elif cmd == "BODY":
                        payload = dot_stuff_multiline(body_lines)
                        hdr = f"222 {num} {msgid}\r\n".encode("ascii")
                        if self.fault.drop_body_after_bytes > 0:
                            await self.send(hdr + payload[: self.fault.drop_body_after_bytes])
                            return
                        await self.send(hdr + payload)
                        self.fault.body_bytes_sent += len(payload)
                    else:
                        hdrs = [
                            f"From: {sender}".encode("utf-8"),
                            f"Subject: {subj}".encode("utf-8"),
                            f"Date: {date}".encode("ascii"),
                            f"Message-ID: {msgid}".encode("ascii"),
                            b"",
                        ]
                        payload = dot_stuff_multiline(hdrs + body_lines)
                        await self.send(f"220 {num} {msgid}\r\n".encode("ascii") + payload)
                        self.fault.body_bytes_sent += len(payload)
                elif cmd == "LIST":
                    if arg.upper().startswith("ACTIVE") or arg == "":
                        await self.send(b"215 list of newsgroups follows\r\n")
                        lines = [f"{g.name} {g.high} {g.low} n".encode("ascii") for g in self.groups.values()]
                        await self.send(dot_stuff_multiline(lines))
                    else:
                        await self.send(b"503 Not implemented\r\n")
                else:
                    await self.send(b"500 Unknown command\r\n")
        except (ConnectionResetError, BrokenPipeError, asyncio.IncompleteReadError, ssl.SSLError, OSError):
            pass
        finally:
            self.fault.active_writers.discard(self.writer)
            try:
                self.writer.close()
                await self.writer.wait_closed()
            except Exception:
                pass


async def run_control_server(host: str, port: int, faults: dict[str, FaultState], ready_info: dict[str, Any]) -> asyncio.AbstractServer:
    async def handle_ctrl(reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            raw = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), timeout=5)
            head = raw.decode("utf-8", errors="replace")
            first_line = head.split("\r\n", 1)[0]
            method, path, _ = first_line.split(" ", 2)
            content_len = 0
            for ln in head.split("\r\n")[1:]:
                if ln.lower().startswith("content-length:"):
                    content_len = int(ln.split(":", 1)[1].strip())
            body = await reader.readexactly(content_len) if content_len > 0 else b""

            resp_obj: dict[str, Any]
            if method == "GET" and path == "/status":
                resp_obj = {**ready_info, "providers": {k: v.to_dict() for k, v in faults.items()}}
            elif method == "POST" and path == "/fault":
                req = json.loads(body.decode("utf-8")) if body else {}
                targets = [req["provider"]] if req.get("provider") in faults else list(faults.keys())
                for name in targets:
                    st = faults[name]
                    for field_name in (
                        "drop_all", "drop_on_command", "latency_ms", "over_latency_ms",
                        "status_code", "status_text", "missing_every_primary",
                        "drop_body_after_bytes", "truncated_over",
                    ):
                        if field_name in req:
                            setattr(st, field_name, req[field_name])
                    if req.get("drop_now"):
                        for w in list(st.active_writers):
                            try:
                                w.close()
                            except Exception:
                                pass
                resp_obj = {"ok": True, "providers": {k: v.to_dict() for k, v in faults.items()}}
            elif method == "POST" and path == "/reset":
                for name, st in faults.items():
                    st.drop_all = False
                    st.drop_on_command = None
                    st.latency_ms = 0
                    st.over_latency_ms = 0
                    st.status_code = None
                    st.missing_every_primary = 0
                    st.drop_body_after_bytes = 0
                    st.truncated_over = False
                resp_obj = {"ok": True}
            else:
                resp_obj = {"error": "not found"}

            payload = json.dumps(resp_obj).encode("utf-8")
            writer.write(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n"
                + f"Content-Length: {len(payload)}\r\nConnection: close\r\n\r\n".encode("ascii")
                + payload
            )
            await writer.drain()
        except Exception:
            pass
        finally:
            try:
                writer.close()
                await writer.wait_closed()
            except Exception:
                pass

    return await asyncio.start_server(handle_ctrl, host, port)


async def amain(args: argparse.Namespace) -> int:
    work_dir = Path(args.dir)
    work_dir.mkdir(parents=True, exist_ok=True)
    ca_pem, srv_cert, srv_key = generate_ca_and_cert(work_dir / "certs")
    assets = generate_media_assets(work_dir / "media", args.ffmpeg or None)
    groups = make_group_specs(args.crawl_articles)

    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(certfile=str(srv_cert), keyfile=str(srv_key))

    faults = {
        "sim-primary": FaultState(),
        "sim-fill": FaultState(),
    }

    servers = []
    ports: dict[str, int] = {}
    for pname, req_port in [("sim-primary", args.primary_port), ("sim-fill", args.fill_port)]:
        async def client_cb(r: asyncio.StreamReader, w: asyncio.StreamWriter, pn: str = pname) -> None:
            sess = NntpSession(r, w, pn, groups, assets, faults[pn], require_auth=True)
            await sess.handle()

        srv = await asyncio.start_server(client_cb, "127.0.0.1", req_port, ssl=ctx)
        ports[pname] = srv.sockets[0].getsockname()[1]
        servers.append(srv)

    ready_info = {
        "primary_port": ports["sim-primary"],
        "fill_port": ports["sim-fill"],
        "ca_pem": str(ca_pem),
        "media_dir": str(work_dir / "media"),
        "crawl_articles": args.crawl_articles,
        "username": "audituser",
        "password": "auditpass",
    }
    ctrl = await run_control_server("127.0.0.1", args.control_port, faults, ready_info)
    ctrl_port = ctrl.sockets[0].getsockname()[1]
    ready_info["control_port"] = ctrl_port

    if args.ready_file:
        rf = Path(args.ready_file)
        rf.parent.mkdir(parents=True, exist_ok=True)
        rf.write_text(json.dumps(ready_info, indent=2) + "\n", encoding="utf-8")

    print(json.dumps({"event": "nntp_sim_ready", **ready_info}), flush=True)
    try:
        await asyncio.gather(*(s.serve_forever() for s in servers), ctrl.serve_forever())
    except (asyncio.CancelledError, KeyboardInterrupt):
        pass
    return 0


def main() -> int:
    p = argparse.ArgumentParser(description="Dual-provider TLS NNTP simulator")
    p.add_argument("--dir", required=True)
    p.add_argument("--primary-port", type=int, default=0)
    p.add_argument("--fill-port", type=int, default=0)
    p.add_argument("--control-port", type=int, default=0)
    p.add_argument("--crawl-articles", type=int, default=250_000)
    p.add_argument("--ffmpeg", default="")
    p.add_argument("--ready-file", default="")
    args = p.parse_args()
    try:
        return asyncio.run(amain(args))
    except KeyboardInterrupt:
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
