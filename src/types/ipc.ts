export type EventType = 'knockout' | 'kill' | 'knocked' | 'death' | 'manual';

export type EventFilter = 'all' | EventType;

export type NavTab = 'library' | 'montage' | 'folders';

export interface EventWindow {
  enabled: boolean;
  pre_sec: number;
  post_sec: number;
}

export interface EventWindowsConfig {
  knockout: EventWindow;
  kill: EventWindow;
  knocked: EventWindow;
  death: EventWindow;
  manual: EventWindow;
}

export type WatermarkMode = 'text' | 'image';

export type WatermarkPosition =
  | 'top_left'
  | 'top_right'
  | 'bottom_left'
  | 'bottom_right';

export interface WatermarkConfig {
  enabled: boolean;
  mode: WatermarkMode;
  text: string;
  font_size: number;
  color: string;
  font_path: string | null;
  image_path: string | null;
  scale_percent: number;
  position: WatermarkPosition;
  margin_x: number;
  margin_y: number;
  opacity: number;
}

export type CaptureMode = 'game' | 'display';

export type RecordResolution = 'native_cap_1080p' | 'native';

export interface AppConfig {
  schema_version: number;
  cache_dir: string;
  clips_dir: string;
  export_dir: string;
  pubg_demos_dir: string | null;
  player_nickname_override: string | null;
  obs_ws_port: number;
  obs_ws_password: string;
  capture_mode: CaptureMode;
  record_resolution: RecordResolution;
  record_fps: number;
  max_cache_segment_min: number;
  auto_record_on_pubg: boolean;
  record_mic: boolean;
  delete_cache_after_rough_cut: boolean;
  delete_zero_event_cache: boolean;
  manual_hotkey: string;
  merge_gap_sec: number;
  default_export_pre_sec: number;
  default_export_post_sec: number;
  event_windows: EventWindowsConfig;
  watermark: WatermarkConfig;
}

export interface ResolvedPaths {
  app_root: string;
  cache_dir: string;
  clips_dir: string;
  export_dir: string;
  demos_dir: string | null;
  watermark_image: string | null;
}

export interface LoadedConfig {
  config: AppConfig;
  paths: ResolvedPaths;
  warnings: string[];
}

export interface ClipEvent {
  id: string;
  event_type: EventType;
  match_time_sec: number;
  offset_in_clip_sec: number;
  actor: string;
  target: string;
  self_inflicted: boolean;
}

export interface MatchClip {
  id: string;
  file: string;
  match_start_sec: number;
  match_end_sec: number;
  duration_sec: number;
  trim_start_sec: number;
  trim_end_sec: number;
  selected: boolean;
  favorite: boolean;
  events: ClipEvent[];
}

export interface MatchManifest {
  schema_version: number;
  match_id: string;
  folder_name: string;
  started_at_ms: number;
  map_raw: string;
  map_name: string;
  mode: string;
  player_name: string;
  kills: number;
  rank: number | null;
  match_duration_sec: number;
  clips: MatchClip[];
}

export interface MontageItem {
  id: string;
  match_folder: string;
  clip_id: string;
  trim_start_sec: number;
  trim_end_sec: number;
}

export interface MontageDraft {
  schema_version: number;
  items: MontageItem[];
}

export interface ExportedVideoInfo {
  file_name: string;
  full_path: string;
  size_bytes: number;
  modified_ms: number;
}

export interface StorageStats {
  cache_bytes: number;
  clips_bytes: number;
  exports_bytes: number;
}

export type ObsConnectionState =
  | { state: 'disconnected' }
  | { state: 'connecting' }
  | { state: 'idle' }
  | { state: 'recording'; started_at_utc_ms: number };

export interface BootstrapState {
  app_display_version: string;
  app_semver: string;
  config: AppConfig;
  paths: ResolvedPaths;
  warnings: string[];
  matches: MatchManifest[];
  montage_draft: MontageDraft;
  storage_stats: StorageStats;
  obs_state: ObsConnectionState;
}

export interface ExportSegmentInput {
  match_folder: string;
  clip_id: string;
  trim_start_sec: number;
  trim_end_sec: number;
}

export interface ExportRequest {
  label: string;
  segments: ExportSegmentInput[];
}

export interface ExportStarted {
  job_id: string;
  output_path: string;
}

export interface ExportProgressEvent {
  job_id: string;
  percent: number;
  out_time_sec: number;
  total_sec: number;
}

export interface ExportFinishedEvent {
  job_id: string;
  output_path: string | null;
  success: boolean;
  cancelled: boolean;
  error: string | null;
}

export interface ExportJobState {
  job_id: string;
  output_path: string;
  label: string;
  percent: number;
  out_time_sec: number;
  total_sec: number;
  status: 'running' | 'completed' | 'cancelled' | 'error';
  error: string | null;
}

export interface ToastItem {
  id: string;
  level: 'info' | 'warning' | 'error' | 'success';
  message: string;
}

export interface ManualMarkEvent {
  timestamp_ms: number;
}

export type OpenFolderKind = 'clips' | 'exports' | 'cache' | 'reveal_file';

export interface UpdateClipArgs {
  matchFolder: string;
  clipId: string;
  trimStartSec?: number;
  trimEndSec?: number;
  selected?: boolean;
  favorite?: boolean;
}
