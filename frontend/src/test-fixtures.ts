import type { FileRowDto, PlaybackPlanDto, PlaybackSettingsDto, WorkScheduleResponse } from "./contracts";

export const workSchedule: WorkScheduleResponse = {
  schedule: {
    quiet_hours: { enabled: false, start_minute: 1320, end_minute: 420, timezone: "UTC", hold_queue: false },
    pause_all_until_utc: null, optional: null, providers: {}, groups: {}, fixed_connections: false,
  },
  scan_hold: null,
  groups: [{ group_id: "7", group_name: "alt.photos", cadence: null }],
  connections: [{ endpoint_id: "5", load: { active: 1, waiting: 0, active_limit: 4, hard_cap: 20 } }],
  prefetch: { hold: null, ready_files: 0, ready_bytes: 0, used: 3, unused: 1 },
  now_utc: 1_700_000_000,
};

export const playbackSettings: PlaybackSettingsDto = {
  policy: { remux: true, transcode: false }, engine_available: true, engine_detail: "FFmpeg 6.1",
};

export const playbackPlan: PlaybackPlanDto = {
  status: "ready", mode: "remux", reason: null, duration_ms: 60_000, container: "matroska,webm",
  video_codec: "h264", audio_codec: "aac", width: 640, height: 480, transcode_available: false, transcode_enabled: false,
};

export const videoFile = {
  file_id: "9", content_type: "videos", display_filename: "holiday.mkv", extension: "mkv",
  known_bytes: 1024, completeness: "complete", availability: "available",
} as FileRowDto;
