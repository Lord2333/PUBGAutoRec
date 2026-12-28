import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AppConfig,
  BootstrapState,
  MatchClip,
  MatchManifest,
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
    app_display_version: 'alpha0.1',
    app_semver: '0.1.0-alpha.1',
    config: makeConfig(),
    paths: {
      app_root: '/app',
      cache_dir: '/app/cache',
      clips_dir: '/app/clips',
      export_dir: '/app/exports',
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
    useAppStore.setState({
      ...INITIAL_STORE_STATE,
      montageDraft: { schema_version: 1, items: [] },
      storageStats: { cache_bytes: 0, clips_bytes: 0, exports_bytes: 0 },
      obsState: { state: 'disconnected' },
      matches: [],
      exportedVideos: [],
      toasts: [],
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
    expect(state.appDisplayVersion).toBe('alpha0.1');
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
});
