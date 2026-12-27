import type { AttributeKey, ContentType, MediaAttribute, MediaFactsDto, MediaGroupKey } from "../contracts";

/** Every value here was read from file contents. Nothing is guessed from a filename. */
export const MEDIA_LABELS: Record<MediaAttribute, string> = {
  width: "Width", height: "Height", pixel_count: "Resolution", duration_ms: "Duration", aspect_ratio_milli: "Aspect ratio",
  video_codec: "Video codec", audio_codec: "Audio codec", frame_rate_milli: "Frame rate", bit_rate: "Bit rate",
  audio_sample_rate: "Audio sample rate", audio_channels: "Audio channels",
};
export const MEDIA_GROUP_LABELS: Record<MediaGroupKey, string> = {
  resolution_bucket: "Resolution", duration_bucket: "Duration", aspect_ratio: "Aspect ratio", video_codec: "Video codec",
  audio_codec: "Audio codec", frame_rate: "Frame rate", audio_sample_rate: "Audio sample rate", audio_channels: "Audio channels",
};
export const VIDEO_CODECS = ["h264", "hevc", "av1", "vp9", "vp8", "mpeg4", "mjpeg"];
export const AUDIO_CODECS = ["aac", "ac3", "eac3", "dts", "mp3", "opus", "flac", "alac", "pcm"];

export const isMediaAttribute = (field: string): field is MediaAttribute => Object.hasOwn(MEDIA_LABELS, field);

const PHOTO_FIELDS: MediaAttribute[] = ["pixel_count", "width", "height", "aspect_ratio_milli"];
/** The attributes that can have a value for a content type. Mirrors the engine's own rule. */
export function mediaFieldsFor(type: ContentType): MediaAttribute[] {
  if (type === "archives" || type === "nzb") return [];
  return type === "photos" ? PHOTO_FIELDS : Object.keys(MEDIA_LABELS) as MediaAttribute[];
}

export function mediaGroupsFor(type: ContentType): MediaGroupKey[] {
  if (type === "archives" || type === "nzb") return [];
  return type === "photos" ? ["resolution_bucket", "aspect_ratio"] : Object.keys(MEDIA_GROUP_LABELS) as MediaGroupKey[];
}

export function formatDuration(ms: number): string {
  const seconds = Math.round(ms / 1000);
  const parts = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60];
  const shown = parts[0] ? parts : parts.slice(1);
  return shown.map((n, i) => i ? String(n).padStart(2, "0") : n).join(":");
}

const trimmed = (n: number, digits: number) => String(Number(n.toFixed(digits)));
export function formatMediaValue(field: AttributeKey | MediaGroupKey, value: number | string): string {
  const n = Number(value);
  if (value === "" || !Number.isFinite(n)) return String(value);
  switch (field) {
    case "width": case "height": return n.toLocaleString() + " px";
    case "pixel_count": return trimmed(n / 1e6, 2) + " MP";
    case "duration_ms": return formatDuration(n);
    case "aspect_ratio_milli": case "aspect_ratio": return trimmed(n / 1000, 2) + ":1";
    case "frame_rate_milli": case "frame_rate": return trimmed(n / 1000, 3) + " fps";
    case "bit_rate": return trimmed(n / 1e6, 2) + " Mbit/s";
    case "audio_sample_rate": return trimmed(n / 1000, 1) + " kHz";
    case "audio_channels": return n === 1 ? "Mono" : n === 2 ? "Stereo" : n + " channels";
    default: return String(value);
  }
}

/** Label and value pairs for one file. Fields without a value say so instead of being left out. */
export function mediaFactRows(facts: MediaFactsDto, type: ContentType): [string, string][] {
  const value = (field: MediaAttribute, raw: number | string | null): [string, string] =>
    [MEDIA_LABELS[field], raw === null ? "Not stated by the file" : formatMediaValue(field, raw)];
  const { width, height } = facts;
  const rows: [string, string][] = [["Container", facts.container?.toUpperCase() ?? "Unknown"],
    ["Resolution", width && height ? `${width.toLocaleString()} × ${height.toLocaleString()} px` : "Not stated by the file"]];
  if (width && height) rows.push(value("aspect_ratio_milli", Math.round(width * 1000 / height)));
  if (type === "photos") return rows;
  return [...rows, facts.duration_conflict ? ["Duration", "Conflict: the file states two different durations"] : value("duration_ms", facts.duration_ms),
    value("video_codec", facts.video_codec), value("frame_rate_milli", facts.frame_rate_milli), value("bit_rate", facts.bit_rate),
    value("audio_codec", facts.audio_codec), value("audio_sample_rate", facts.audio_sample_rate), value("audio_channels", facts.audio_channels)];
}
