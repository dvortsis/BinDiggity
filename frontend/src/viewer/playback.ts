import type { PictureChoice, PictureSize } from "../contracts";

/** Buffer control (MRC-021). Starting points in seconds of playable media; both are tuning candidates. */
export const BUFFER_TARGET_SECS = 8;
export const BUFFER_HIGH_SECS = 20;
/** A hold never outlives this, so an unknown or stuck rate cannot stop playback for good. */
export const MAX_HOLD_MS = 15_000;
/** A hold and the playback that it buys take about 40 s at two thirds of the needed rate, so a minute sees only one stall. */
const STALL_WINDOW_MS = 180_000;
const STALLS_BEFORE_NOTICE = 3;
/** Fewer are enough when the last hold filled more slowly than the video plays. */
const SLOW_STALLS_BEFORE_NOTICE = 2;

export type PlaybackStatus = "preparing" | "partial" | "buffering" | "playing" | "paused" | "seeking" |
  "unsupported" | "unavailable" | "blocked" | "failed";
export const STATUS_LABELS: Record<PlaybackStatus, string> = {
  preparing: "Preparing", partial: "Partial preview", buffering: "Buffering", playing: "Playing", paused: "Paused",
  seeking: "Seeking", unsupported: "Not supported", unavailable: "Unavailable", blocked: "Blocked", failed: "Failed",
};

/** Seconds playable from `time` without a gap. */
export function bufferedAhead(ranges: Pick<TimeRanges, "length" | "start" | "end">, time: number): number {
  for (let i = 0; i < ranges.length; i++) {
    // Browsers report a range that starts a frame late, so allow a small lead-in.
    if (ranges.start(i) <= time + 0.25 && ranges.end(i) > time) return ranges.end(i) - time;
  }
  return 0;
}

/**
 * Seconds to have ready before playback resumes after a stall. `fillRate` is media seconds gained per second of
 * waiting; null means not measured yet. A source slower than playback needs a longer lead, up to the high mark.
 */
export function resumeTarget(fillRate: number | null, remaining: number): number {
  const lead = fillRate !== null && fillRate > 0 && fillRate < 1
    ? Math.max(BUFFER_TARGET_SECS, (1 - fillRate) * remaining) : BUFFER_TARGET_SECS;
  return Math.max(0, Math.min(lead, BUFFER_HIGH_SECS, remaining));
}

/** Reports when stalls are frequent enough that waiting is not going to fix playback. */
export class StallTracker {
  private times: number[] = [];
  record(nowMs: number, slowFill = false): boolean {
    this.times = this.times.filter(at => nowMs - at < STALL_WINDOW_MS);
    this.times.push(nowMs);
    return this.times.length >= (slowFill ? SLOW_STALLS_BEFORE_NOTICE : STALLS_BEFORE_NOTICE);
  }
  reset() { this.times = []; }
}

/** Containers that browsers generally open directly. Anything else asks the server for a plan first. */
const DIRECT_EXTENSIONS = new Set(["mp4", "m4v", "mov", "webm", "ogv", "ogg"]);
export function prefersDirect(extension: string | null) {
  return extension === null || DIRECT_EXTENSIONS.has(extension.toLowerCase().replace(/^\./, ""));
}

const CODEC_PROBES: Record<string, string> = {
  h264: 'video/mp4; codecs="avc1.42E01E"', hevc: 'video/mp4; codecs="hvc1.1.6.L93.B0"', av1: 'video/mp4; codecs="av01.0.05M.08"',
  vp8: 'video/webm; codecs="vp8"', vp9: 'video/webm; codecs="vp9"',
  aac: 'audio/mp4; codecs="mp4a.40.2"', mp3: "audio/mpeg", opus: 'audio/webm; codecs="opus"', vorbis: 'audio/webm; codecs="vorbis"',
  flac: 'audio/mp4; codecs="flac"', ac3: 'audio/mp4; codecs="ac-3"', eac3: 'audio/mp4; codecs="ec-3"',
};
/** Hints only: the server plans from them, and an actual playback error still changes the plan. */
export function supportedCodecs(): string[] {
  const probe = document.createElement("video");
  return Object.entries(CODEC_PROBES).filter(([, type]) => probe.canPlayType?.(type)).map(([codec]) => codec);
}

export function formatTime(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds)) return "–:––";
  const whole = Math.max(0, Math.floor(seconds));
  const pad = (n: number) => String(n).padStart(2, "0");
  const hours = Math.floor(whole / 3600);
  return (hours ? `${hours}:${pad(Math.floor(whole / 60) % 60)}` : String(Math.floor(whole / 60))) + ":" + pad(whole % 60);
}

const PICTURE_KEY = "bindiggity.picture";
/** The picture chosen in this browser session. A separate viewer window starts with a copy of it. */
export function savedPicture(): PictureChoice {
  try {
    const saved = sessionStorage.getItem(PICTURE_KEY);
    return saved === "original" || saved === "720p" || saved === "480p" || saved === "360p" ? saved : "auto";
  } catch { return "auto"; }
}
export function savePicture(choice: PictureChoice) {
  try { sessionStorage.setItem(PICTURE_KEY, choice); } catch { /* Storage may be disabled. */ }
}
/** The next conversion size below the one that plays. `sizes` runs from large to small, and null plays the original. */
export function smallerSize(sizes: readonly PictureSize[], playing: PictureSize | null): PictureSize | null {
  return sizes[playing === null ? 0 : sizes.indexOf(playing) + 1] ?? null;
}
