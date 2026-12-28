import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AppConfig,
  BootstrapState,
  DiscoveredPlugin,
  MatchClip,
  MatchManifest,
  PluginManifest,
} from '@/types/ipc';

const ipcMock = vi.hoisted(() => ({
  getBootstrapState: vi.fn(),
  saveAppConfig: vi.fn(),
  copyWatermarkToPortable: vi.fn(),
  listMatches: vi.fn(),
  updateClip: vi.fn(),
  applyRetainWindow: vi.fn(),
  deleteClip: vi.fn(),
  deleteMatch: vi.fn(),
  getMontageDraft: vi.fn(),
  saveMontageDraft: vi.fn(),
  startExport: vi.fn(),
  cancelExport: vi.fn(),
  listExportedVideos: vi.fn(),
  getStorageStats: vi.fn(),
  openFolder: vi.fn(),
  toggleManualRecording: vi.fn(),
  triggerManualMark: vi.fn(),
  listPlugins: vi.fn(),
  pluginAuthStatus: vi.fn(),
  pluginAuthLogin: vi.fn(),
  cancelPluginAuth: vi.fn(),
  pluginAuthLogout: vi.fn(),
  startUpload: vi.fn(),
  cancelUpload: vi.fn(),
  getExportMeta: vi.fn(),
  confirmExitCancelUploads: vi.fn(),
  openExternalUrl: vi.fn(),
  pickDirectory: vi.fn(),
  pickImageFile: vi.fn(),
  subscribeEvents: vi.fn(),
}));

vi.mock('@/lib/ipc', () => ({
  ipc: ipcMock,
  isTauriRuntime: () => false,
  joinPath: (...parts: string[]) => parts.join('/'),
  toAssetUrl: (p: string) => p,
}));

import {
  getSelectedSummary,
  INITIAL_STORE_STATE,
  useAppStore,
} from '@/store/useAppStore';

function makeConfig(): AppConfig {
  return {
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
    plugins: {
      ephemeral_auth_on_exit: false,
      last_plugin_id: null,
    },
  };
}

function makePluginManifest(
  overrides: Partial<PluginManifest> = {},
): PluginManifest {
  return {
    api_version: 1,
    id: 'pan115',
    name: '115 网盘',
    version: '0.2.0',
    category: 'cloud_drive',
    description: '扫码直连 115 网盘',
    runtime: 'native',
    entry: {
      windows: 'pan115-uploader.exe',
      unix: 'pan115-uploader',
    },
    args: [],
    auth: {
      mode: 'qr_or_cookie',
      login_fields: [],
    },
    upload_fields: [],
    capabilities: {
      supports_progress: true,
      supports_cancel: true,
    },
    ...overrides,
  };
}

function makeDiscoveredPlugin(
  overrides: Partial<PluginManifest> = {},
): DiscoveredPlugin {
  const manifest = makePluginManifest(overrides);
  return {
    manifest,
    dir: `/app/plugins/${manifest.id}`,
    entry_path: `/app/plugins/${manifest.id}/${manifest.entry.unix ?? 'plugin'}`,
  };
}

function makeClip(overrides: Partial<MatchClip> = {}): MatchClip {
  return {
    id: 'clip_01',
    file: 'clip_01.mp4',
    match_start_sec: 270,
    match_end_sec: 328,
    duration_sec: 58,
    trim_start_sec: 15,
    trim_end_sec: 53,
    selected: true,
    favorite: false,
    events: [
      {
        id: 'evt_1',
        event_type: 'knockout',
        match_time_sec: 300,
        offset_in_clip_sec: 30,
        actor: 'PlayerA',
        target: 'EnemyB',
        self_inflicted: false,
      },
    ],
    ...overrides,
  };
}

function makeMatch(overrides: Partial<MatchManifest> = {}): MatchManifest {
  return {
    schema_version: 1,
    match_id: 'match-1',
    folder_name: '2026-12-28_20-15-30_Erangel_4K_#3',
    started_at_ms: 1798460130000,
    map_raw: 'Baltic_Main',
    map_name: 'Erangel',
    mode: 'squad-fpp',
    player_name: 'PlayerA',
    kills: 4,
    rank: 3,
    match_duration_sec: 1660,
    clips: [makeClip()],
    ...overrides,
  };
}

function makeBootstrapState(
  overrides: Partial<BootstrapState> = {},
): BootstrapState {
  return {
    app_display_version: 'alpha0.2',
    app_semver: '0.2.0-alpha.2',
    config: makeConfig(),
    paths: {
      app_root: '/app',
      cache_dir: '/app/cache',
      clips_dir: '/app/clips',
      export_dir: '/app/exports',
      plugins_dir: '/app/plugins',
      demos_dir: '/demos',
      watermark_image: null,
    },
    warnings: [],
    matches: [],
    montage_draft: { schema_version: 1, items: [] },
    storage_stats: {
      cache_bytes: 0,
      clips_bytes: 420 * 1024 * 1024,
      exports_bytes: 0,
    },
    obs_state: { state: 'idle' },
    ...overrides,
  };
}

describe('useAppStore', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    ipcMock.listPlugins.mockResolvedValue({ plugins: [], warnings: [] });
    useAppStore.setState({
      ...INITIAL_STORE_STATE,
      montageDraft: { schema_version: 1, items: [] },
      storageStats: { cache_bytes: 0, clips_bytes: 0, exports_bytes: 0 },
      obsState: { state: 'disconnected' },
      matches: [],
      exportedVideos: [],
      toasts: [],
      plugins: [],
      pluginWarnings: [],
      pluginAuth: {},
      uploadJobs: {},
      uploadModalOpen: false,
      uploadTargetPath: null,
      uploadTargetMeta: null,
      activeQr: null,
      closeConfirmOpen: false,
      closeConfirmActiveCount: 0,
    });
  });

  it('bootstrap_selects_newest_match_and_first_clip', async () => {
    const olderMatch = makeMatch({
      match_id: 'match-older',
      folder_name: '2026-12-28_19-10-00_Taego_2K_#12',
      started_at_ms: 1798456200000,
      map_name: 'Taego',
      kills: 2,
      rank: 12,
      clips: [makeClip({ id: 'clip_old_1', match_start_sec: 100, trim_start_sec: 5 })],
    });
    const newestMatch = makeMatch({
      match_id: 'match-newest',
      folder_name: '2026-12-28_20-15-30_Erangel_4K_#3',
      started_at_ms: 1798460130000,
      map_name: 'Erangel',
      clips: [
        makeClip({ id: 'clip_01', match_start_sec: 270, trim_start_sec: 15, trim_end_sec: 53 }),
        makeClip({ id: 'clip_02', file: 'clip_02.mp4', match_start_sec: 600, match_end_sec: 650, duration_sec: 50, trim_start_sec: 10, trim_end_sec: 40 }),
      ],
    });

    // Pass unsorted order to verify bootstrap sorts newest first
    ipcMock.getBootstrapState.mockResolvedValue(
      makeBootstrapState({
        matches: [olderMatch, newestMatch],
        warnings: ['自定义目录不存在，已回退至 ./clips'],
      }),
    );

    await useAppStore.getState().bootstrap();

    const state = useAppStore.getState();
    expect(state.initialized).toBe(true);
    expect(state.loading).toBe(false);
    expect(state.appDisplayVersion).toBe('alpha0.2');
    expect(state.matches.map((m) => m.folder_name)).toEqual([
      newestMatch.folder_name,
      olderMatch.folder_name,
    ]);
    expect(state.activeMatchFolder).toBe(newestMatch.folder_name);
    expect(state.activeClipId).toBe('clip_01');
    expect(state.playheadMatchSec).toBe(285); // 270 + 15
    expect(state.toasts).toHaveLength(1);
    expect(state.toasts[0]?.level).toBe('warning');
  });

  it('match_processed_event_prepends_new_match_without_duplicating', async () => {
    const existingMatch = makeMatch({
      match_id: 'match-existing',
      folder_name: '2026-12-28_19-42-00_Taego_2K_#12',
      started_at_ms: 1798458120000,
      map_name: 'Taego',
    });

    ipcMock.getBootstrapState.mockResolvedValue(
      makeBootstrapState({ matches: [existingMatch] }),
    );
    await useAppStore.getState().bootstrap();

    const incomingMatch = makeMatch({
      match_id: 'match-new',
      folder_name: '2026-12-28_20-30-00_Rondo_6K_#1',
      started_at_ms: 1798461000000,
      map_name: 'Rondo',
      kills: 6,
      rank: 1,
    });

    useAppStore.getState().handleMatchProcessed(incomingMatch);
    expect(useAppStore.getState().matches).toHaveLength(2);
    expect(useAppStore.getState().matches[0]?.folder_name).toBe(
      incomingMatch.folder_name,
    );
    // Does not hijack currently viewed match when one is already selected
    expect(useAppStore.getState().activeMatchFolder).toBe(
      existingMatch.folder_name,
    );

    // Re-emitting the same match folder replaces in-place without duplicating
    const refreshedIncoming = { ...incomingMatch, kills: 7 };
    useAppStore.getState().handleMatchProcessed(refreshedIncoming);
    expect(useAppStore.getState().matches).toHaveLength(2);
    expect(useAppStore.getState().matches[0]?.kills).toBe(7);
  });

  it('toggle_clip_selected_updates_selected_count_and_total_trimmed_duration', async () => {
    const match = makeMatch({
      clips: [
        makeClip({
          id: 'clip_01',
          trim_start_sec: 15,
          trim_end_sec: 53, // 38s
          selected: true,
        }),
        makeClip({
          id: 'clip_02',
          file: 'clip_02.mp4',
          match_start_sec: 600,
          match_end_sec: 650,
          duration_sec: 50,
          trim_start_sec: 10,
          trim_end_sec: 40, // 30s
          selected: true,
        }),
      ],
    });

    ipcMock.getBootstrapState.mockResolvedValue(
      makeBootstrapState({ matches: [match] }),
    );
    await useAppStore.getState().bootstrap();

    const getActiveMatch = () => {
      const s = useAppStore.getState();
      return s.matches.find((m) => m.folder_name === s.activeMatchFolder) ?? null;
    };

    expect(getSelectedSummary(getActiveMatch())).toEqual({
      count: 2,
      totalSec: 68,
    });

    const updatedAfterUncheck: MatchManifest = {
      ...match,
      clips: match.clips.map((c) =>
        c.id === 'clip_02' ? { ...c, selected: false } : c,
      ),
    };
    ipcMock.updateClip.mockResolvedValueOnce(updatedAfterUncheck);

    await useAppStore.getState().toggleClipSelected(match.folder_name, 'clip_02');

    expect(ipcMock.updateClip).toHaveBeenCalledWith({
      matchFolder: match.folder_name,
      clipId: 'clip_02',
      selected: false,
    });
    expect(getSelectedSummary(getActiveMatch())).toEqual({
      count: 1,
      totalSec: 38,
    });

    // Re-selecting clip_02 restores both count and trimmed duration
    ipcMock.updateClip.mockResolvedValueOnce(match);
    await useAppStore.getState().toggleClipSelected(match.folder_name, 'clip_02');
    expect(getSelectedSummary(getActiveMatch())).toEqual({
      count: 2,
      totalSec: 68,
    });
  });

  it('delete_last_clip_removes_match_and_selects_next', async () => {
    const newestMatch = makeMatch({
      match_id: 'match-newest',
      folder_name: '2026-12-28_20-15-30_Erangel_4K_#3',
      started_at_ms: 1798460130000,
      clips: [makeClip({ id: 'clip_01' })],
    });
    const nextMatch = makeMatch({
      match_id: 'match-older',
      folder_name: '2026-12-28_19-42-00_Taego_2K_#12',
      started_at_ms: 1798458120000,
      map_name: 'Taego',
      clips: [
        makeClip({
          id: 'clip_taego_1',
          match_start_sec: 420,
          match_end_sec: 470,
          duration_sec: 50,
          trim_start_sec: 12,
          trim_end_sec: 42,
        }),
      ],
    });

    ipcMock.getBootstrapState.mockResolvedValue(
      makeBootstrapState({
        matches: [newestMatch, nextMatch],
        montage_draft: {
          schema_version: 1,
          items: [
            {
              id: 'm_1',
              match_folder: newestMatch.folder_name,
              clip_id: 'clip_01',
              trim_start_sec: 15,
              trim_end_sec: 53,
            },
          ],
        },
      }),
    );
    await useAppStore.getState().bootstrap();

    // Backend returns null when deleting the last clip also removes the match folder
    ipcMock.deleteClip.mockResolvedValueOnce(null);

    await useAppStore.getState().deleteClip(newestMatch.folder_name, 'clip_01');

    const state = useAppStore.getState();
    expect(ipcMock.deleteClip).toHaveBeenCalledWith(
      newestMatch.folder_name,
      'clip_01',
    );
    expect(state.matches).toHaveLength(1);
    expect(state.matches[0]?.folder_name).toBe(nextMatch.folder_name);
    expect(state.activeMatchFolder).toBe(nextMatch.folder_name);
    expect(state.activeClipId).toBe('clip_taego_1');
    expect(state.playheadMatchSec).toBe(432); // 420 + 12
    expect(state.montageDraft.items).toHaveLength(0);

    // Deleting the remaining match's last clip leaves empty selection cleanly
    ipcMock.deleteClip.mockResolvedValueOnce(null);
    await useAppStore.getState().deleteClip(nextMatch.folder_name, 'clip_taego_1');
    expect(useAppStore.getState().matches).toHaveLength(0);
    expect(useAppStore.getState().activeMatchFolder).toBeNull();
    expect(useAppStore.getState().activeClipId).toBeNull();
  });

  it('montage_actions_persist_draft_without_calling_update_clip', async () => {
    const match = makeMatch();
    ipcMock.getBootstrapState.mockResolvedValue(
      makeBootstrapState({ matches: [match] }),
    );
    await useAppStore.getState().bootstrap();

    ipcMock.saveMontageDraft.mockResolvedValue(undefined);
    await useAppStore.getState().addToMontage(match.folder_name, match.clips[0]);

    expect(ipcMock.saveMontageDraft).toHaveBeenCalledTimes(1);
    expect(ipcMock.updateClip).not.toHaveBeenCalled();

    const draft = useAppStore.getState().montageDraft;
    expect(draft.items).toHaveLength(1);
    expect(draft.items[0]?.match_folder).toBe(match.folder_name);
    expect(draft.items[0]?.clip_id).toBe('clip_01');
    expect(draft.items[0]?.trim_start_sec).toBe(15);
    expect(draft.items[0]?.trim_end_sec).toBe(53);
  });

  it('export_job_progress_and_finish_lifecycle_refreshes_exports', async () => {
    ipcMock.startExport.mockResolvedValueOnce({
      job_id: 'job_42',
      output_path: '/app/exports/PUBGAutoRec_2026-12-28_Erangel.mp4',
    });
    ipcMock.listExportedVideos.mockResolvedValueOnce([
      {
        file_name: 'PUBGAutoRec_2026-12-28_Erangel.mp4',
        full_path: '/app/exports/PUBGAutoRec_2026-12-28_Erangel.mp4',
        size_bytes: 12_345_678,
        modified_ms: 1798462000000,
      },
    ]);
    ipcMock.getStorageStats.mockResolvedValueOnce({
      cache_bytes: 0,
      clips_bytes: 100,
      exports_bytes: 12_345_678,
    });

    await useAppStore.getState().startExport('Erangel', [
      {
        match_folder: '2026-12-28_20-15-30_Erangel_4K_#3',
        clip_id: 'clip_01',
        trim_start_sec: 15,
        trim_end_sec: 53,
      },
    ]);

    expect(useAppStore.getState().exportJob).toMatchObject({
      job_id: 'job_42',
      label: 'Erangel',
      status: 'running',
      percent: 0,
      total_sec: 38,
    });

    useAppStore.getState().handleExportProgress({
      job_id: 'job_42',
      percent: 50,
      out_time_sec: 19,
      total_sec: 38,
    });
    expect(useAppStore.getState().exportJob?.percent).toBe(50);

    useAppStore.getState().handleExportFinished({
      job_id: 'job_42',
      output_path: '/app/exports/PUBGAutoRec_2026-12-28_Erangel.mp4',
      success: true,
      cancelled: false,
      error: null,
    });
    expect(useAppStore.getState().exportJob?.status).toBe('completed');
    expect(useAppStore.getState().exportJob?.percent).toBe(100);

    // Flush microtasks for background exportedVideos / storageStats refresh
    await Promise.resolve();
    await Promise.resolve();
    expect(useAppStore.getState().exportedVideos).toHaveLength(1);
    expect(useAppStore.getState().storageStats.exports_bytes).toBe(12_345_678);

    useAppStore.getState().dismissExportModal();
    expect(useAppStore.getState().exportJob).toBeNull();
  });

  it('buffers_early_export_progress_and_finished_events_before_startExport_resolves', async () => {
    // Case 1: immediate failure event fires before ipc.startExport resolves
    let resolveFailStart!: (val: { job_id: string; output_path: string }) => void;
    ipcMock.startExport.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveFailStart = resolve;
        }),
    );

    const failPromise = useAppStore.getState().startExport('Erangel', [
      {
        match_folder: '2026-12-28_20-15-30_Erangel_4K_#3',
        clip_id: 'clip_01',
        trim_start_sec: 10,
        trim_end_sec: 30,
      },
    ]);

    useAppStore.getState().handleExportFinished({
      job_id: 'job_fast_fail',
      output_path: null,
      success: false,
      cancelled: false,
      error: 'ffmpeg binary not found',
    });

    resolveFailStart({
      job_id: 'job_fast_fail',
      output_path: '/app/exports/fail.mp4',
    });
    await failPromise;

    expect(useAppStore.getState().exportJob).toMatchObject({
      job_id: 'job_fast_fail',
      status: 'error',
      error: 'ffmpeg binary not found',
    });
    useAppStore.getState().dismissExportModal();

    // Case 2: fast success event fires before ipc.startExport resolves -> refreshes exports & stats
    let resolveOkStart!: (val: { job_id: string; output_path: string }) => void;
    ipcMock.startExport.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveOkStart = resolve;
        }),
    );
    ipcMock.listExportedVideos.mockResolvedValueOnce([
      {
        file_name: 'fast.mp4',
        full_path: '/app/exports/fast.mp4',
        size_bytes: 555_000,
        modified_ms: 1798463000000,
      },
    ]);
    ipcMock.getStorageStats.mockResolvedValueOnce({
      cache_bytes: 0,
      clips_bytes: 200,
      exports_bytes: 555_000,
    });

    const okPromise = useAppStore.getState().startExport('Fast', [
      {
        match_folder: '2026-12-28_20-15-30_Erangel_4K_#3',
        clip_id: 'clip_01',
        trim_start_sec: 0,
        trim_end_sec: 10,
      },
    ]);

    useAppStore.getState().handleExportProgress({
      job_id: 'job_fast_ok',
      percent: 60,
      out_time_sec: 6,
      total_sec: 10,
    });
    useAppStore.getState().handleExportFinished({
      job_id: 'job_fast_ok',
      output_path: '/app/exports/fast.mp4',
      success: true,
      cancelled: false,
      error: null,
    });

    resolveOkStart({
      job_id: 'job_fast_ok',
      output_path: '/app/exports/fast.mp4',
    });
    await okPromise;
    await Promise.resolve();
    await Promise.resolve();

    expect(useAppStore.getState().exportJob).toMatchObject({
      job_id: 'job_fast_ok',
      status: 'completed',
      percent: 100,
      output_path: '/app/exports/fast.mp4',
    });
    expect(useAppStore.getState().exportedVideos).toHaveLength(1);
    expect(useAppStore.getState().storageStats.exports_bytes).toBe(555_000);
    useAppStore.getState().dismissExportModal();

    // Case 3: early progress event before ipc.startExport resolves preserves initial progress
    let resolveProgStart!: (val: { job_id: string; output_path: string }) => void;
    ipcMock.startExport.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveProgStart = resolve;
        }),
    );

    const progPromise = useAppStore.getState().startExport('Prog', [
      {
        match_folder: '2026-12-28_20-15-30_Erangel_4K_#3',
        clip_id: 'clip_01',
        trim_start_sec: 0,
        trim_end_sec: 20,
      },
    ]);

    useAppStore.getState().handleExportProgress({
      job_id: 'job_early_prog',
      percent: 35,
      out_time_sec: 7,
      total_sec: 20,
    });

    resolveProgStart({
      job_id: 'job_early_prog',
      output_path: '/app/exports/prog.mp4',
    });
    await progPromise;

    expect(useAppStore.getState().exportJob).toMatchObject({
      job_id: 'job_early_prog',
      status: 'running',
      percent: 35,
      out_time_sec: 7,
      total_sec: 20,
    });
  });

  it('saveConfig_reloads_stale_library_montage_exports_and_stats_when_dirs_change', async () => {
    const oldMatch = makeMatch({
      folder_name: '2026-12-28_20-15-30_Erangel_4K_#3',
    });
    ipcMock.getBootstrapState.mockResolvedValueOnce(
      makeBootstrapState({
        matches: [oldMatch],
        montage_draft: {
          schema_version: 1,
          items: [
            {
              id: 'old_m1',
              match_folder: oldMatch.folder_name,
              clip_id: 'clip_01',
              trim_start_sec: 15,
              trim_end_sec: 53,
            },
          ],
        },
      }),
    );
    await useAppStore.getState().bootstrap();

    const newMatch = makeMatch({
      match_id: 'match-d-drive',
      folder_name: '2026-12-28_21-00-00_Rondo_5K_#1',
      map_name: 'Rondo',
      started_at_ms: 1798462800000,
      clips: [
        makeClip({
          id: 'clip_rondo_1',
          match_start_sec: 120,
          trim_start_sec: 10,
          trim_end_sec: 45,
        }),
      ],
    });
    const updatedCfg: AppConfig = {
      ...makeConfig(),
      clips_dir: 'D:/PUBG/clips',
      export_dir: 'D:/PUBG/exports',
    };

    ipcMock.saveAppConfig.mockResolvedValueOnce({
      config: updatedCfg,
      paths: {
        app_root: '/app',
        cache_dir: '/app/cache',
        clips_dir: 'D:/PUBG/clips',
        export_dir: 'D:/PUBG/exports',
        plugins_dir: '/app/plugins',
        demos_dir: '/demos',
        watermark_image: null,
      },
      warnings: [],
    });
    ipcMock.listMatches.mockResolvedValueOnce([newMatch]);
    ipcMock.getMontageDraft.mockResolvedValueOnce({
      schema_version: 1,
      items: [],
    });
    ipcMock.listExportedVideos.mockResolvedValueOnce([
      {
        file_name: 'rondo.mp4',
        full_path: 'D:/PUBG/exports/rondo.mp4',
        size_bytes: 9_999_000,
        modified_ms: 1798462900000,
      },
    ]);
    ipcMock.getStorageStats.mockResolvedValueOnce({
      cache_bytes: 0,
      clips_bytes: 77_000_000,
      exports_bytes: 9_999_000,
    });

    await useAppStore.getState().saveConfig(updatedCfg);

    const state = useAppStore.getState();
    expect(ipcMock.listMatches).toHaveBeenCalledTimes(1);
    expect(ipcMock.getMontageDraft).toHaveBeenCalledTimes(1);
    expect(ipcMock.listExportedVideos).toHaveBeenCalledTimes(1);
    expect(ipcMock.getStorageStats).toHaveBeenCalledTimes(1);
    expect(state.matches).toEqual([newMatch]);
    expect(state.activeMatchFolder).toBe(newMatch.folder_name);
    expect(state.activeClipId).toBe('clip_rondo_1');
    expect(state.playheadMatchSec).toBe(130); // 120 + 10
    expect(state.montageDraft.items).toEqual([]);
    expect(state.exportedVideos).toHaveLength(1);
    expect(state.storageStats.clips_bytes).toBe(77_000_000);

    // Non-path config edit should NOT reload matches/exports/stats
    vi.clearAllMocks();
    const wmUpdatedCfg: AppConfig = {
      ...updatedCfg,
      watermark: { ...updatedCfg.watermark, enabled: true },
    };
    ipcMock.saveAppConfig.mockResolvedValueOnce({
      config: wmUpdatedCfg,
      paths: state.paths!,
      warnings: [],
    });

    await useAppStore.getState().saveConfig(wmUpdatedCfg);

    expect(ipcMock.listMatches).not.toHaveBeenCalled();
    expect(ipcMock.getMontageDraft).not.toHaveBeenCalled();
    expect(ipcMock.listExportedVideos).not.toHaveBeenCalled();
    expect(ipcMock.getStorageStats).not.toHaveBeenCalled();
  });

  it('background_upload_tracks_multiple_jobs_independently_and_survives_modal_close', async () => {
    ipcMock.getExportMeta.mockResolvedValueOnce({
      file_name: 'erangel.mp4',
      map_name: 'Erangel',
      kills: 4,
      rank: 3,
      label: 'Erangel',
      created_at_ms: 1798460130000,
    });
    ipcMock.startUpload
      .mockResolvedValueOnce({
        job_id: 'upload_1',
        plugin_id: 'pan115',
        file_path: 'D:\\PUBGAutoRec\\exports\\erangel.mp4',
      })
      .mockResolvedValueOnce({
        job_id: 'upload_2',
        plugin_id: 'bilibili',
        file_path: 'D:\\PUBGAutoRec\\exports\\taego.mp4',
      });
    ipcMock.cancelUpload.mockResolvedValueOnce(undefined);

    await useAppStore
      .getState()
      .openUploadModal('D:\\PUBGAutoRec\\exports\\erangel.mp4');
    expect(useAppStore.getState().uploadModalOpen).toBe(true);
    expect(useAppStore.getState().uploadTargetMeta?.map_name).toBe('Erangel');

    await useAppStore.getState().startUpload({
      plugin_id: 'pan115',
      file_path: 'D:\\PUBGAutoRec\\exports\\erangel.mp4',
      fields: { target_cid: '0' },
    });
    await useAppStore.getState().startUpload({
      plugin_id: 'bilibili',
      file_path: 'D:\\PUBGAutoRec\\exports\\taego.mp4',
      fields: { title: 'Taego 2杀' },
    });

    // Closing the modal sends both jobs to background without interrupting them
    useAppStore.getState().closeUploadModal();
    expect(useAppStore.getState().uploadModalOpen).toBe(false);
    expect(Object.keys(useAppStore.getState().uploadJobs)).toEqual([
      'upload_1',
      'upload_2',
    ]);

    useAppStore.getState().handleUploadProgress({
      job_id: 'upload_1',
      plugin_id: 'pan115',
      percent: 40,
      uploaded_bytes: 40_000_000,
      total_bytes: 100_000_000,
      speed_bps: 8_000_000,
      stage: 'hashing',
      message: '计算秒传校验中',
    });
    useAppStore.getState().handleUploadProgress({
      job_id: 'upload_2',
      plugin_id: 'bilibili',
      percent: 75,
      uploaded_bytes: 75_000_000,
      total_bytes: 100_000_000,
      speed_bps: 5_000_000,
      stage: 'uploading',
      message: '分片 3/4',
    });

    expect(useAppStore.getState().uploadJobs.upload_1).toMatchObject({
      file_name: 'erangel.mp4',
      percent: 40,
      stage: 'hashing',
      status: 'running',
    });
    expect(useAppStore.getState().uploadJobs.upload_2).toMatchObject({
      file_name: 'taego.mp4',
      percent: 75,
      stage: 'uploading',
      status: 'running',
    });

    // Job 1 completes in background -> marked unread; Job 2 keeps running independently
    useAppStore.getState().handleUploadFinished({
      job_id: 'upload_1',
      plugin_id: 'pan115',
      success: true,
      cancelled: false,
      url: 'https://115.com/?cid=0',
      error_code: null,
      message: '上传成功（秒传）',
    });

    expect(useAppStore.getState().uploadJobs.upload_1).toMatchObject({
      status: 'completed',
      percent: 100,
      url: 'https://115.com/?cid=0',
      unread: true,
    });
    expect(useAppStore.getState().uploadJobs.upload_2).toMatchObject({
      status: 'running',
      percent: 75,
      unread: false,
    });

    // Reopening UploadModal from TopBar pill clears unread badge
    await useAppStore.getState().openUploadModal(null);
    expect(useAppStore.getState().uploadModalOpen).toBe(true);
    expect(useAppStore.getState().uploadJobs.upload_1?.unread).toBe(false);

    // Cancelling job 2 invokes backend and updates status cleanly
    await useAppStore.getState().cancelUpload('upload_2');
    expect(ipcMock.cancelUpload).toHaveBeenCalledWith('upload_2');

    useAppStore.getState().handleUploadFinished({
      job_id: 'upload_2',
      plugin_id: 'bilibili',
      success: false,
      cancelled: true,
      url: null,
      error_code: 'cancelled',
      message: '已取消上传',
    });
    expect(useAppStore.getState().uploadJobs.upload_2?.status).toBe('cancelled');

    useAppStore.getState().dismissUploadJob('upload_1');
    expect(useAppStore.getState().uploadJobs.upload_1).toBeUndefined();
    expect(useAppStore.getState().uploadJobs.upload_2).toBeDefined();
  });

  it('close_confirm_needed_event_sets_closeConfirmOpen_and_confirmForceExit_invokes_backend', async () => {
    ipcMock.confirmExitCancelUploads.mockResolvedValueOnce(undefined);

    useAppStore.getState().setCloseConfirmOpen(true, 2);
    expect(useAppStore.getState().closeConfirmOpen).toBe(true);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(2);

    // Dismissing dialog resets count without calling backend
    useAppStore.getState().setCloseConfirmOpen(false);
    expect(useAppStore.getState().closeConfirmOpen).toBe(false);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(0);
    expect(ipcMock.confirmExitCancelUploads).not.toHaveBeenCalled();

    // Confirming exit closes dialog and calls confirm_exit_cancel_uploads
    useAppStore.getState().setCloseConfirmOpen(true, 1);
    await useAppStore.getState().confirmForceExit();
    expect(useAppStore.getState().closeConfirmOpen).toBe(false);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(0);
    expect(ipcMock.confirmExitCancelUploads).toHaveBeenCalledTimes(1);
  });

  it('buffers_early_upload_finished_before_startUpload_resolves', async () => {
    // Case 1: fast failure fires before ipc.startUpload resolves -> never stuck in running
    let resolveFailStart!: (val: {
      job_id: string;
      plugin_id: string;
      file_path: string;
    }) => void;
    ipcMock.startUpload.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveFailStart = resolve;
        }),
    );

    const failPromise = useAppStore.getState().startUpload({
      plugin_id: 'bilibili',
      file_path: '/app/exports/fail.mp4',
      fields: {},
    });

    useAppStore.getState().handleUploadFinished({
      job_id: 'up_fast_fail',
      plugin_id: 'bilibili',
      success: false,
      cancelled: false,
      url: null,
      error_code: 'auth_required',
      message: '请先扫码登录 B 站',
    });

    resolveFailStart({
      job_id: 'up_fast_fail',
      plugin_id: 'bilibili',
      file_path: '/app/exports/fail.mp4',
    });
    await failPromise;

    expect(useAppStore.getState().uploadJobs.up_fast_fail).toMatchObject({
      job_id: 'up_fast_fail',
      status: 'error',
      error_code: 'auth_required',
      message: '请先扫码登录 B 站',
    });

    // Case 2: fast success (e.g. douyin-assist / instant upload) arrives before startUpload resolves
    let resolveOkStart!: (val: {
      job_id: string;
      plugin_id: string;
      file_path: string;
    }) => void;
    ipcMock.startUpload.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveOkStart = resolve;
        }),
    );

    const okPromise = useAppStore.getState().startUpload({
      plugin_id: 'douyin-assist',
      file_path: '/app/exports/instant.mp4',
      fields: {},
    });

    useAppStore.getState().handleUploadProgress({
      job_id: 'up_fast_ok',
      plugin_id: 'douyin-assist',
      percent: 50,
      uploaded_bytes: 50,
      total_bytes: 100,
      speed_bps: 100,
      stage: 'finalizing',
      message: '准备打开浏览器',
    });
    useAppStore.getState().handleUploadFinished({
      job_id: 'up_fast_ok',
      plugin_id: 'douyin-assist',
      success: true,
      cancelled: false,
      url: 'https://creator.douyin.com/creator-micro/content/upload',
      error_code: null,
      message: '已复制标题并打开浏览器',
    });

    resolveOkStart({
      job_id: 'up_fast_ok',
      plugin_id: 'douyin-assist',
      file_path: '/app/exports/instant.mp4',
    });
    await okPromise;

    expect(useAppStore.getState().uploadJobs.up_fast_ok).toMatchObject({
      job_id: 'up_fast_ok',
      status: 'completed',
      percent: 100,
      url: 'https://creator.douyin.com/creator-micro/content/upload',
    });

    // Case 3: early progress arrives before startUpload resolves -> initial progress preserved
    let resolveProgStart!: (val: {
      job_id: string;
      plugin_id: string;
      file_path: string;
    }) => void;
    ipcMock.startUpload.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveProgStart = resolve;
        }),
    );

    const progPromise = useAppStore.getState().startUpload({
      plugin_id: 'pan115',
      file_path: '/app/exports/prog.mp4',
      fields: {},
    });

    useAppStore.getState().handleUploadProgress({
      job_id: 'up_early_prog',
      plugin_id: 'pan115',
      percent: 33,
      uploaded_bytes: 33_000,
      total_bytes: 100_000,
      speed_bps: 11_000,
      stage: 'hashing',
      message: 'SHA1 校验中',
    });

    resolveProgStart({
      job_id: 'up_early_prog',
      plugin_id: 'pan115',
      file_path: '/app/exports/prog.mp4',
    });
    await progPromise;

    expect(useAppStore.getState().uploadJobs.up_early_prog).toMatchObject({
      job_id: 'up_early_prog',
      status: 'running',
      percent: 33,
      stage: 'hashing',
      uploaded_bytes: 33_000,
    });
  });

  it('bootstrap_refreshes_plugins_silently_without_toast_when_empty_or_failing', async () => {
    ipcMock.getBootstrapState.mockResolvedValueOnce(makeBootstrapState());
    ipcMock.listPlugins.mockRejectedValueOnce(new Error('plugins dir missing'));

    await useAppStore.getState().bootstrap();

    const state = useAppStore.getState();
    expect(state.initialized).toBe(true);
    expect(state.plugins).toEqual([]);
    expect(state.toasts).toHaveLength(0);
  });

  it('plugin_qr_status_preserves_qr_content_and_ephemeral_toggle_refreshes_auth', async () => {
    const pan115 = makeDiscoveredPlugin({ id: 'pan115' });
    const douyin = makeDiscoveredPlugin({
      id: 'douyin-assist',
      name: '抖音发布助手',
      category: 'assistant',
      auth: { mode: 'none', login_fields: [] },
    });

    ipcMock.getBootstrapState.mockResolvedValueOnce(makeBootstrapState());
    ipcMock.listPlugins.mockResolvedValueOnce({
      plugins: [pan115, douyin],
      warnings: [],
    });
    await useAppStore.getState().bootstrap();
    expect(useAppStore.getState().plugins.map((p) => p.id)).toEqual([
      'pan115',
      'douyin-assist',
    ]);

    // QR event followed by qr_status preserves qr_content and hint
    useAppStore.getState().handlePluginQr({
      session_id: 'sess_1',
      plugin_id: 'pan115',
      event_type: 'qr',
      qr_content: 'https://115.com/qr/abc',
      status: null,
      hint: '请使用 115 App 扫码',
      expires_in_sec: 120,
      message: null,
    });
    useAppStore.getState().handlePluginQr({
      session_id: 'sess_1',
      plugin_id: 'pan115',
      event_type: 'qr_status',
      qr_content: null,
      status: 'scanned',
      hint: null,
      expires_in_sec: null,
      message: '已扫码，请在手机确认',
    });

    expect(useAppStore.getState().activeQr).toMatchObject({
      session_id: 'sess_1',
      plugin_id: 'pan115',
      qr_content: 'https://115.com/qr/abc',
      hint: '请使用 115 App 扫码',
      status: 'scanned',
      message: '已扫码，请在手机确认',
    });

    // Switching ephemeral_auth_on_exit false -> true refreshes auth statuses for auth-enabled plugins
    useAppStore.setState({
      pluginAuth: {
        pan115: {
          plugin_id: 'pan115',
          logged_in: true,
          account_name: '115_user',
          message: 'ok',
        },
      },
    });
    const ephemeralCfg: AppConfig = {
      ...makeConfig(),
      plugins: { ephemeral_auth_on_exit: true, last_plugin_id: 'pan115' },
    };
    ipcMock.saveAppConfig.mockResolvedValueOnce({
      config: ephemeralCfg,
      paths: useAppStore.getState().paths!,
      warnings: [],
    });
    ipcMock.pluginAuthStatus.mockResolvedValueOnce({
      plugin_id: 'pan115',
      logged_in: false,
      account_name: null,
      message: '已切换为临时会话凭证',
    });

    await useAppStore.getState().saveConfig(ephemeralCfg);

    expect(ipcMock.pluginAuthStatus).toHaveBeenCalledTimes(1);
    expect(ipcMock.pluginAuthStatus).toHaveBeenCalledWith('pan115');
    expect(useAppStore.getState().pluginAuth.pan115?.logged_in).toBe(false);
    expect(useAppStore.getState().activeQr).toBeNull();

    // Switching ephemeral_auth_on_exit true -> false ALSO clears stale ephemeral auth & refreshes
    useAppStore.setState({
      pluginAuth: {
        pan115: {
          plugin_id: 'pan115',
          logged_in: true,
          account_name: 'ephemeral_temp_user',
          message: 'logged in temp session',
        },
      },
    });
    const persistentCfg: AppConfig = {
      ...ephemeralCfg,
      plugins: { ephemeral_auth_on_exit: false, last_plugin_id: 'pan115' },
    };
    ipcMock.saveAppConfig.mockResolvedValueOnce({
      config: persistentCfg,
      paths: useAppStore.getState().paths!,
      warnings: [],
    });
    ipcMock.pluginAuthStatus.mockResolvedValueOnce({
      plugin_id: 'pan115',
      logged_in: false,
      account_name: null,
      message: '未登录',
    });

    await useAppStore.getState().saveConfig(persistentCfg);

    expect(ipcMock.pluginAuthStatus).toHaveBeenCalledTimes(2);
    expect(ipcMock.pluginAuthStatus).toHaveBeenLastCalledWith('pan115');
    expect(useAppStore.getState().pluginAuth.pan115?.logged_in).toBe(false);
    expect(useAppStore.getState().pluginAuth.pan115?.account_name).toBeNull();
  });

  it('loginPlugin_ignores_superseded_resolution_and_orphan_qr_status_after_cancel', async () => {
    let resolveAttempt1!: (val: {
      plugin_id: string;
      logged_in: boolean;
      account_name: string | null;
      message: string | null;
    }) => void;
    let rejectAttempt2!: (err: Error) => void;
    let resolveAttempt3!: (val: {
      plugin_id: string;
      logged_in: boolean;
      account_name: string | null;
      message: string | null;
    }) => void;

    ipcMock.pluginAuthLogin
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveAttempt1 = resolve;
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise((_resolve, reject) => {
            rejectAttempt2 = reject;
          }),
      )
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveAttempt3 = resolve;
          }),
      );
    ipcMock.cancelPluginAuth.mockResolvedValue(undefined);

    // Attempt 1 starts and receives QR for sess_1
    const attempt1 = useAppStore.getState().loginPlugin('bilibili', {});
    useAppStore.getState().handlePluginQr({
      session_id: 'sess_1',
      plugin_id: 'bilibili',
      event_type: 'qr',
      qr_content: 'https://passport.bilibili.com/qr/1',
      status: 'waiting',
      hint: '请用 B 站 App 扫码',
      expires_in_sec: 180,
      message: null,
    });
    expect(useAppStore.getState().activeQr?.qr_content).toBe(
      'https://passport.bilibili.com/qr/1',
    );

    // User cancels -> activeQr clears to null
    await useAppStore.getState().cancelPluginLogin('bilibili');
    expect(useAppStore.getState().activeQr).toBeNull();

    // Ghost qr_status: "cancelled" arrives AFTER cancel cleared activeQr -> must be ignored
    useAppStore.getState().handlePluginQr({
      session_id: 'sess_1',
      plugin_id: 'bilibili',
      event_type: 'qr_status',
      qr_content: null,
      status: 'cancelled',
      hint: null,
      expires_in_sec: null,
      message: '已取消扫码',
    });
    expect(useAppStore.getState().activeQr).toBeNull();

    // User rapidly starts Attempt 2 and gets live QR sess_2
    const attempt2 = useAppStore.getState().loginPlugin('bilibili', {});
    useAppStore.getState().handlePluginQr({
      session_id: 'sess_2',
      plugin_id: 'bilibili',
      event_type: 'qr',
      qr_content: 'https://passport.bilibili.com/qr/2',
      status: 'waiting',
      hint: '请用 B 站 App 扫码',
      expires_in_sec: 180,
      message: null,
    });

    // Late qr_status from sess_1 (different session_id) must NOT clobber sess_2
    useAppStore.getState().handlePluginQr({
      session_id: 'sess_1',
      plugin_id: 'bilibili',
      event_type: 'qr_status',
      qr_content: null,
      status: 'cancelled',
      hint: null,
      expires_in_sec: null,
      message: '已取消扫码',
    });
    expect(useAppStore.getState().activeQr).toMatchObject({
      session_id: 'sess_2',
      qr_content: 'https://passport.bilibili.com/qr/2',
      status: 'waiting',
    });

    // Superseded Attempt 1 resolves late -> must NOT wipe sess_2 activeQr, write pluginAuth, or toast
    resolveAttempt1({
      plugin_id: 'bilibili',
      logged_in: false,
      account_name: null,
      message: '扫码已取消',
    });
    const res1 = await attempt1;
    expect(res1).toBeNull();
    expect(useAppStore.getState().activeQr).toMatchObject({
      session_id: 'sess_2',
      qr_content: 'https://passport.bilibili.com/qr/2',
    });
    expect(useAppStore.getState().pluginAuth.bilibili).toBeUndefined();
    expect(useAppStore.getState().toasts).toHaveLength(0);

    // Start Attempt 3 superseding Attempt 2, then reject Attempt 2 -> must NOT wipe sess_3 or error toast
    const attempt3 = useAppStore.getState().loginPlugin('bilibili', {});
    useAppStore.getState().handlePluginQr({
      session_id: 'sess_3',
      plugin_id: 'bilibili',
      event_type: 'qr',
      qr_content: 'https://passport.bilibili.com/qr/3',
      status: 'waiting',
      hint: '请用 B 站 App 扫码',
      expires_in_sec: 180,
      message: null,
    });

    rejectAttempt2(new Error('old subprocess terminated'));
    const res2 = await attempt2;
    expect(res2).toBeNull();
    expect(useAppStore.getState().activeQr?.session_id).toBe('sess_3');
    expect(useAppStore.getState().toasts).toHaveLength(0);

    // Current Attempt 3 succeeds cleanly
    resolveAttempt3({
      plugin_id: 'bilibili',
      logged_in: true,
      account_name: 'UP主测试',
      message: '绑定成功',
    });
    const res3 = await attempt3;
    expect(res3?.logged_in).toBe(true);
    expect(useAppStore.getState().pluginAuth.bilibili?.account_name).toBe(
      'UP主测试',
    );
    expect(useAppStore.getState().activeQr).toBeNull();
    expect(useAppStore.getState().toasts).toHaveLength(1);
    expect(useAppStore.getState().toasts[0]?.level).toBe('success');
  });

  it('renderUploadTemplate_replaces_placeholders_and_falls_back_cleanly', async () => {
    const actualIpc = await vi.importActual<typeof import('@/lib/ipc')>(
      '@/lib/ipc',
    );
    const { renderUploadTemplate } = actualIpc;

    const withMeta = renderUploadTemplate(
      '{{map}} {{kills}}杀 #{{rank}} - {{filename}} ({{title}})',
      {
        file_name: 'clip.mp4',
        map_name: 'Erangel',
        kills: 4,
        rank: 3,
        label: 'Erangel 吃鸡局',
        created_at_ms: new Date(2026, 11, 28, 12, 0, 0).getTime(),
      },
      'D:\\PUBGAutoRec\\exports\\clip.mp4',
    );
    expect(withMeta).toBe('Erangel 4杀 #3 - clip.mp4 (Erangel 吃鸡局)');

    const withZeroKills = renderUploadTemplate(
      'PUBG {{map}} {{kills}}杀 {{date}}',
      {
        file_name: 'zero.mp4',
        map_name: 'Taego',
        kills: 0,
        rank: 15,
        label: 'Taego',
        created_at_ms: new Date(2026, 11, 28, 12, 0, 0).getTime(),
      },
      'zero.mp4',
    );
    expect(withZeroKills).toBe('PUBG Taego 0杀 2026-12-28');

    // Real bilibili & douyin-assist templates with meta = null must have zero dangling 杀 / # / -
    expect(
      renderUploadTemplate('PUBG {{map}} {{kills}}杀下饭/高光实录', null, 'clip.mp4'),
    ).toBe('PUBG 下饭/高光实录');
    expect(
      renderUploadTemplate(
        'PUBGAutoRec 本地录制导出 - {{map}} {{kills}}杀',
        null,
        'clip.mp4',
      ),
    ).toBe('PUBGAutoRec 本地录制导出');
    expect(
      renderUploadTemplate('{{map}} {{kills}}杀实战/下饭时刻', null, 'clip.mp4'),
    ).toBe('实战/下饭时刻');
    expect(
      renderUploadTemplate(
        '{{map}} {{kills}}杀 #{{rank}} - {{filename}}',
        null,
        'D:\\exports\\my_clip.mp4',
      ),
    ).toBe('my_clip.mp4');

    // Cross-match montage (map_name: null, kills: null, label set) keeps clean label without dangling 杀
    expect(
      renderUploadTemplate(
        'PUBGAutoRec 本地录制导出 - {{map}} {{kills}}杀',
        {
          file_name: 'montage.mp4',
          map_name: null,
          kills: null,
          rank: null,
          label: '多局合集',
          created_at_ms: new Date(2026, 11, 28, 12, 0, 0).getTime(),
        },
        'montage.mp4',
      ),
    ).toBe('PUBGAutoRec 本地录制导出 - 多局合集');

    const withoutMeta = renderUploadTemplate(
      '{{map}} {{kills}} {{rank}} {{unknown_var}} - {{filename}}',
      null,
      'D:\\exports\\my_clip.mp4',
    );
    expect(withoutMeta).not.toContain('{{');
    expect(withoutMeta).not.toContain('}}');
    expect(withoutMeta).toBe('my_clip.mp4');

    const onlyEmptyVars = renderUploadTemplate('{{map}}', null, 'fallback_clip.mp4');
    expect(onlyEmptyVars).toBe('fallback_clip');
  });
});
