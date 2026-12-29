import type { AboutDto, BackupKindStatusDto, BackupsResponse, CompactResponse, FileRowDto, PlaybackPlanDto, PlaybackSettingsDto, SubtitleListDto, ThumbnailSettingsDto, UsenetQolSettings, WorkScheduleResponse } from "./contracts";

export const usenetSettings: UsenetQolSettings = {
  propagation_delay: { enabled: false, min_post_age_minutes: 15, retry_window_minutes: 60, retry_delay_minutes: 10 },
  provider_routing: { priority_tiers_enabled: true, retention_skip_enabled: true, overrides: {} },
  disk_and_io: { custom_free_space_enabled: false, min_free_download_mib: 2048, min_free_crawl_mib: 5120, background_io_priority_enabled: true },
  archive_trap_warnings: { enabled: true, dangerous_extensions: ["exe", "scr"] },
  par2_deobfuscation: { enabled: true },
  volume_gap_detection: { enabled: true },
  clutter_hygiene: { enabled: false, hide_tiny_files: false, tiny_file_max_bytes: 51200, hide_companion_junk: false,
    companion_extensions: ["nfo", "sfv"], hide_crosspost_floods: false, max_crosspost_groups: 5 },
};

export const workSchedule: WorkScheduleResponse = {
  schedule: {
    quiet_hours: { enabled: false, start_minute: 1320, end_minute: 420, timezone: "UTC", hold_queue: false },
    pause_all_until_utc: null, optional: null, providers: {}, groups: {}, fixed_connections: false,
    headers_per_refresh: 500_000, read_older: true, groups_at_once: 3,
  },
  scan_hold: null, older_hold: null,
  auto_refresh: true, crawl_order: [],
  groups: [{ group_id: "7", group_name: "alt.photos", started: false, keep_days: null,
    settings: { auto_refresh: null, headers_per_refresh: null, read_older: null, providers: null },
    effective: { auto_refresh: true, headers_per_refresh: 500_000, read_older: true },
    sources: [{ endpoint_id: "5", cadence: null, read_back: null, reading_older: false, epoch_id: null, oldest_post_utc: null, used: true }] }],
  connections: [{ endpoint_id: "5", load: { active: 1, waiting: 0, active_limit: 4, hard_cap: 20 } }],
  prefetch: { hold: null, ready_files: 0, ready_bytes: 0, used: 3, unused: 1 },
  now_utc: 1_700_000_000,
};

const project = "https://example.test/project";
export const about: AboutDto = {
  version: "1.2.3", build: { commit: "77ffd84".padEnd(40, "0"), committed_at: "2026-12-25T10:49:03+00:00" }, system: "windows x86_64",
  links: { source: project, changes: project + "/changes", guide: project + "/guide", issues: project + "/issues", license: project + "/license", support: "https://example.test/tips" },
};

export const thumbnailSettings: ThumbnailSettingsDto = {
  policy: { remote_stills: true }, engine_available: true, max_fetch_bytes: 8_000_000,
};
export const playbackSettings: PlaybackSettingsDto = {
  policy: { remux: true, transcode: false }, engine_available: true, engine_detail: "FFmpeg 6.1",
};

export const playbackPlan: PlaybackPlanDto = {
  status: "ready", mode: "remux", reason: null, duration_ms: 60_000, container: "matroska,webm",
  video_codec: "h264", audio_codec: "aac", width: 640, height: 480, transcode_available: false, transcode_enabled: false,
  original_plays: true, sizes: ["480p", "360p"], converted_to: null,
};
export const noSubtitles: SubtitleListDto = { inside: "ready", local: true, tracks: [] };

export const videoFile = {
  file_id: "9", content_type: "videos", display_filename: "holiday.mkv", extension: "mkv",
  known_bytes: 1024, completeness: "complete", availability: "available",
} as FileRowDto;

const quiet: BackupKindStatusDto = { last_auto_utc: null, problem: null, problem_at_utc: null };
export const noBackups: BackupsResponse = {
  receipts: [], policy: { keep_settings: 7, keep_full: 2 }, status: { settings: quiet, full: quiet },
  full_backup_bytes: 38_000_000_000, running: null,
};

export const nothingToCompact: CompactResponse = {
  plan: {
    catalog_bytes: 38_000_000_000, reclaimable_bytes: 200_000_000, after_bytes: 37_800_000_000, needed_bytes: 40_000_000_000,
    free_bytes: 90_000_000_000, estimated_seconds: 900, refusal: "little_to_gain",
  },
  running: null, last: null,
};
