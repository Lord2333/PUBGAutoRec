import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { openUrl } from '@tauri-apps/plugin-opener';
import type {
  AppConfig,
  BootstrapState,
  CloseConfirmNeededEvent,
  DiagnosticExportResult,
  DiagnosticSummaryPreview,
  ExportedVideoInfo,
  ExportFinishedEvent,
  ExportMetaRecord,
  ExportProgressEvent,
  ExportRequest,
  ExportStarted,
  GpuDiagnostics,
  LoadedConfig,
  ManualMarkEvent,
  MatchManifest,
  MontageDraft,
  ObsAudioDevices,
  ObsConnectionState,
  OpenFolderKind,
  PluginAuthResult,
  PluginDiscoveryResult,
  PluginQrEvent,
  PubgReplayCheckResult,
  PubgStatusEvent,
  RoughCutJobRecord,
  StorageStats,
  UpdateCheckResult,
  UpdateClipArgs,
  UpdateProgressEvent,
  UploadFinishedEvent,
  UploadProgressEvent,
  UploadRequest,
  UploadStarted,
} from '@/types/ipc';

export interface SubscribeEventHandlers {
  onObsStatus?: (state: ObsConnectionState) => void;
  onPubgStatus?: (event: PubgStatusEvent) => void;
  onMatchProcessed?: (manifest: MatchManifest) => void;
  onManualMark?: (event: ManualMarkEvent) => void;
  onRoughCutStatus?: (job: RoughCutJobRecord) => void;
  onExportProgress?: (progress: ExportProgressEvent) => void;
  onExportFinished?: (finished: ExportFinishedEvent) => void;
  onWarning?: (message: string) => void;
  onUploadProgress?: (progress: UploadProgressEvent) => void;
  onUploadFinished?: (finished: UploadFinishedEvent) => void;
  onPluginQr?: (event: PluginQrEvent) => void;
  onCloseConfirmNeeded?: (event: CloseConfirmNeededEvent) => void;
  onUpdateAvailable?: (result: UpdateCheckResult) => void;
  onUpdateProgress?: (progress: UpdateProgressEvent) => void;
  onPubgReplayAlert?: (result: PubgReplayCheckResult) => void;
  onGpuDiagnosticsUpdated?: (diag: GpuDiagnostics) => void;
}

export const DEFAULT_APP_CONFIG: AppConfig = {
  schema_version: 1,
  cache_dir: './cache',
  clips_dir: './clips',
  export_dir: './exports',
  pubg_demos_dir: null,
  player_nickname_override: null,
  obs_ws_port: 44551,
  obs_ws_password: '',
  capture_mode: 'game',
  record_resolution: 'native_cap_1080p',
  record_fps: 60,
  max_cache_segment_min: 45,
  auto_record_on_pubg: true,
  record_mic: true,
  delete_cache_after_rough_cut: true,
  delete_zero_event_cache: true,
  manual_hotkey: 'F8',
  merge_gap_sec: 25,
  default_export_pre_sec: 15,
  default_export_post_sec: 5,
  close_to_tray: true,
  auto_enable_pubg_replay: true,
  desktop_audio_device_id: 'default',
  mic_audio_device_id: 'default',
  capture_pubg_audio_track: false,
  default_export_audio_mode: 'all',
  event_windows: {
    knockout: { enabled: true, pre_sec: 30, post_sec: 10 },
    kill: { enabled: true, pre_sec: 30, post_sec: 10 },
    knocked: { enabled: true, pre_sec: 30, post_sec: 10 },
    death: { enabled: true, pre_sec: 30, post_sec: 10 },
    manual: { enabled: true, pre_sec: 25, post_sec: 5 },
  },
  watermark: {
    enabled: false,
    mode: 'text',
    text: 'PUBGAutoRec',
    font_size: 28,
    color: '#FFFFFF',
    font_path: null,
    image_path: null,
    scale_percent: 12,
    position: 'bottom_right',
    margin_x: 24,
    margin_y: 24,
    opacity: 0.75,
  },
  plugins: {
    ephemeral_auth_on_exit: false,
    last_plugin_id: null,
  },
  updater: {
    auto_check_on_startup: true,
    include_prerelease: true,
    source: 'github',
    mirror_preset: 'gh_proxy',
    custom_mirror_url: '',
  },
};

export function isTauriRuntime(): boolean {
  return (
    typeof window !== 'undefined' &&
    ('__TAURI_INTERNALS__' in window || '__TAURI__' in window)
  );
}

export function joinPath(...parts: string[]): string {
  const nonEmpty = parts.filter((part) => part.length > 0);
  if (nonEmpty.length === 0) {
    return '';
  }

  const first = nonEmpty[0];
  const usesBackslash = first.includes('\\') && !first.includes('/');
  const sep = usesBackslash ? '\\' : '/';

  const normalized = nonEmpty.map((raw, index) => {
    const unified = raw.replace(/[\\/]+/g, sep);
    if (index === 0) {
      // Preserve root slash ("/"), Windows drive root ("C:\"), or UNC prefix ("\\server\share")
      if (unified === sep || /^[A-Za-z]:\\$/.test(unified)) {
        return unified;
      }
      return unified.replace(/[\\/]+$/, '');
    }
    return unified.replace(/^[\\/]+/, '').replace(/[\\/]+$/, '');
  });

  return normalized.reduce((acc, segment, index) => {
    if (index === 0) return segment;
    if (!segment) return acc;
    if (acc.endsWith(sep)) {
      return `${acc}${segment}`;
    }
    return `${acc}${sep}${segment}`;
  }, '');
}

export function toAssetUrl(filePath: string): string {
  if (!filePath) {
    return '';
  }
  if (/^(https?:|asset:|data:|blob:)/i.test(filePath)) {
    return filePath;
  }
  if (isTauriRuntime()) {
    try {
      return convertFileSrc(filePath);
    } catch {
      return filePath;
    }
  }
  return filePath;
}

export function extractFileName(filePath: string): string {
  const trimmed = filePath.trim();
  if (!trimmed) {
    return '';
  }
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] ?? trimmed;
}

function stripFileExtension(fileName: string): string {
  const dotIdx = fileName.lastIndexOf('.');
  if (dotIdx > 0) {
    return fileName.slice(0, dotIdx);
  }
  return fileName;
}

function formatDateYmd(timestampMs?: number | null): string {
  const date =
    typeof timestampMs === 'number' && Number.isFinite(timestampMs) && timestampMs > 0
      ? new Date(timestampMs)
      : new Date();
  if (Number.isNaN(date.getTime())) {
    return '';
  }
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
}

export function renderUploadTemplate(
  template: string,
  meta: ExportMetaRecord | null,
  fileName: string,
): string {
  if (!template) {
    return '';
  }

  const baseName = extractFileName(fileName || meta?.file_name || '');
  const stem = stripFileExtension(baseName);
  const dateStr = formatDateYmd(meta?.created_at_ms);

  const mapVal = meta?.map_name?.trim() || meta?.label?.trim() || '';
  const killsVal =
    typeof meta?.kills === 'number' && Number.isFinite(meta.kills)
      ? String(meta.kills)
      : '';
  const rankVal =
    typeof meta?.rank === 'number' && Number.isFinite(meta.rank)
      ? String(meta.rank)
      : '';
  const titleVal = meta?.label?.trim() || stem;

  let rendered = template;
  let hadMissingField = false;

  if (mapVal) {
    rendered = rendered.replace(/\{\{\s*map\s*\}\}/gi, () => mapVal);
  } else {
    if (/\{\{\s*map\s*\}\}/i.test(rendered)) {
      hadMissingField = true;
    }
    rendered = rendered.replace(/\{\{\s*map\s*\}\}/gi, '');
  }

  if (killsVal !== '') {
    rendered = rendered.replace(/\{\{\s*kills\s*\}\}/gi, () => killsVal);
  } else {
    if (/\{\{\s*kills\s*\}\}/i.test(rendered)) {
      hadMissingField = true;
    }
    rendered = rendered.replace(/\{\{\s*kills\s*\}\}杀/gi, '');
    rendered = rendered.replace(/\{\{\s*kills\s*\}\}/gi, '');
  }

  if (rankVal !== '') {
    rendered = rendered.replace(/\{\{\s*rank\s*\}\}/gi, () => rankVal);
  } else {
    if (/\{\{\s*rank\s*\}\}/i.test(rendered)) {
      hadMissingField = true;
    }
    rendered = rendered.replace(/#\{\{\s*rank\s*\}\}/gi, '');
    rendered = rendered.replace(/\{\{\s*rank\s*\}\}/gi, '');
  }

  rendered = rendered
    .replace(/\{\{\s*date\s*\}\}/gi, () => dateStr)
    .replace(/\{\{\s*filename\s*\}\}/gi, () => baseName)
    .replace(/\{\{\s*title\s*\}\}/gi, () => titleVal);

  if (/\{\{[^}]*\}\}/.test(rendered)) {
    hadMissingField = true;
    rendered = rendered.replace(/\{\{[^}]*\}\}/g, '');
  }

  // Collapse runs of spaces/tabs while preserving intentional newlines
  rendered = rendered
    .replace(/[ \t]{2,}/g, ' ')
    .replace(/[ \t]+\n/g, '\n')
    .replace(/\n[ \t]+/g, '\n')
    .trim();

  if (hadMissingField) {
    const separators = ['- ', ' -', '| ', ' |', '/ ', ' /'];
    let changed = true;
    while (changed) {
      changed = false;
      for (const sep of separators) {
        if (rendered.startsWith(sep)) {
          rendered = rendered.slice(sep.length).trim();
          changed = true;
        }
        if (rendered.endsWith(sep)) {
          rendered = rendered.slice(0, rendered.length - sep.length).trim();
          changed = true;
        }
      }
    }
    if (rendered === '-' || rendered === '|' || rendered === '/') {
      rendered = '';
    }
  }

  if (!rendered && template.trim().length > 0) {
    return stem || baseName;
  }
  return rendered;
}

function createBrowserFallbackBootstrap(): BootstrapState {
  return {
    app_display_version: 'alpha0.4',
    app_semver: '0.4.0-alpha.4',
    config: structuredClone(DEFAULT_APP_CONFIG),
    paths: {
      app_root: '.',
      cache_dir: './cache',
      clips_dir: './clips',
      export_dir: './exports',
      plugins_dir: './plugins',
      demos_dir: null,
      watermark_image: null,
    },
    warnings: [],
    matches: [],
    montage_draft: { schema_version: 1, items: [] },
    storage_stats: { cache_bytes: 0, clips_bytes: 0, exports_bytes: 0 },
    obs_state: { state: 'disconnected' },
    pubg_running: false,
    rough_cut_jobs: [],
    pubg_replay_check: null,
    available_update: null,
    gpu_diagnostics: null,
    diagnostic_summary: null,
  };
}

export const ipc = {
  async getBootstrapState(): Promise<BootstrapState> {
    if (!isTauriRuntime()) {
      return createBrowserFallbackBootstrap();
    }
    return invoke<BootstrapState>('get_bootstrap_state');
  },

  async saveAppConfig(config: AppConfig): Promise<LoadedConfig> {
    return invoke<LoadedConfig>('save_app_config', { config });
  },

  async copyWatermarkToPortable(sourcePath: string): Promise<string> {
    return invoke<string>('copy_watermark_to_portable', { sourcePath });
  },

  async listMatches(): Promise<MatchManifest[]> {
    return invoke<MatchManifest[]>('list_matches');
  },

  async updateClip(args: UpdateClipArgs): Promise<MatchManifest> {
    return invoke<MatchManifest>('update_clip', {
      matchFolder: args.matchFolder,
      clipId: args.clipId,
      trimStartSec: args.trimStartSec ?? null,
      trimEndSec: args.trimEndSec ?? null,
      selected: args.selected ?? null,
      favorite: args.favorite ?? null,
    });
  },

  async applyRetainWindow(
    matchFolder: string,
    preSec: number,
    postSec: number,
  ): Promise<MatchManifest> {
    return invoke<MatchManifest>('apply_retain_window', {
      matchFolder,
      preSec,
      postSec,
    });
  },

  async deleteClip(
    matchFolder: string,
    clipId: string,
  ): Promise<MatchManifest | null> {
    return invoke<MatchManifest | null>('delete_clip', {
      matchFolder,
      clipId,
    });
  },

  async deleteMatch(matchFolder: string): Promise<void> {
    return invoke<void>('delete_match', { matchFolder });
  },

  async getMontageDraft(): Promise<MontageDraft> {
    return invoke<MontageDraft>('get_montage_draft');
  },

  async saveMontageDraft(draft: MontageDraft): Promise<void> {
    return invoke<void>('save_montage_draft', { draft });
  },

  async startExport(req: ExportRequest): Promise<ExportStarted> {
    return invoke<ExportStarted>('start_export', { req });
  },

  async cancelExport(jobId: string): Promise<void> {
    return invoke<void>('cancel_export', { jobId });
  },

  async listExportedVideos(): Promise<ExportedVideoInfo[]> {
    return invoke<ExportedVideoInfo[]>('list_exported_videos');
  },

  async getStorageStats(): Promise<StorageStats> {
    return invoke<StorageStats>('get_storage_stats');
  },

  async openFolder(kind: OpenFolderKind, path?: string): Promise<void> {
    return invoke<void>('open_folder', {
      kind,
      path: path ?? null,
    });
  },

  async toggleManualRecording(): Promise<void> {
    return invoke<void>('toggle_manual_recording');
  },

  async triggerManualMark(): Promise<void> {
    return invoke<void>('trigger_manual_mark');
  },

  async listPlugins(): Promise<PluginDiscoveryResult> {
    return invoke<PluginDiscoveryResult>('list_plugins');
  },

  async pluginAuthStatus(pluginId: string): Promise<PluginAuthResult> {
    return invoke<PluginAuthResult>('plugin_auth_status', { pluginId });
  },

  async pluginAuthLogin(
    pluginId: string,
    authFields: Record<string, unknown>,
  ): Promise<PluginAuthResult> {
    return invoke<PluginAuthResult>('plugin_auth_login', {
      pluginId,
      authFields,
    });
  },

  async cancelPluginAuth(pluginId: string): Promise<void> {
    return invoke<void>('cancel_plugin_auth', { pluginId });
  },

  async pluginAuthLogout(pluginId: string): Promise<PluginAuthResult> {
    return invoke<PluginAuthResult>('plugin_auth_logout', { pluginId });
  },

  async startUpload(req: UploadRequest): Promise<UploadStarted> {
    return invoke<UploadStarted>('start_upload', { req });
  },

  async cancelUpload(jobId: string): Promise<void> {
    return invoke<void>('cancel_upload', { jobId });
  },

  async getExportMeta(filePath: string): Promise<ExportMetaRecord | null> {
    return invoke<ExportMetaRecord | null>('get_export_meta', { filePath });
  },

  async confirmExitCancelUploads(): Promise<void> {
    return invoke<void>('confirm_exit_cancel_uploads');
  },

  async checkPubgStatus(): Promise<boolean> {
    if (!isTauriRuntime()) {
      return false;
    }
    return invoke<boolean>('check_pubg_status');
  },

  async checkPubgReplaySetting(
    autoFix: boolean,
    forceInsert?: boolean,
  ): Promise<PubgReplayCheckResult> {
    if (!isTauriRuntime()) {
      return {
        status: 'file_not_found',
        ini_path: '',
        was_readonly_restored: false,
        message: '浏览器预览模式无法检测本地 PUBG 配置',
      };
    }
    return invoke<PubgReplayCheckResult>('check_pubg_replay_setting', {
      autoFix,
      forceInsert: forceInsert ?? null,
    });
  },

  async listObsAudioDevices(): Promise<ObsAudioDevices> {
    if (!isTauriRuntime()) {
      return {
        desktop: [{ id: 'default', name: '默认设备' }],
        mic: [{ id: 'default', name: '默认设备' }],
      };
    }
    return invoke<ObsAudioDevices>('list_obs_audio_devices');
  },

  async retryRoughCut(jobId: string): Promise<void> {
    if (!isTauriRuntime()) {
      return;
    }
    return invoke<void>('retry_rough_cut', { jobId });
  },

  async dismissRoughCutJob(jobId: string): Promise<void> {
    if (!isTauriRuntime()) {
      return;
    }
    return invoke<void>('dismiss_rough_cut_job', { jobId });
  },

  async checkForUpdates(): Promise<UpdateCheckResult> {
    if (!isTauriRuntime()) {
      return {
        current_version: '0.4.0-alpha.4',
        has_update: false,
        can_auto_apply: false,
        latest_tag: null,
        latest_version: null,
        prerelease: false,
        published_at: null,
        notes: '',
        release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases',
        download_url: null,
        sha256: null,
        size_bytes: null,
        source_used: 'browser-preview',
      };
    }
    return invoke<UpdateCheckResult>('check_for_updates');
  },

  async downloadAndApplyUpdate(): Promise<void> {
    if (!isTauriRuntime()) {
      return;
    }
    return invoke<void>('download_and_apply_update');
  },

  async cancelUpdateDownload(): Promise<void> {
    if (!isTauriRuntime()) {
      return;
    }
    return invoke<void>('cancel_update_download');
  },

  async confirmAppExit(reason?: string): Promise<void> {
    if (!isTauriRuntime()) {
      return;
    }
    return invoke<void>('confirm_app_exit', {
      reason: reason ?? null,
    });
  },

  async getGpuDiagnostics(): Promise<GpuDiagnostics> {
    if (!isTauriRuntime()) {
      return {
        adapters: [],
        is_hybrid_laptop: false,
        selected_encoder: 'obs_x264',
        selected_encoder_id: 'obs_x264',
        encoder_probes: [],
        obs_gpu_preference: 'not_set',
        obs_actual_d3d11_adapter: null,
        nvenc_cuda_fallback: false,
        obs_running_on_igpu: false,
        is_managed_portable_obs: false,
        restart_pending: false,
        warning_message: null,
      };
    }
    return invoke<GpuDiagnostics>('get_gpu_diagnostics');
  },

  async setObsGpuPreference(
    mode: 'high_performance' | 'remove',
  ): Promise<GpuDiagnostics> {
    if (!isTauriRuntime()) {
      return {
        adapters: [],
        is_hybrid_laptop: false,
        selected_encoder: 'obs_x264',
        selected_encoder_id: 'obs_x264',
        encoder_probes: [],
        obs_gpu_preference:
          mode === 'high_performance' ? 'high_performance' : 'not_set',
        obs_actual_d3d11_adapter: null,
        nvenc_cuda_fallback: false,
        obs_running_on_igpu: false,
        is_managed_portable_obs: false,
        restart_pending: false,
        warning_message: null,
      };
    }
    return invoke<GpuDiagnostics>('set_obs_gpu_preference', { mode });
  },

  async getDiagnosticSummary(): Promise<DiagnosticSummaryPreview> {
    if (!isTauriRuntime()) {
      return {
        segment_count: 0,
        total_recorded_sec: 0,
        rough_cut_matches: 0,
        rough_cut_clips: 0,
        export_count: 0,
        anomaly_count: 0,
        anomalies: [],
        obs_logs_available: false,
      };
    }
    return invoke<DiagnosticSummaryPreview>('get_diagnostic_summary');
  },

  async exportDiagnosticZip(
    targetPath: string | null,
    includeObsLogs: boolean,
    revealAfterExport: boolean,
  ): Promise<DiagnosticExportResult> {
    if (!isTauriRuntime()) {
      return {
        zip_path: targetPath ?? './logs/PUBGAutoRec-diag-preview.zip',
        size_bytes: 0,
        included_files: [],
        anomaly_count: 0,
      };
    }
    return invoke<DiagnosticExportResult>('export_diagnostic_zip', {
      targetPath,
      includeObsLogs,
      revealAfterExport,
    });
  },

  async openExternalUrl(url: string): Promise<void> {
    if (!url) {
      return;
    }
    if (isTauriRuntime()) {
      await openUrl(url);
      return;
    }
    if (typeof window !== 'undefined') {
      window.open(url, '_blank', 'noopener,noreferrer');
    }
  },

  async pickDirectory(title?: string): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    const result = await openDialog({
      directory: true,
      multiple: false,
      title,
    });
    if (Array.isArray(result)) {
      return result[0] ?? null;
    }
    return typeof result === 'string' ? result : null;
  },

  async pickImageFile(title?: string): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    const result = await openDialog({
      directory: false,
      multiple: false,
      title,
      filters: [
        {
          name: 'Watermark Images',
          extensions: ['png', 'webp', 'jpg', 'jpeg'],
        },
      ],
    });
    if (Array.isArray(result)) {
      return result[0] ?? null;
    }
    return typeof result === 'string' ? result : null;
  },

  async pickSaveZipPath(defaultFileName: string): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    const result = await saveDialog({
      defaultPath: defaultFileName,
      filters: [
        {
          name: 'ZIP 诊断包',
          extensions: ['zip'],
        },
      ],
    });
    return typeof result === 'string' && result.trim().length > 0
      ? result
      : null;
  },

  async subscribeEvents(
    handlers: SubscribeEventHandlers,
  ): Promise<() => void> {
    if (!isTauriRuntime()) {
      return () => {};
    }

    const unlisteners: UnlistenFn[] = [];

    if (handlers.onObsStatus) {
      const cb = handlers.onObsStatus;
      unlisteners.push(
        await listen<ObsConnectionState>('obs-status', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onPubgStatus) {
      const cb = handlers.onPubgStatus;
      unlisteners.push(
        await listen<PubgStatusEvent | boolean>('pubg-status', (event) => {
          const payload: PubgStatusEvent =
            typeof event.payload === 'boolean'
              ? { running: event.payload }
              : { running: Boolean(event.payload?.running) };
          cb(payload);
        }),
      );
    }

    if (handlers.onMatchProcessed) {
      const cb = handlers.onMatchProcessed;
      unlisteners.push(
        await listen<MatchManifest>('match-processed', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onManualMark) {
      const cb = handlers.onManualMark;
      unlisteners.push(
        await listen<ManualMarkEvent | number>('manual-mark', (event) => {
          const payload =
            typeof event.payload === 'number'
              ? { timestamp_ms: event.payload }
              : event.payload;
          cb(payload);
        }),
      );
    }

    if (handlers.onRoughCutStatus) {
      const cb = handlers.onRoughCutStatus;
      unlisteners.push(
        await listen<RoughCutJobRecord>('rough-cut-status', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onExportProgress) {
      const cb = handlers.onExportProgress;
      unlisteners.push(
        await listen<ExportProgressEvent>('export-progress', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onExportFinished) {
      const cb = handlers.onExportFinished;
      unlisteners.push(
        await listen<ExportFinishedEvent>('export-finished', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onWarning) {
      const cb = handlers.onWarning;
      unlisteners.push(
        await listen<string | { message: string }>('app-warning', (event) => {
          const msg =
            typeof event.payload === 'string'
              ? event.payload
              : event.payload?.message;
          if (msg) {
            cb(msg);
          }
        }),
      );
    }

    if (handlers.onUploadProgress) {
      const cb = handlers.onUploadProgress;
      unlisteners.push(
        await listen<UploadProgressEvent>('upload-progress', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onUploadFinished) {
      const cb = handlers.onUploadFinished;
      unlisteners.push(
        await listen<UploadFinishedEvent>('upload-finished', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onPluginQr) {
      const cb = handlers.onPluginQr;
      unlisteners.push(
        await listen<PluginQrEvent>('plugin-qr', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onCloseConfirmNeeded) {
      const cb = handlers.onCloseConfirmNeeded;
      unlisteners.push(
        await listen<CloseConfirmNeededEvent | number>(
          'close-confirm-needed',
          (event) => {
            const payload: CloseConfirmNeededEvent =
              typeof event.payload === 'number'
                ? { active_count: event.payload }
                : event.payload ?? { active_count: 1 };
            cb(payload);
          },
        ),
      );
    }

    if (handlers.onUpdateAvailable) {
      const cb = handlers.onUpdateAvailable;
      unlisteners.push(
        await listen<UpdateCheckResult>('update-available', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onUpdateProgress) {
      const cb = handlers.onUpdateProgress;
      unlisteners.push(
        await listen<UpdateProgressEvent>('update-progress', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onPubgReplayAlert) {
      const cb = handlers.onPubgReplayAlert;
      unlisteners.push(
        await listen<PubgReplayCheckResult>('pubg-replay-alert', (event) => {
          cb(event.payload);
        }),
      );
    }

    if (handlers.onGpuDiagnosticsUpdated) {
      const cb = handlers.onGpuDiagnosticsUpdated;
      unlisteners.push(
        await listen<GpuDiagnostics>('gpu-diagnostics-updated', (event) => {
          cb(event.payload);
        }),
      );
    }

    return () => {
      for (const unlisten of unlisteners) {
        try {
          unlisten();
        } catch {
          // Ignore already-disposed listener errors during teardown
        }
      }
    };
  },
};
