import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import type {
  AppConfig,
  BootstrapState,
  ExportedVideoInfo,
  ExportFinishedEvent,
  ExportProgressEvent,
  ExportRequest,
  ExportStarted,
  LoadedConfig,
  ManualMarkEvent,
  MatchManifest,
  MontageDraft,
  ObsConnectionState,
  OpenFolderKind,
  StorageStats,
  UpdateClipArgs,
} from '@/types/ipc';

export interface SubscribeEventHandlers {
  onObsStatus?: (state: ObsConnectionState) => void;
  onMatchProcessed?: (manifest: MatchManifest) => void;
  onManualMark?: (event: ManualMarkEvent) => void;
  onExportProgress?: (progress: ExportProgressEvent) => void;
  onExportFinished?: (finished: ExportFinishedEvent) => void;
  onWarning?: (message: string) => void;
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

function createBrowserFallbackBootstrap(): BootstrapState {
  return {
    app_display_version: 'alpha0.1',
    app_semver: '0.1.0-alpha.1',
    config: structuredClone(DEFAULT_APP_CONFIG),
    paths: {
      app_root: '.',
      cache_dir: './cache',
      clips_dir: './clips',
      export_dir: './exports',
      demos_dir: null,
      watermark_image: null,
    },
    warnings: [],
    matches: [],
    montage_draft: { schema_version: 1, items: [] },
    storage_stats: { cache_bytes: 0, clips_bytes: 0, exports_bytes: 0 },
    obs_state: { state: 'disconnected' },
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
