import { create } from 'zustand';
import { ipc } from '@/lib/ipc';
import type {
  AppConfig,
  DiscoveredPlugin,
  EventFilter,
  ExportedVideoInfo,
  ExportFinishedEvent,
  ExportJobState,
  ExportMetaRecord,
  ExportProgressEvent,
  ExportRequest,
  ExportSegmentInput,
  LoadedConfig,
  MatchClip,
  MatchManifest,
  MontageDraft,
  MontageItem,
  NavTab,
  ObsConnectionState,
  OpenFolderKind,
  PluginAuthResult,
  PluginManifest,
  PluginQrEvent,
  ResolvedPaths,
  StorageStats,
  ToastItem,
  UploadFinishedEvent,
  UploadJobState,
  UploadProgressEvent,
  UploadRequest,
  UploadStarted,
} from '@/types/ipc';

const MAX_TOASTS = 5;
const MAX_BUFFERED_EXPORT_JOBS = 16;
const MAX_BUFFERED_UPLOAD_JOBS = 32;
const TOAST_LEVELS = new Set<ToastItem['level']>([
  'info',
  'warning',
  'error',
  'success',
]);

let toastCounter = 0;
let montageItemCounter = 0;

const pendingExportProgress = new Map<string, ExportProgressEvent>();
const pendingExportFinished = new Map<string, ExportFinishedEvent>();
const pendingUploadProgress = new Map<string, UploadProgressEvent>();
const pendingUploadFinished = new Map<string, UploadFinishedEvent>();
const pluginLoginTokens = new Map<string, number>();

function bumpPluginLoginToken(pluginId: string): number {
  const next = (pluginLoginTokens.get(pluginId) ?? 0) + 1;
  pluginLoginTokens.set(pluginId, next);
  return next;
}

function bumpAllPluginLoginTokens(): void {
  for (const [pluginId, current] of pluginLoginTokens.entries()) {
    pluginLoginTokens.set(pluginId, current + 1);
  }
}

function isCurrentPluginLoginToken(pluginId: string, token: number): boolean {
  return pluginLoginTokens.get(pluginId) === token;
}

function setBoundedMap<V>(
  map: Map<string, V>,
  key: string,
  value: V,
  maxSize = MAX_BUFFERED_EXPORT_JOBS,
): void {
  if (map.has(key)) {
    map.delete(key);
  } else if (map.size >= maxSize) {
    const oldestKey = map.keys().next().value;
    if (oldestKey !== undefined) {
      map.delete(oldestKey);
    }
  }
  map.set(key, value);
}

function fileNameFromPath(filePath: string): string {
  const trimmed = filePath.trim();
  if (!trimmed) {
    return '';
  }
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] ?? trimmed;
}

function applyExportProgressToJob(
  job: ExportJobState,
  progress: ExportProgressEvent,
): ExportJobState {
  if (job.status !== 'running') {
    return job;
  }
  return {
    ...job,
    percent: Math.min(100, Math.max(0, progress.percent)),
    out_time_sec: Math.max(0, progress.out_time_sec),
    total_sec: progress.total_sec > 0 ? progress.total_sec : job.total_sec,
  };
}

function applyExportFinishedToJob(
  job: ExportJobState,
  finished: ExportFinishedEvent,
): ExportJobState {
  let status: ExportJobState['status'] = 'error';
  if (finished.cancelled) {
    status = 'cancelled';
  } else if (finished.success) {
    status = 'completed';
  }
  return {
    ...job,
    output_path: finished.output_path ?? job.output_path,
    percent: finished.success ? 100 : job.percent,
    status,
    error: finished.error ?? (status === 'error' ? '导出失败' : null),
  };
}

function applyUploadProgressToJob(
  job: UploadJobState,
  progress: UploadProgressEvent,
): UploadJobState {
  if (job.status !== 'running') {
    return job;
  }
  return {
    ...job,
    percent: Math.min(100, Math.max(0, progress.percent)),
    uploaded_bytes: Math.max(0, progress.uploaded_bytes),
    total_bytes:
      progress.total_bytes > 0 ? progress.total_bytes : job.total_bytes,
    speed_bps: Math.max(0, progress.speed_bps),
    stage: progress.stage || job.stage,
    message: progress.message ?? job.message,
  };
}

function applyUploadFinishedToJob(
  job: UploadJobState,
  finished: UploadFinishedEvent,
  uploadModalOpen: boolean,
): UploadJobState {
  let status: UploadJobState['status'] = 'error';
  if (finished.cancelled) {
    status = 'cancelled';
  } else if (finished.success) {
    status = 'completed';
  }
  return {
    ...job,
    percent: finished.success ? 100 : job.percent,
    speed_bps: 0,
    stage: finished.success
      ? 'done'
      : finished.cancelled
        ? 'cancelled'
        : 'error',
    status,
    url: finished.url ?? job.url,
    error_code: finished.error_code ?? null,
    message:
      finished.message ??
      (status === 'completed'
        ? '上传完成'
        : status === 'cancelled'
          ? '已取消上传'
          : '上传失败'),
    unread: !uploadModalOpen && (status === 'completed' || status === 'error'),
  };
}

function nextToastId(): string {
  toastCounter += 1;
  return `toast_${Date.now()}_${toastCounter}`;
}

function nextMontageItemId(): string {
  montageItemCounter += 1;
  return `m_${Date.now()}_${montageItemCounter}`;
}

function isToastLevel(value: unknown): value is ToastItem['level'] {
  return typeof value === 'string' && TOAST_LEVELS.has(value as ToastItem['level']);
}

function errorMessage(err: unknown, fallback: string): string {
  if (typeof err === 'string' && err.trim().length > 0) {
    return err;
  }
  if (err instanceof Error && err.message.trim().length > 0) {
    return err.message;
  }
  return fallback;
}

function sortMatchesNewestFirst(matches: MatchManifest[]): MatchManifest[] {
  return [...matches].sort((a, b) => b.started_at_ms - a.started_at_ms);
}

function replaceMatch(
  matches: MatchManifest[],
  updated: MatchManifest,
): MatchManifest[] {
  return matches.map((m) =>
    m.folder_name === updated.folder_name ? updated : m,
  );
}

function initialPlayheadForClip(clip: MatchClip | null | undefined): number {
  if (!clip) {
    return 0;
  }
  return clip.match_start_sec + clip.trim_start_sec;
}

function isMatchManifest(value: unknown): value is MatchManifest {
  return (
    typeof value === 'object' &&
    value !== null &&
    'folder_name' in value &&
    'clips' in value
  );
}

export function getSelectedSummary(match: MatchManifest | null): {
  count: number;
  totalSec: number;
} {
  if (!match) {
    return { count: 0, totalSec: 0 };
  }
  let count = 0;
  let total = 0;
  for (const clip of match.clips) {
    if (clip.selected) {
      count += 1;
      total += Math.max(0, clip.trim_end_sec - clip.trim_start_sec);
    }
  }
  return {
    count,
    totalSec: Number(total.toFixed(3)),
  };
}

export interface AppStoreState {
  initialized: boolean;
  loading: boolean;
  appDisplayVersion: string;
  appSemver: string;
  activeNav: NavTab;
  config: AppConfig | null;
  paths: ResolvedPaths | null;
  matches: MatchManifest[];
  activeMatchFolder: string | null;
  activeClipId: string | null;
  eventFilter: EventFilter;
  isPlaying: boolean;
  playheadMatchSec: number;
  volume: number;
  muted: boolean;
  timelineZoom: number;
  montageDraft: MontageDraft;
  exportedVideos: ExportedVideoInfo[];
  storageStats: StorageStats;
  obsState: ObsConnectionState;
  settingsOpen: boolean;
  exportJob: ExportJobState | null;
  toasts: ToastItem[];
  plugins: PluginManifest[];
  pluginWarnings: string[];
  pluginAuth: Record<string, PluginAuthResult>;
  uploadJobs: Record<string, UploadJobState>;
  uploadModalOpen: boolean;
  uploadTargetPath: string | null;
  uploadTargetMeta: ExportMetaRecord | null;
  activeQr: PluginQrEvent | null;
  closeConfirmOpen: boolean;
  closeConfirmActiveCount: number;

  bootstrap: () => Promise<void>;
  setActiveNav: (nav: NavTab) => void;
  selectMatch: (folderName: string) => void;
  selectClip: (clipId: string, seekMatchSec?: number) => void;
  setEventFilter: (filter: EventFilter) => void;
  setIsPlaying: (playing: boolean) => void;
  setPlayheadMatchSec: (sec: number) => void;
  setVolume: (volume: number) => void;
  setMuted: (muted: boolean) => void;
  setTimelineZoom: (zoom: number) => void;
  toggleClipSelected: (matchFolder: string, clipId: string) => Promise<void>;
  toggleClipFavorite: (matchFolder: string, clipId: string) => Promise<void>;
  updateClipTrim: (
    matchFolder: string,
    clipId: string,
    trimStartSec: number,
    trimEndSec: number,
  ) => Promise<void>;
  applyRetainWindow: (
    matchFolder: string,
    preSec: number,
    postSec: number,
  ) => Promise<void>;
  deleteClip: (matchFolder: string, clipId: string) => Promise<void>;
  deleteMatch: (matchFolder: string) => Promise<void>;
  saveConfig: (config: AppConfig) => Promise<LoadedConfig>;
  copyWatermarkToPortable: (sourcePath: string) => Promise<string>;
  addToMontage: {
    (matchFolder: string, clip: MatchClip): Promise<void>;
    (matchFolder: string, clipId: string): Promise<void>;
    (item: Omit<MontageItem, 'id'>): Promise<void>;
  };
  updateMontageDraft: {
    (draft: MontageDraft): Promise<void>;
    (items: MontageItem[]): Promise<void>;
  };
  startExport: {
    (label: string, segments: ExportSegmentInput[]): Promise<void>;
    (req: ExportRequest): Promise<void>;
  };
  cancelExport: (jobId?: string) => Promise<void>;
  dismissExportModal: () => void;
  refreshExportedVideos: () => Promise<void>;
  refreshStorageStats: () => Promise<void>;
  openFolder: (kind: OpenFolderKind, path?: string) => Promise<void>;
  toggleManualRecording: () => Promise<void>;
  setSettingsOpen: (open: boolean) => void;
  pushToast: {
    (level: ToastItem['level'], message: string): void;
    (toast: Omit<ToastItem, 'id'>): void;
    (message: string, level?: ToastItem['level']): void;
  };
  dismissToast: (id: string) => void;
  handleMatchProcessed: (manifest: MatchManifest) => void;
  handleObsStateChanged: (obsState: ObsConnectionState) => void;
  handleExportProgress: (progress: ExportProgressEvent) => void;
  handleExportFinished: (finished: ExportFinishedEvent) => void;
  refreshPlugins: (silent?: boolean) => Promise<void>;
  checkPluginAuth: (pluginId: string) => Promise<PluginAuthResult | null>;
  loginPlugin: (
    pluginId: string,
    authFields?: Record<string, unknown>,
  ) => Promise<PluginAuthResult | null>;
  cancelPluginLogin: (pluginId: string) => Promise<void>;
  logoutPlugin: (pluginId: string) => Promise<PluginAuthResult | null>;
  openUploadModal: (filePath: string | null) => Promise<void>;
  closeUploadModal: () => void;
  markUploadsRead: () => void;
  startUpload: (req: UploadRequest) => Promise<UploadStarted | null>;
  cancelUpload: (jobId: string) => Promise<void>;
  dismissUploadJob: (jobId: string) => void;
  handleUploadProgress: (progress: UploadProgressEvent) => void;
  handleUploadFinished: (finished: UploadFinishedEvent) => void;
  handlePluginQr: (event: PluginQrEvent) => void;
  setCloseConfirmOpen: (open: boolean, activeCount?: number) => void;
  confirmForceExit: () => Promise<void>;
}

export const INITIAL_STORE_STATE = {
  initialized: false,
  loading: false,
  appDisplayVersion: 'alpha0.2',
  appSemver: '0.2.0-alpha.2',
  activeNav: 'library' as NavTab,
  config: null as AppConfig | null,
  paths: null as ResolvedPaths | null,
  matches: [] as MatchManifest[],
  activeMatchFolder: null as string | null,
  activeClipId: null as string | null,
  eventFilter: 'all' as EventFilter,
  isPlaying: false,
  playheadMatchSec: 0,
  volume: 1,
  muted: false,
  timelineZoom: 1,
  montageDraft: { schema_version: 1, items: [] } as MontageDraft,
  exportedVideos: [] as ExportedVideoInfo[],
  storageStats: {
    cache_bytes: 0,
    clips_bytes: 0,
    exports_bytes: 0,
  } as StorageStats,
  obsState: { state: 'disconnected' } as ObsConnectionState,
  settingsOpen: false,
  exportJob: null as ExportJobState | null,
  toasts: [] as ToastItem[],
  plugins: [] as PluginManifest[],
  pluginWarnings: [] as string[],
  pluginAuth: {} as Record<string, PluginAuthResult>,
  uploadJobs: {} as Record<string, UploadJobState>,
  uploadModalOpen: false,
  uploadTargetPath: null as string | null,
  uploadTargetMeta: null as ExportMetaRecord | null,
  activeQr: null as PluginQrEvent | null,
  closeConfirmOpen: false,
  closeConfirmActiveCount: 0,
};

export const useAppStore = create<AppStoreState>((set, get) => {
  const pushToastImpl = (
    first: ToastItem['level'] | Omit<ToastItem, 'id'> | string,
    second?: string | ToastItem['level'],
  ) => {
    let level: ToastItem['level'] = 'info';
    let message = '';

    if (typeof first === 'object' && first !== null) {
      level = first.level;
      message = first.message;
    } else if (isToastLevel(first) && typeof second === 'string') {
      level = first;
      message = second;
    } else if (typeof first === 'string') {
      message = first;
      if (isToastLevel(second)) {
        level = second;
      }
    }

    if (!message) {
      return;
    }

    const item: ToastItem = {
      id: nextToastId(),
      level,
      message,
    };

    set((state) => ({
      toasts: [...state.toasts, item].slice(-MAX_TOASTS),
    }));
  };

  const refreshStorageStatsSilently = () => {
    void Promise.resolve(ipc.getStorageStats?.())
      .then((stats) => {
        if (stats && typeof stats === 'object' && 'clips_bytes' in stats) {
          set({ storageStats: stats });
        }
      })
      .catch(() => {
        // Non-fatal background stats refresh
      });
  };

  const refreshExportedVideosSilently = () => {
    void Promise.resolve(ipc.listExportedVideos?.())
      .then((videos) => {
        if (Array.isArray(videos)) {
          set({ exportedVideos: videos });
        }
      })
      .catch(() => {
        // Non-fatal background refresh
      });
  };

  return {
    ...INITIAL_STORE_STATE,

    bootstrap: async () => {
      pendingExportProgress.clear();
      pendingExportFinished.clear();
      pendingUploadProgress.clear();
      pendingUploadFinished.clear();
      pluginLoginTokens.clear();
      set({ loading: true });
      try {
        const data = await ipc.getBootstrapState();
        const sortedMatches = sortMatchesNewestFirst(data.matches ?? []);
        const newestMatch = sortedMatches[0] ?? null;
        const firstClip = newestMatch?.clips[0] ?? null;

        set({
          initialized: true,
          loading: false,
          appDisplayVersion: data.app_display_version || 'alpha0.2',
          appSemver: data.app_semver || '0.2.0-alpha.2',
          config: data.config,
          paths: data.paths,
          matches: sortedMatches,
          activeMatchFolder: newestMatch?.folder_name ?? null,
          activeClipId: firstClip?.id ?? null,
          eventFilter: 'all',
          isPlaying: false,
          playheadMatchSec: initialPlayheadForClip(firstClip),
          montageDraft: data.montage_draft ?? { schema_version: 1, items: [] },
          storageStats: data.storage_stats ?? {
            cache_bytes: 0,
            clips_bytes: 0,
            exports_bytes: 0,
          },
          obsState: data.obs_state ?? { state: 'disconnected' },
        });

        for (const warning of data.warnings ?? []) {
          pushToastImpl('warning', warning);
        }

        // Silently discover installed upload plugins (zero error/toast if ./plugins is empty)
        await get().refreshPlugins(true);
      } catch (err) {
        set({ initialized: true, loading: false });
        pushToastImpl('error', errorMessage(err, '初始化加载失败'));
      }
    },

    setActiveNav: (nav) => {
      set({ activeNav: nav });
    },

    selectMatch: (folderName) => {
      const target = get().matches.find((m) => m.folder_name === folderName);
      if (!target) {
        return;
      }
      const firstClip = target.clips[0] ?? null;
      set({
        activeMatchFolder: target.folder_name,
        activeClipId: firstClip?.id ?? null,
        eventFilter: 'all',
        isPlaying: false,
        playheadMatchSec: initialPlayheadForClip(firstClip),
        timelineZoom: 1,
      });
    },

    selectClip: (clipId, seekMatchSec) => {
      const { matches, activeMatchFolder } = get();
      const activeMatch = matches.find(
        (m) => m.folder_name === activeMatchFolder,
      );
      const clip = activeMatch?.clips.find((c) => c.id === clipId) ?? null;

      let nextPlayhead = get().playheadMatchSec;
      if (clip) {
        if (typeof seekMatchSec === 'number' && Number.isFinite(seekMatchSec)) {
          nextPlayhead = Math.min(
            clip.match_end_sec,
            Math.max(clip.match_start_sec, seekMatchSec),
          );
        } else {
          nextPlayhead = initialPlayheadForClip(clip);
        }
      }

      set({
        activeClipId: clipId,
        playheadMatchSec: nextPlayhead,
      });
    },

    setEventFilter: (filter) => {
      set({ eventFilter: filter });
    },

    setIsPlaying: (playing) => {
      set({ isPlaying: playing });
    },

    setPlayheadMatchSec: (sec) => {
      set({ playheadMatchSec: Math.max(0, sec) });
    },

    setVolume: (volume) => {
      const clamped = Math.min(1, Math.max(0, volume));
      set({
        volume: clamped,
        muted: clamped <= 0,
      });
    },

    setMuted: (muted) => {
      set({ muted });
    },

    setTimelineZoom: (zoom) => {
      const clamped = Math.min(10, Math.max(1, zoom));
      set({ timelineZoom: clamped });
    },

    toggleClipSelected: async (matchFolder, clipId) => {
      const prevMatches = get().matches;
      const targetMatch = prevMatches.find(
        (m) => m.folder_name === matchFolder,
      );
      const targetClip = targetMatch?.clips.find((c) => c.id === clipId);
      if (!targetMatch || !targetClip) {
        return;
      }

      const nextSelected = !targetClip.selected;
      const optimisticMatch: MatchManifest = {
        ...targetMatch,
        clips: targetMatch.clips.map((c) =>
          c.id === clipId ? { ...c, selected: nextSelected } : c,
        ),
      };

      set({ matches: replaceMatch(prevMatches, optimisticMatch) });

      try {
        const updated = await ipc.updateClip({
          matchFolder,
          clipId,
          selected: nextSelected,
        });
        if (isMatchManifest(updated)) {
          set((state) => ({
            matches: replaceMatch(state.matches, updated),
          }));
        }
      } catch (err) {
        set({ matches: prevMatches });
        pushToastImpl('error', errorMessage(err, '更新片段勾选状态失败'));
      }
    },

    toggleClipFavorite: async (matchFolder, clipId) => {
      const prevMatches = get().matches;
      const targetMatch = prevMatches.find(
        (m) => m.folder_name === matchFolder,
      );
      const targetClip = targetMatch?.clips.find((c) => c.id === clipId);
      if (!targetMatch || !targetClip) {
        return;
      }

      const nextFavorite = !targetClip.favorite;
      const optimisticMatch: MatchManifest = {
        ...targetMatch,
        clips: targetMatch.clips.map((c) =>
          c.id === clipId ? { ...c, favorite: nextFavorite } : c,
        ),
      };

      set({ matches: replaceMatch(prevMatches, optimisticMatch) });

      try {
        const updated = await ipc.updateClip({
          matchFolder,
          clipId,
          favorite: nextFavorite,
        });
        if (isMatchManifest(updated)) {
          set((state) => ({
            matches: replaceMatch(state.matches, updated),
          }));
        }
      } catch (err) {
        set({ matches: prevMatches });
        pushToastImpl('error', errorMessage(err, '更新收藏状态失败'));
      }
    },

    updateClipTrim: async (matchFolder, clipId, trimStartSec, trimEndSec) => {
      const prevMatches = get().matches;
      const targetMatch = prevMatches.find(
        (m) => m.folder_name === matchFolder,
      );
      const targetClip = targetMatch?.clips.find((c) => c.id === clipId);
      if (!targetMatch || !targetClip) {
        return;
      }

      const maxDur = Math.max(0, targetClip.duration_sec);
      const clampedStart = Math.max(0, Math.min(trimStartSec, maxDur));
      const clampedEnd = Math.max(
        Math.min(maxDur, clampedStart + 0.1),
        Math.min(trimEndSec, maxDur),
      );

      const optimisticMatch: MatchManifest = {
        ...targetMatch,
        clips: targetMatch.clips.map((c) =>
          c.id === clipId
            ? {
                ...c,
                trim_start_sec: clampedStart,
                trim_end_sec: clampedEnd,
              }
            : c,
        ),
      };

      set((state) => {
        let nextPlayhead = state.playheadMatchSec;
        if (
          state.activeMatchFolder === matchFolder &&
          state.activeClipId === clipId
        ) {
          const minMatchSec = targetClip.match_start_sec + clampedStart;
          const maxMatchSec = targetClip.match_start_sec + clampedEnd;
          if (nextPlayhead < minMatchSec || nextPlayhead > maxMatchSec) {
            nextPlayhead = minMatchSec;
          }
        }
        return {
          matches: replaceMatch(state.matches, optimisticMatch),
          playheadMatchSec: nextPlayhead,
        };
      });

      try {
        const updated = await ipc.updateClip({
          matchFolder,
          clipId,
          trimStartSec: clampedStart,
          trimEndSec: clampedEnd,
        });
        if (isMatchManifest(updated)) {
          set((state) => ({
            matches: replaceMatch(state.matches, updated),
          }));
        }
      } catch (err) {
        set({ matches: prevMatches });
        pushToastImpl('error', errorMessage(err, '保存片段精剪范围失败'));
      }
    },

    applyRetainWindow: async (matchFolder, preSec, postSec) => {
      try {
        const updated = await ipc.applyRetainWindow(
          matchFolder,
          preSec,
          postSec,
        );
        if (isMatchManifest(updated)) {
          set((state) => {
            let nextPlayhead = state.playheadMatchSec;
            if (state.activeMatchFolder === matchFolder && state.activeClipId) {
              const activeClip = updated.clips.find(
                (c) => c.id === state.activeClipId,
              );
              if (activeClip) {
                const minSec =
                  activeClip.match_start_sec + activeClip.trim_start_sec;
                const maxSec =
                  activeClip.match_start_sec + activeClip.trim_end_sec;
                if (nextPlayhead < minSec || nextPlayhead > maxSec) {
                  nextPlayhead = minSec;
                }
              }
            }
            return {
              matches: replaceMatch(state.matches, updated),
              playheadMatchSec: nextPlayhead,
            };
          });
        }
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '应用合并保留时长失败'));
      }
    },

    deleteClip: async (matchFolder, clipId) => {
      try {
        const remainingMatch = await ipc.deleteClip(matchFolder, clipId);

        set((state) => {
          const prunedDraft: MontageDraft = {
            ...state.montageDraft,
            items: state.montageDraft.items.filter(
              (item) =>
                !(item.match_folder === matchFolder && item.clip_id === clipId),
            ),
          };

          if (!remainingMatch) {
            const deletedIdx = state.matches.findIndex(
              (m) => m.folder_name === matchFolder,
            );
            const nextMatches = state.matches.filter(
              (m) => m.folder_name !== matchFolder,
            );
            const nextPrunedDraft: MontageDraft = {
              ...prunedDraft,
              items: prunedDraft.items.filter(
                (item) => item.match_folder !== matchFolder,
              ),
            };

            if (state.activeMatchFolder !== matchFolder) {
              return {
                matches: nextMatches,
                montageDraft: nextPrunedDraft,
              };
            }

            const fallbackIdx =
              deletedIdx >= 0
                ? Math.min(deletedIdx, nextMatches.length - 1)
                : 0;
            const nextActiveMatch =
              fallbackIdx >= 0 ? (nextMatches[fallbackIdx] ?? null) : null;
            const nextActiveClip = nextActiveMatch?.clips[0] ?? null;

            return {
              matches: nextMatches,
              montageDraft: nextPrunedDraft,
              activeMatchFolder: nextActiveMatch?.folder_name ?? null,
              activeClipId: nextActiveClip?.id ?? null,
              isPlaying: false,
              playheadMatchSec: initialPlayheadForClip(nextActiveClip),
            };
          }

          const prevMatch = state.matches.find(
            (m) => m.folder_name === matchFolder,
          );
          const deletedClipIdx =
            prevMatch?.clips.findIndex((c) => c.id === clipId) ?? 0;
          const nextMatches = replaceMatch(state.matches, remainingMatch);

          if (
            state.activeMatchFolder === matchFolder &&
            state.activeClipId === clipId
          ) {
            const nextClipIdx = Math.min(
              Math.max(0, deletedClipIdx),
              remainingMatch.clips.length - 1,
            );
            const nextClip =
              nextClipIdx >= 0
                ? (remainingMatch.clips[nextClipIdx] ?? null)
                : null;
            return {
              matches: nextMatches,
              montageDraft: prunedDraft,
              activeClipId: nextClip?.id ?? null,
              isPlaying: false,
              playheadMatchSec: initialPlayheadForClip(nextClip),
            };
          }

          return {
            matches: nextMatches,
            montageDraft: prunedDraft,
          };
        });

        refreshStorageStatsSilently();
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '删除片段失败'));
      }
    },

    deleteMatch: async (matchFolder) => {
      try {
        await ipc.deleteMatch(matchFolder);

        set((state) => {
          const deletedIdx = state.matches.findIndex(
            (m) => m.folder_name === matchFolder,
          );
          const nextMatches = state.matches.filter(
            (m) => m.folder_name !== matchFolder,
          );
          const prunedDraft: MontageDraft = {
            ...state.montageDraft,
            items: state.montageDraft.items.filter(
              (item) => item.match_folder !== matchFolder,
            ),
          };

          if (state.activeMatchFolder !== matchFolder) {
            return {
              matches: nextMatches,
              montageDraft: prunedDraft,
            };
          }

          const fallbackIdx =
            deletedIdx >= 0
              ? Math.min(deletedIdx, nextMatches.length - 1)
              : 0;
          const nextActiveMatch =
            fallbackIdx >= 0 ? (nextMatches[fallbackIdx] ?? null) : null;
          const nextActiveClip = nextActiveMatch?.clips[0] ?? null;

          return {
            matches: nextMatches,
            montageDraft: prunedDraft,
            activeMatchFolder: nextActiveMatch?.folder_name ?? null,
            activeClipId: nextActiveClip?.id ?? null,
            isPlaying: false,
            playheadMatchSec: initialPlayheadForClip(nextActiveClip),
          };
        });

        refreshStorageStatsSilently();
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '删除对局失败'));
      }
    },

    saveConfig: async (config) => {
      const prevPaths = get().paths;
      const prevEphemeral =
        get().config?.plugins?.ephemeral_auth_on_exit ?? false;
      try {
        const loaded = await ipc.saveAppConfig(config);
        const resolvedLoaded: LoadedConfig =
          loaded && typeof loaded === 'object' && 'config' in loaded
            ? loaded
            : {
                config,
                paths: prevPaths ?? {
                  app_root: '.',
                  cache_dir: config.cache_dir,
                  clips_dir: config.clips_dir,
                  export_dir: config.export_dir,
                  plugins_dir: './plugins',
                  demos_dir: config.pubg_demos_dir,
                  watermark_image: config.watermark.image_path,
                },
                warnings: [],
              };

        set({
          config: resolvedLoaded.config,
          paths: resolvedLoaded.paths,
        });

        const clipsDirChanged =
          prevPaths !== null &&
          prevPaths.clips_dir !== resolvedLoaded.paths.clips_dir;
        const exportDirChanged =
          prevPaths !== null &&
          prevPaths.export_dir !== resolvedLoaded.paths.export_dir;
        const cacheDirChanged =
          prevPaths !== null &&
          prevPaths.cache_dir !== resolvedLoaded.paths.cache_dir;
        const nextEphemeral =
          resolvedLoaded.config.plugins?.ephemeral_auth_on_exit ?? false;

        const reloadTasks: Promise<void>[] = [];

        if (clipsDirChanged) {
          reloadTasks.push(
            (async () => {
              try {
                const [rawMatches, rawDraft] = await Promise.all([
                  Promise.resolve(ipc.listMatches?.()),
                  Promise.resolve(ipc.getMontageDraft?.()),
                ]);
                const sortedMatches = sortMatchesNewestFirst(
                  Array.isArray(rawMatches) ? rawMatches : [],
                );
                const newestMatch = sortedMatches[0] ?? null;
                const firstClip = newestMatch?.clips[0] ?? null;
                set({
                  matches: sortedMatches,
                  activeMatchFolder: newestMatch?.folder_name ?? null,
                  activeClipId: firstClip?.id ?? null,
                  eventFilter: 'all',
                  isPlaying: false,
                  playheadMatchSec: initialPlayheadForClip(firstClip),
                  timelineZoom: 1,
                  montageDraft:
                    rawDraft &&
                    typeof rawDraft === 'object' &&
                    'items' in rawDraft
                      ? rawDraft
                      : { schema_version: 1, items: [] },
                });
              } catch (reloadErr) {
                set({
                  matches: [],
                  activeMatchFolder: null,
                  activeClipId: null,
                  eventFilter: 'all',
                  isPlaying: false,
                  playheadMatchSec: 0,
                  timelineZoom: 1,
                  montageDraft: { schema_version: 1, items: [] },
                });
                pushToastImpl(
                  'error',
                  errorMessage(reloadErr, '切换素材目录后重新加载素材库失败'),
                );
              }
            })(),
          );
        }

        if (exportDirChanged) {
          reloadTasks.push(
            (async () => {
              try {
                const videos = await Promise.resolve(ipc.listExportedVideos?.());
                set({ exportedVideos: Array.isArray(videos) ? videos : [] });
              } catch (reloadErr) {
                set({ exportedVideos: [] });
                pushToastImpl(
                  'error',
                  errorMessage(reloadErr, '切换导出目录后重新加载成片列表失败'),
                );
              }
            })(),
          );
        }

        if (cacheDirChanged || clipsDirChanged || exportDirChanged) {
          reloadTasks.push(
            (async () => {
              try {
                const stats = await Promise.resolve(ipc.getStorageStats?.());
                if (stats && typeof stats === 'object' && 'clips_bytes' in stats) {
                  set({ storageStats: stats });
                }
              } catch {
                // Non-fatal stats refresh
              }
            })(),
          );
        }

        if (prevEphemeral !== nextEphemeral) {
          bumpAllPluginLoginTokens();
          set({ pluginAuth: {}, activeQr: null });
          const authPlugins = get().plugins.filter(
            (p) => p.auth.mode !== 'none',
          );
          if (
            authPlugins.length > 0 &&
            typeof ipc.pluginAuthStatus === 'function'
          ) {
            reloadTasks.push(
              (async () => {
                await Promise.all(
                  authPlugins.map((p) => get().checkPluginAuth(p.id)),
                );
              })(),
            );
          }
        }

        if (reloadTasks.length > 0) {
          await Promise.all(reloadTasks);
        }

        for (const warning of resolvedLoaded.warnings ?? []) {
          pushToastImpl('warning', warning);
        }

        pushToastImpl('success', '设置已保存');
        return resolvedLoaded;
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '保存设置失败'));
        throw err;
      }
    },

    copyWatermarkToPortable: async (sourcePath) => {
      try {
        const relPath = await ipc.copyWatermarkToPortable(sourcePath);
        return relPath;
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '复制水印图片失败'));
        throw err;
      }
    },

    addToMontage: (async (
      first: string | Omit<MontageItem, 'id'>,
      second?: MatchClip | string,
    ) => {
      let itemInput: Omit<MontageItem, 'id'> | null = null;

      if (typeof first === 'object' && first !== null) {
        itemInput = first;
      } else if (typeof first === 'string' && typeof second === 'object' && second !== null) {
        itemInput = {
          match_folder: first,
          clip_id: second.id,
          trim_start_sec: second.trim_start_sec,
          trim_end_sec: second.trim_end_sec,
        };
      } else if (typeof first === 'string' && typeof second === 'string') {
        const match = get().matches.find((m) => m.folder_name === first);
        const clip = match?.clips.find((c) => c.id === second);
        if (!clip) {
          return;
        }
        itemInput = {
          match_folder: first,
          clip_id: clip.id,
          trim_start_sec: clip.trim_start_sec,
          trim_end_sec: clip.trim_end_sec,
        };
      }

      if (!itemInput) {
        return;
      }

      const current = get().montageDraft;
      const newItem: MontageItem = {
        id: nextMontageItemId(),
        ...itemInput,
      };
      const nextDraft: MontageDraft = {
        schema_version: current.schema_version || 1,
        items: [...current.items, newItem],
      };

      await get().updateMontageDraft(nextDraft);
    }) as AppStoreState['addToMontage'],

    updateMontageDraft: (async (draftOrItems: MontageDraft | MontageItem[]) => {
      const prevDraft = get().montageDraft;
      const nextDraft: MontageDraft = Array.isArray(draftOrItems)
        ? { schema_version: prevDraft.schema_version || 1, items: draftOrItems }
        : {
            schema_version: draftOrItems.schema_version || 1,
            items: draftOrItems.items,
          };

      set({ montageDraft: nextDraft });

      try {
        await ipc.saveMontageDraft(nextDraft);
      } catch (err) {
        set({ montageDraft: prevDraft });
        pushToastImpl('error', errorMessage(err, '保存合集草稿失败'));
      }
    }) as AppStoreState['updateMontageDraft'],

    startExport: (async (
      labelOrReq: string | ExportRequest,
      maybeSegments?: ExportSegmentInput[],
    ) => {
      const req: ExportRequest =
        typeof labelOrReq === 'string'
          ? { label: labelOrReq, segments: maybeSegments ?? [] }
          : labelOrReq;

      if (!req.segments || req.segments.length === 0) {
        pushToastImpl('warning', '请至少选择一个素材片段再导出');
        return;
      }

      const totalSec = req.segments.reduce(
        (sum, seg) => sum + Math.max(0, seg.trim_end_sec - seg.trim_start_sec),
        0,
      );

      try {
        const started = await ipc.startExport(req);
        let nextJob: ExportJobState = {
          job_id: started.job_id,
          output_path: started.output_path,
          label: req.label,
          percent: 0,
          out_time_sec: 0,
          total_sec: Number(totalSec.toFixed(3)),
          status: 'running',
          error: null,
        };

        const bufferedProgress = pendingExportProgress.get(started.job_id);
        if (bufferedProgress) {
          pendingExportProgress.delete(started.job_id);
          nextJob = applyExportProgressToJob(nextJob, bufferedProgress);
        }

        const bufferedFinished = pendingExportFinished.get(started.job_id);
        if (bufferedFinished) {
          pendingExportFinished.delete(started.job_id);
          nextJob = applyExportFinishedToJob(nextJob, bufferedFinished);
        }

        set({ exportJob: nextJob });

        if (bufferedFinished?.success) {
          refreshExportedVideosSilently();
          refreshStorageStatsSilently();
        }
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '启动合成导出失败'));
      }
    }) as AppStoreState['startExport'],

    cancelExport: async (jobId) => {
      const targetJobId = jobId ?? get().exportJob?.job_id;
      if (!targetJobId) {
        return;
      }
      try {
        await ipc.cancelExport(targetJobId);
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '取消导出失败'));
      }
    },

    dismissExportModal: () => {
      const currentId = get().exportJob?.job_id;
      if (currentId) {
        pendingExportProgress.delete(currentId);
        pendingExportFinished.delete(currentId);
      }
      set({ exportJob: null });
    },

    refreshExportedVideos: async () => {
      try {
        const videos = await ipc.listExportedVideos();
        set({ exportedVideos: Array.isArray(videos) ? videos : [] });
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '读取已导出视频列表失败'));
      }
    },

    refreshStorageStats: async () => {
      try {
        const stats = await ipc.getStorageStats();
        if (stats) {
          set({ storageStats: stats });
        }
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '读取存储空间统计失败'));
      }
    },

    openFolder: async (kind, path) => {
      try {
        await ipc.openFolder(kind, path);
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '打开目录失败'));
      }
    },

    toggleManualRecording: async () => {
      try {
        await ipc.toggleManualRecording();
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '切换 OBS 录制状态失败'));
      }
    },

    setSettingsOpen: (open) => {
      set({ settingsOpen: open });
    },

    pushToast: pushToastImpl as AppStoreState['pushToast'],

    dismissToast: (id) => {
      set((state) => ({
        toasts: state.toasts.filter((t) => t.id !== id),
      }));
    },

    handleMatchProcessed: (manifest) => {
      set((state) => {
        const deduped = state.matches.filter(
          (m) => m.folder_name !== manifest.folder_name,
        );
        const nextMatches = [manifest, ...deduped];
        const shouldAutoSelect = state.activeMatchFolder === null;
        const firstClip = manifest.clips[0] ?? null;

        return {
          matches: nextMatches,
          ...(shouldAutoSelect
            ? {
                activeMatchFolder: manifest.folder_name,
                activeClipId: firstClip?.id ?? null,
                playheadMatchSec: initialPlayheadForClip(firstClip),
              }
            : {}),
        };
      });

      refreshStorageStatsSilently();
    },

    handleObsStateChanged: (obsState) => {
      set({ obsState });
    },

    handleExportProgress: (progress) => {
      const currentJob = get().exportJob;
      if (!currentJob || currentJob.job_id !== progress.job_id) {
        if (!pendingExportFinished.has(progress.job_id)) {
          setBoundedMap(pendingExportProgress, progress.job_id, progress);
        }
        return;
      }
      if (currentJob.status !== 'running') {
        return;
      }
      set({
        exportJob: applyExportProgressToJob(currentJob, progress),
      });
    },

    handleExportFinished: (finished) => {
      const currentJob = get().exportJob;
      if (!currentJob || currentJob.job_id !== finished.job_id) {
        pendingExportProgress.delete(finished.job_id);
        setBoundedMap(pendingExportFinished, finished.job_id, finished);
        return;
      }

      set({
        exportJob: applyExportFinishedToJob(currentJob, finished),
      });

      if (finished.success) {
        refreshExportedVideosSilently();
        refreshStorageStatsSilently();
      }
    },

    refreshPlugins: async (silent = false) => {
      if (typeof ipc.listPlugins !== 'function') {
        return;
      }
      try {
        const result = await ipc.listPlugins();
        const rawPlugins = Array.isArray(result?.plugins) ? result.plugins : [];
        const manifests: PluginManifest[] = rawPlugins
          .map((entry) =>
            entry && typeof entry === 'object' && 'manifest' in entry
              ? (entry as DiscoveredPlugin).manifest
              : (entry as unknown as PluginManifest),
          )
          .filter(
            (m): m is PluginManifest =>
              Boolean(m && typeof m === 'object' && typeof m.id === 'string'),
          );
        const warnings = Array.isArray(result?.warnings) ? result.warnings : [];

        set((state) => {
          const validIds = new Set(manifests.map((m) => m.id));
          const nextAuth: Record<string, PluginAuthResult> = {};
          for (const [id, auth] of Object.entries(state.pluginAuth)) {
            if (validIds.has(id)) {
              nextAuth[id] = auth;
            }
          }
          return {
            plugins: manifests,
            pluginWarnings: warnings,
            pluginAuth: nextAuth,
          };
        });
      } catch (err) {
        if (!silent) {
          pushToastImpl('error', errorMessage(err, '刷新插件列表失败'));
        }
      }
    },

    checkPluginAuth: async (pluginId) => {
      if (!pluginId || typeof ipc.pluginAuthStatus !== 'function') {
        return null;
      }
      try {
        const result = await ipc.pluginAuthStatus(pluginId);
        if (result && typeof result === 'object' && 'logged_in' in result) {
          set((state) => ({
            pluginAuth: {
              ...state.pluginAuth,
              [pluginId]: result,
            },
          }));
          return result;
        }
        return null;
      } catch (err) {
        const fallback: PluginAuthResult = {
          plugin_id: pluginId,
          logged_in: false,
          account_name: null,
          message: errorMessage(err, '检查插件登录状态失败'),
        };
        set((state) => ({
          pluginAuth: {
            ...state.pluginAuth,
            [pluginId]: fallback,
          },
        }));
        return fallback;
      }
    },

    loginPlugin: async (pluginId, authFields = {}) => {
      if (!pluginId) {
        return null;
      }
      const loginToken = bumpPluginLoginToken(pluginId);
      set({ activeQr: null });
      try {
        const result = await ipc.pluginAuthLogin(pluginId, authFields);
        if (!isCurrentPluginLoginToken(pluginId, loginToken)) {
          return null;
        }
        const normalized: PluginAuthResult =
          result && typeof result === 'object' && 'logged_in' in result
            ? result
            : {
                plugin_id: pluginId,
                logged_in: false,
                account_name: null,
                message: '登录未返回有效状态',
              };

        set((state) => ({
          pluginAuth: {
            ...state.pluginAuth,
            [pluginId]: normalized,
          },
          activeQr:
            state.activeQr?.plugin_id === pluginId ? null : state.activeQr,
        }));

        if (normalized.logged_in) {
          pushToastImpl('success', normalized.message || '账号绑定成功');
        } else if (normalized.message) {
          pushToastImpl('warning', normalized.message);
        }
        return normalized;
      } catch (err) {
        if (!isCurrentPluginLoginToken(pluginId, loginToken)) {
          return null;
        }
        set((state) => ({
          activeQr:
            state.activeQr?.plugin_id === pluginId ? null : state.activeQr,
        }));
        pushToastImpl('error', errorMessage(err, '插件账号绑定失败'));
        return null;
      }
    },

    cancelPluginLogin: async (pluginId) => {
      if (!pluginId) {
        return;
      }
      bumpPluginLoginToken(pluginId);
      set((state) => ({
        activeQr:
          state.activeQr?.plugin_id === pluginId ? null : state.activeQr,
      }));
      try {
        await ipc.cancelPluginAuth(pluginId);
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '取消扫码登录失败'));
      }
    },

    logoutPlugin: async (pluginId) => {
      if (!pluginId) {
        return null;
      }
      bumpPluginLoginToken(pluginId);
      try {
        const result = await ipc.pluginAuthLogout(pluginId);
        const normalized: PluginAuthResult =
          result && typeof result === 'object' && 'logged_in' in result
            ? result
            : {
                plugin_id: pluginId,
                logged_in: false,
                account_name: null,
                message: '已解绑账号',
              };
        set((state) => ({
          pluginAuth: {
            ...state.pluginAuth,
            [pluginId]: normalized,
          },
          activeQr:
            state.activeQr?.plugin_id === pluginId ? null : state.activeQr,
        }));
        pushToastImpl('info', normalized.message || '已解绑账号');
        return normalized;
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '解绑账号失败'));
        return null;
      }
    },

    openUploadModal: async (filePath) => {
      set((state) => {
        const nextJobs: Record<string, UploadJobState> = {};
        for (const [id, job] of Object.entries(state.uploadJobs)) {
          nextJobs[id] = job.unread ? { ...job, unread: false } : job;
        }
        return {
          uploadModalOpen: true,
          uploadTargetPath: filePath,
          uploadTargetMeta: null,
          uploadJobs: nextJobs,
        };
      });

      if (filePath && typeof ipc.getExportMeta === 'function') {
        try {
          const meta = await ipc.getExportMeta(filePath);
          if (
            get().uploadModalOpen &&
            get().uploadTargetPath === filePath &&
            meta &&
            typeof meta === 'object'
          ) {
            set({ uploadTargetMeta: meta });
          }
        } catch {
          // Non-fatal: template rendering falls back cleanly to filename
        }
      }
    },

    closeUploadModal: () => {
      set({ uploadModalOpen: false });
    },

    markUploadsRead: () => {
      set((state) => {
        let changed = false;
        const nextJobs: Record<string, UploadJobState> = {};
        for (const [id, job] of Object.entries(state.uploadJobs)) {
          if (job.unread) {
            changed = true;
            nextJobs[id] = { ...job, unread: false };
          } else {
            nextJobs[id] = job;
          }
        }
        return changed ? { uploadJobs: nextJobs } : state;
      });
    },

    startUpload: async (req) => {
      try {
        const started = await ipc.startUpload(req);
        const resolvedPluginId = started.plugin_id || req.plugin_id;
        const resolvedFilePath = started.file_path || req.file_path;

        let nextJob: UploadJobState = {
          job_id: started.job_id,
          plugin_id: resolvedPluginId,
          file_path: resolvedFilePath,
          file_name: fileNameFromPath(resolvedFilePath),
          percent: 0,
          uploaded_bytes: 0,
          total_bytes: 0,
          speed_bps: 0,
          stage: 'uploading',
          message: null,
          status: 'running',
          url: null,
          error_code: null,
          unread: false,
          started_at_ms: Date.now(),
        };

        const bufferedProgress = pendingUploadProgress.get(started.job_id);
        if (bufferedProgress) {
          pendingUploadProgress.delete(started.job_id);
          nextJob = applyUploadProgressToJob(nextJob, bufferedProgress);
        }

        const bufferedFinished = pendingUploadFinished.get(started.job_id);
        if (bufferedFinished) {
          pendingUploadFinished.delete(started.job_id);
          nextJob = applyUploadFinishedToJob(
            nextJob,
            bufferedFinished,
            get().uploadModalOpen,
          );
        }

        set((state) => ({
          uploadJobs: {
            ...state.uploadJobs,
            [started.job_id]: nextJob,
          },
          config: state.config
            ? {
                ...state.config,
                plugins: {
                  ...state.config.plugins,
                  last_plugin_id: resolvedPluginId,
                },
              }
            : state.config,
        }));

        if (bufferedFinished && !get().uploadModalOpen) {
          if (nextJob.status === 'completed') {
            pushToastImpl(
              'success',
              nextJob.message || `${nextJob.file_name} 上传完成`,
            );
          } else if (nextJob.status === 'error') {
            pushToastImpl(
              'error',
              nextJob.message || `${nextJob.file_name} 上传失败`,
            );
          }
        }

        return started;
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '启动上传任务失败'));
        return null;
      }
    },

    cancelUpload: async (jobId) => {
      if (!jobId) {
        return;
      }
      try {
        await ipc.cancelUpload(jobId);
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '取消上传失败'));
      }
    },

    dismissUploadJob: (jobId) => {
      pendingUploadProgress.delete(jobId);
      pendingUploadFinished.delete(jobId);
      set((state) => {
        if (!(jobId in state.uploadJobs)) {
          return state;
        }
        const nextJobs = { ...state.uploadJobs };
        delete nextJobs[jobId];
        return { uploadJobs: nextJobs };
      });
    },

    handleUploadProgress: (progress) => {
      const currentJob = get().uploadJobs[progress.job_id];
      if (!currentJob) {
        if (!pendingUploadFinished.has(progress.job_id)) {
          setBoundedMap(
            pendingUploadProgress,
            progress.job_id,
            progress,
            MAX_BUFFERED_UPLOAD_JOBS,
          );
        }
        return;
      }
      if (currentJob.status !== 'running') {
        return;
      }
      set((state) => {
        const latest = state.uploadJobs[progress.job_id];
        if (!latest || latest.status !== 'running') {
          return state;
        }
        return {
          uploadJobs: {
            ...state.uploadJobs,
            [progress.job_id]: applyUploadProgressToJob(latest, progress),
          },
        };
      });
    },

    handleUploadFinished: (finished) => {
      const currentJob = get().uploadJobs[finished.job_id];
      if (!currentJob) {
        pendingUploadProgress.delete(finished.job_id);
        setBoundedMap(
          pendingUploadFinished,
          finished.job_id,
          finished,
          MAX_BUFFERED_UPLOAD_JOBS,
        );
        return;
      }

      const uploadModalOpen = get().uploadModalOpen;
      const updated = applyUploadFinishedToJob(
        currentJob,
        finished,
        uploadModalOpen,
      );

      set((state) => {
        const latest = state.uploadJobs[finished.job_id];
        if (!latest) {
          return state;
        }
        return {
          uploadJobs: {
            ...state.uploadJobs,
            [finished.job_id]: applyUploadFinishedToJob(
              latest,
              finished,
              state.uploadModalOpen,
            ),
          },
        };
      });

      if (!uploadModalOpen) {
        if (updated.status === 'completed') {
          pushToastImpl(
            'success',
            updated.message || `${updated.file_name} 上传完成`,
          );
        } else if (updated.status === 'error') {
          pushToastImpl(
            'error',
            updated.message || `${updated.file_name} 上传失败`,
          );
        }
      }
    },

    handlePluginQr: (event) => {
      set((state) => {
        if (event.event_type === 'qr') {
          return {
            activeQr: {
              ...event,
              status: event.status ?? 'waiting',
            },
          };
        }
        const prev = state.activeQr;
        const sameSession =
          prev !== null &&
          prev.plugin_id === event.plugin_id &&
          (!prev.session_id ||
            !event.session_id ||
            prev.session_id === event.session_id);
        if (!event.qr_content && !sameSession) {
          return state;
        }
        return {
          activeQr: {
            session_id: event.session_id || prev?.session_id || '',
            plugin_id: event.plugin_id,
            event_type: event.event_type,
            qr_content:
              event.qr_content ?? (sameSession ? prev.qr_content : null),
            status: event.status ?? (sameSession ? prev.status : null),
            hint: event.hint ?? (sameSession ? prev.hint : null),
            expires_in_sec:
              event.expires_in_sec ??
              (sameSession ? prev.expires_in_sec : null),
            message: event.message ?? (sameSession ? prev.message : null),
          },
        };
      });
    },

    setCloseConfirmOpen: (open, activeCount) => {
      set((state) => {
        if (!open) {
          return {
            closeConfirmOpen: false,
            closeConfirmActiveCount: 0,
          };
        }
        const computedActive =
          typeof activeCount === 'number' && Number.isFinite(activeCount)
            ? activeCount
            : Object.values(state.uploadJobs).filter(
                (j) => j.status === 'running',
              ).length;
        return {
          closeConfirmOpen: true,
          closeConfirmActiveCount: Math.max(1, computedActive),
        };
      });
    },

    confirmForceExit: async () => {
      set({
        closeConfirmOpen: false,
        closeConfirmActiveCount: 0,
      });
      try {
        await ipc.confirmExitCancelUploads();
      } catch (err) {
        pushToastImpl('error', errorMessage(err, '退出并取消上传失败'));
      }
    },
  };
});
