import { beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AppConfig,
  BootstrapState,
  DiscoveredPlugin,
  GpuDiagnostics,
  MatchClip,
  MatchManifest,
  PluginManifest,
  PubgReplayCheckResult,
  RoughCutJobRecord,
  UpdateCheckResult,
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
  checkPubgStatus: vi.fn(),
  checkPubgReplaySetting: vi.fn(),
  listObsAudioDevices: vi.fn(),
  retryRoughCut: vi.fn(),
  dismissRoughCutJob: vi.fn(),
  checkForUpdates: vi.fn(),
  downloadAndApplyUpdate: vi.fn(),
  cancelUpdateDownload: vi.fn(),
  confirmAppExit: vi.fn(),
  getGpuDiagnostics: vi.fn(),
  setObsGpuPreference: vi.fn(),
  getDiagnosticSummary: vi.fn(),
  exportDiagnosticZip: vi.fn(),
  pickSaveZipPath: vi.fn(),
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

function makeRoughCutJob(
  overrides: Partial<RoughCutJobRecord> = {},
): RoughCutJobRecord {
  return {
    job_id: 'rc_job_1',
    label: 'Erangel 4K #3',
    map_name: 'Erangel',
    phase: 'queued',
    completed_clips: 0,
    total_clips: 5,
    message: '排队等待粗剪',
    cache_path: '/app/cache/raw_1.mp4',
    demo_dir: '/demos/match.replay',
    rec_start_ms: 1798460000000,
    manual_marks_ms: [],
    created_at_ms: 1798460100000,
    updated_at_ms: 1798460100000,
    ...overrides,
  };
}

function makeUpdateResult(
  overrides: Partial<UpdateCheckResult> = {},
): UpdateCheckResult {
  return {
    current_version: '0.4.0-alpha.4',
    has_update: true,
    can_auto_apply: true,
    latest_tag: 'alpha0.5',
    latest_version: '0.5.0-alpha.5',
    prerelease: true,
    published_at: '2026-12-30T00:00:00Z',
    notes: 'Fix stuff',
    release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.5',
    download_url:
      'https://github.com/Lord2333/PUBGAutoRec/releases/download/alpha0.5/PUBGAutoRec-alpha0.5-win-x64.exe',
    sha256: 'a'.repeat(64),
    size_bytes: 7_340_032,
    source_used: 'github',
    ...overrides,
  };
}

function makeBootstrapState(
  overrides: Partial<BootstrapState> = {},
): BootstrapState {
  return {
    app_display_version: 'alpha0.4',
    app_semver: '0.4.0-alpha.4',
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
    pubg_running: false,
    rough_cut_jobs: [],
    pubg_replay_check: null,
    available_update: null,
    gpu_diagnostics: null,
    diagnostic_summary: null,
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
      pubgRunning: false,
      roughCutJobs: [],
      pubgReplayCheck: null,
      pubgReplayModalOpen: false,
      availableUpdate: null,
      updateProgress: null,
      updateDownloading: false,
      updateChecking: false,
      obsAudioDevices: { desktop: [], mic: [] },
      exportAudioMode: 'all',
      gpuDiagnostics: null,
      diagnosticSummary: null,
      exportingDiagnostic: false,
      updatingGpuPreference: false,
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
      closeConfirmPayload: null,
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
    expect(state.appDisplayVersion).toBe('alpha0.4');
    expect(state.appSemver).toBe('0.4.0-alpha.4');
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
    ipcMock.confirmAppExit.mockResolvedValueOnce(undefined);

    useAppStore.getState().setCloseConfirmOpen(true, 2);
    expect(useAppStore.getState().closeConfirmOpen).toBe(true);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(2);
    expect(useAppStore.getState().closeConfirmPayload?.active_count).toBe(2);

    // Dismissing dialog resets count & payload without calling backend
    useAppStore.getState().setCloseConfirmOpen(false);
    expect(useAppStore.getState().closeConfirmOpen).toBe(false);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(0);
    expect(useAppStore.getState().closeConfirmPayload).toBeNull();
    expect(ipcMock.confirmAppExit).not.toHaveBeenCalled();

    // Confirming exit closes dialog and delegates to confirmAppExit('exit')
    useAppStore.getState().setCloseConfirmOpen(true, 1);
    await useAppStore.getState().confirmForceExit();
    expect(useAppStore.getState().closeConfirmOpen).toBe(false);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(0);
    expect(useAppStore.getState().closeConfirmPayload).toBeNull();
    expect(ipcMock.confirmAppExit).toHaveBeenCalledTimes(1);
    expect(ipcMock.confirmAppExit).toHaveBeenCalledWith('exit');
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

  it('hydrates alpha0.3 bootstrap fields, opens replay modal on auto_enabled/disabled_while_running, and upserts rough-cut queue jobs', async () => {
    const autoEnabledReplay: PubgReplayCheckResult = {
      status: 'auto_enabled',
      ini_path: 'C:\\Users\\NetCafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
      was_readonly_restored: true,
      message: '已自动开启 PUBG 回放（Demo）录制并恢复只读属性',
    };
    const failedJob = makeRoughCutJob({
      job_id: 'j1',
      phase: 'failed',
      completed_clips: 0,
      total_clips: 5,
      message: '上次粗剪中断，可点击重试',
      updated_at_ms: 1798460100000,
    });
    const updateInfo = makeUpdateResult();
    const cfg = {
      ...makeConfig(),
      default_export_audio_mode: 'exclude_mic' as const,
    };

    ipcMock.getBootstrapState.mockResolvedValueOnce(
      makeBootstrapState({
        config: cfg,
        pubg_running: true,
        pubg_replay_check: autoEnabledReplay,
        rough_cut_jobs: [failedJob],
        available_update: updateInfo,
      }),
    );

    await useAppStore.getState().bootstrap();

    const s = useAppStore.getState();
    expect(s.pubgRunning).toBe(true);
    expect(s.pubgReplayCheck).toEqual(autoEnabledReplay);
    expect(s.pubgReplayModalOpen).toBe(true);
    expect(s.roughCutJobs).toHaveLength(1);
    expect(s.availableUpdate?.has_update).toBe(true);
    expect(s.exportAudioMode).toBe('exclude_mic');

    // Upserting an existing job updates it in-place without duplicating
    s.handleRoughCutStatus({
      ...failedJob,
      phase: 'cutting',
      completed_clips: 2,
      total_clips: 5,
      updated_at_ms: 1798460200000,
    });
    expect(useAppStore.getState().roughCutJobs).toHaveLength(1);
    expect(useAppStore.getState().roughCutJobs[0]).toMatchObject({
      job_id: 'j1',
      phase: 'cutting',
      completed_clips: 2,
      total_clips: 5,
    });

    // Adding 24 more jobs sorts updated_at_ms descending and caps at 20
    for (let i = 2; i <= 25; i += 1) {
      useAppStore.getState().handleRoughCutStatus(
        makeRoughCutJob({
          job_id: `j${i}`,
          updated_at_ms: 1798460000000 + i * 1000,
        }),
      );
    }
    const capped = useAppStore.getState().roughCutJobs;
    expect(capped).toHaveLength(20);
    expect(capped[0]?.job_id).toBe('j1'); // updated_at_ms 1798460200000 is newest
    expect(capped[1]?.job_id).toBe('j25');
    expect(capped[19]?.job_id).toBe('j7');

    // Bootstrap with disabled_while_running opens modal; enabled keeps modal closed
    ipcMock.getBootstrapState.mockResolvedValueOnce(
      makeBootstrapState({
        pubg_running: true,
        pubg_replay_check: {
          status: 'disabled_while_running',
          ini_path: 'C:\\GameUserSettings.ini',
          was_readonly_restored: false,
          message: '检测到 PUBG 正在运行且回放已关闭',
        },
      }),
    );
    await useAppStore.getState().bootstrap();
    expect(useAppStore.getState().pubgReplayModalOpen).toBe(true);

    ipcMock.getBootstrapState.mockResolvedValueOnce(
      makeBootstrapState({
        pubg_running: false,
        pubg_replay_check: {
          status: 'enabled',
          ini_path: 'C:\\GameUserSettings.ini',
          was_readonly_restored: false,
          message: 'PUBG 回放已开启',
        },
      }),
    );
    await useAppStore.getState().bootstrap();
    expect(useAppStore.getState().pubgReplayModalOpen).toBe(false);
  });

  it('startExport_sends_audio_mode_from_override_store_and_request_overload', async () => {
    const seg = {
      match_folder: '2026-12-28_20-15-30_Erangel_4K_#3',
      clip_id: 'clip_01',
      trim_start_sec: 10,
      trim_end_sec: 30,
    };
    ipcMock.startExport.mockResolvedValue({
      job_id: 'exp_audio_1',
      output_path: '/app/exports/out.mp4',
    });

    // Uses store exportAudioMode when 3rd arg omitted
    useAppStore.getState().setExportAudioMode('exclude_mic');
    await useAppStore.getState().startExport('Erangel', [seg]);
    expect(ipcMock.startExport).toHaveBeenLastCalledWith({
      label: 'Erangel',
      segments: [seg],
      audio_mode: 'exclude_mic',
    });

    // Explicit 3rd arg overrides store exportAudioMode
    await useAppStore.getState().startExport('Erangel', [seg], 'game_only');
    expect(ipcMock.startExport).toHaveBeenLastCalledWith({
      label: 'Erangel',
      segments: [seg],
      audio_mode: 'game_only',
    });

    // Request-object overload defaults missing audio_mode from store, preserves explicit audio_mode
    await useAppStore.getState().startExport({ label: 'Montage', segments: [seg] });
    expect(ipcMock.startExport).toHaveBeenLastCalledWith({
      label: 'Montage',
      segments: [seg],
      audio_mode: 'exclude_mic',
    });

    await useAppStore.getState().startExport({
      label: 'SilentMontage',
      segments: [seg],
      audio_mode: 'mute',
    });
    expect(ipcMock.startExport).toHaveBeenLastCalledWith({
      label: 'SilentMontage',
      segments: [seg],
      audio_mode: 'mute',
    });
  });

  it('dismissRoughCutJob_removes_optimistically_rolls_back_on_error_and_retryRoughCut_invokes_ipc', async () => {
    const job1 = makeRoughCutJob({ job_id: 'rc_1', phase: 'failed', updated_at_ms: 200 });
    const job2 = makeRoughCutJob({ job_id: 'rc_2', phase: 'completed', updated_at_ms: 100 });
    useAppStore.setState({ roughCutJobs: [job1, job2] });

    ipcMock.retryRoughCut.mockResolvedValueOnce(undefined);
    await useAppStore.getState().retryRoughCut('rc_1');
    expect(ipcMock.retryRoughCut).toHaveBeenCalledWith('rc_1');

    // Successful dismiss removes job cleanly
    ipcMock.dismissRoughCutJob.mockResolvedValueOnce(undefined);
    await useAppStore.getState().dismissRoughCutJob('rc_2');
    expect(ipcMock.dismissRoughCutJob).toHaveBeenCalledWith('rc_2');
    expect(useAppStore.getState().roughCutJobs.map((j) => j.job_id)).toEqual(['rc_1']);

    // Failed dismiss rolls back list and pushes error toast
    ipcMock.dismissRoughCutJob.mockRejectedValueOnce(new Error('disk locked'));
    await useAppStore.getState().dismissRoughCutJob('rc_1');
    expect(useAppStore.getState().roughCutJobs.map((j) => j.job_id)).toEqual(['rc_1']);
    expect(useAppStore.getState().toasts.at(-1)?.level).toBe('error');
  });

  it('handlePubgReplayAlert_and_checkPubgReplay_manage_modal_and_banner_state', async () => {
    const runningWarn: PubgReplayCheckResult = {
      status: 'disabled_while_running',
      ini_path: 'C:\\GameUserSettings.ini',
      was_readonly_restored: false,
      message: 'PUBG 正在运行且回放录制已关闭',
    };

    useAppStore.getState().handlePubgReplayAlert(runningWarn);
    expect(useAppStore.getState().pubgReplayCheck).toEqual(runningWarn);
    expect(useAppStore.getState().pubgReplayModalOpen).toBe(true);

    // Dismissing modal hides modal but preserves pubgReplayCheck so persistent amber banner stays visible
    useAppStore.getState().dismissPubgReplayModal();
    expect(useAppStore.getState().pubgReplayModalOpen).toBe(false);
    expect(useAppStore.getState().pubgReplayCheck?.status).toBe('disabled_while_running');

    // Post-exit auto_enabled alert re-opens modal
    const autoFixed: PubgReplayCheckResult = {
      status: 'auto_enabled',
      ini_path: 'C:\\GameUserSettings.ini',
      was_readonly_restored: false,
      message: '已自动开启 PUBG 回放录制',
    };
    useAppStore.getState().handlePubgReplayAlert(autoFixed);
    expect(useAppStore.getState().pubgReplayModalOpen).toBe(true);
    expect(useAppStore.getState().pubgReplayCheck).toEqual(autoFixed);

    // Manual re-check returning enabled closes modal and updates status
    ipcMock.checkPubgReplaySetting.mockResolvedValueOnce({
      status: 'enabled',
      ini_path: 'C:\\GameUserSettings.ini',
      was_readonly_restored: false,
      message: '回放已开启',
    });
    const res = await useAppStore.getState().checkPubgReplay(true, true);
    expect(ipcMock.checkPubgReplaySetting).toHaveBeenCalledWith(true, true);
    expect(res?.status).toBe('enabled');
    expect(useAppStore.getState().pubgReplayModalOpen).toBe(false);
    expect(useAppStore.getState().pubgReplayCheck?.status).toBe('enabled');
  });

  it('confirmAppExit_supports_update_reason_and_full_workload_close_confirm_payload', async () => {
    ipcMock.confirmAppExit.mockResolvedValue(undefined);

    const payload = {
      active_count: 2,
      active_uploads: 0,
      is_recording: true,
      active_rough_cuts: true,
      active_export: false,
      reason: 'update' as const,
    };
    useAppStore.getState().setCloseConfirmOpen(true, payload);

    expect(useAppStore.getState().closeConfirmOpen).toBe(true);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(2);
    expect(useAppStore.getState().closeConfirmPayload).toEqual(payload);

    await useAppStore.getState().confirmAppExit('update');
    expect(ipcMock.confirmAppExit).toHaveBeenCalledWith('update');
    expect(useAppStore.getState().closeConfirmOpen).toBe(false);
    expect(useAppStore.getState().closeConfirmActiveCount).toBe(0);
    expect(useAppStore.getState().closeConfirmPayload).toBeNull();

    // Omitting explicit reason reuses payload.reason
    useAppStore.getState().setCloseConfirmOpen(true, payload);
    await useAppStore.getState().confirmAppExit();
    expect(ipcMock.confirmAppExit).toHaveBeenLastCalledWith('update');
  });

  it('pubg_status_audio_devices_and_updater_actions_manage_state_cleanly', async () => {
    useAppStore.getState().setPubgRunning(true);
    expect(useAppStore.getState().pubgRunning).toBe(true);

    ipcMock.checkPubgStatus.mockResolvedValueOnce(false);
    const running = await useAppStore.getState().refreshPubgStatus();
    expect(running).toBe(false);
    expect(useAppStore.getState().pubgRunning).toBe(false);

    ipcMock.listObsAudioDevices.mockResolvedValueOnce({
      desktop: [
        { id: 'default', name: '默认设备' },
        { id: '{vm-id}', name: 'Voicemeeter Input' },
      ],
      mic: [
        { id: 'default', name: '默认设备' },
        { id: '{usb-mic}', name: 'HyperX SoloCast' },
      ],
    });
    const devices = await useAppStore.getState().refreshObsAudioDevices();
    expect(devices?.desktop).toHaveLength(2);
    expect(useAppStore.getState().obsAudioDevices.mic[1]?.id).toBe('{usb-mic}');

    const update = makeUpdateResult();
    useAppStore.getState().handleUpdateAvailable(update);
    expect(useAppStore.getState().availableUpdate?.latest_tag).toBe('alpha0.5');

    ipcMock.checkForUpdates.mockResolvedValueOnce({
      ...update,
      has_update: false,
    });
    await useAppStore.getState().checkForUpdates();
    expect(useAppStore.getState().updateChecking).toBe(false);
    expect(useAppStore.getState().availableUpdate?.has_update).toBe(false);

    let resolveDownload!: () => void;
    ipcMock.downloadAndApplyUpdate.mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          resolveDownload = resolve;
        }),
    );
    const dlPromise = useAppStore.getState().startUpdateDownload();
    expect(useAppStore.getState().updateDownloading).toBe(true);

    useAppStore.getState().handleUpdateProgress({
      downloaded_bytes: 3_500_000,
      total_bytes: 7_000_000,
      percent: 50,
      stage: 'downloading',
    });
    expect(useAppStore.getState().updateProgress?.percent).toBe(50);

    ipcMock.cancelUpdateDownload.mockResolvedValueOnce(undefined);
    await useAppStore.getState().cancelUpdateDownload();
    expect(ipcMock.cancelUpdateDownload).toHaveBeenCalledTimes(1);
    expect(useAppStore.getState().updateDownloading).toBe(false);
    expect(useAppStore.getState().updateProgress).toBeNull();

    resolveDownload();
    await dlPromise;
    expect(useAppStore.getState().updateDownloading).toBe(false);
  });

  it('hydrates alpha0.4 gpuDiagnostics/diagnosticSummary, refetches GPU diagnostics when OBS returns to idle after restart_pending, and exports diagnostic ZIP', async () => {
    const initialGpu: GpuDiagnostics = {
      adapters: [
        {
          index: 0,
          name: 'AMD Radeon(TM) 780M Graphics',
          vendor_id: 0x1002,
          device_id: 0x15bf,
          dedicated_vram_mb: 4096,
          luid_hex: '0:1',
          is_discrete: false,
        },
        {
          index: 1,
          name: 'NVIDIA GeForce RTX 4070 Laptop GPU',
          vendor_id: 0x10de,
          device_id: 0x2860,
          dedicated_vram_mb: 8192,
          luid_hex: '0:2',
          is_discrete: true,
        },
      ],
      is_hybrid_laptop: true,
      selected_encoder: 'jim_nvenc',
      selected_encoder_id: 'jim_nvenc',
      encoder_probes: [],
      obs_gpu_preference: 'high_performance',
      obs_actual_d3d11_adapter: 'AMD Radeon(TM) 780M Graphics',
      nvenc_cuda_fallback: true,
      obs_running_on_igpu: true,
      is_managed_portable_obs: true,
      restart_pending: false,
      warning_message: 'OBS 当前运行在核显上',
    };
    ipcMock.getBootstrapState.mockResolvedValueOnce(
      makeBootstrapState({
        app_display_version: 'alpha0.4',
        app_semver: '0.4.0-alpha.4',
        gpu_diagnostics: initialGpu,
        diagnostic_summary: {
          segment_count: 2,
          total_recorded_sec: 125,
          rough_cut_matches: 1,
          rough_cut_clips: 6,
          export_count: 1,
          anomaly_count: 1,
          anomalies: [
            {
              code: 'OBS_RUNNING_ON_IGPU',
              severity: 'warning',
              message: '核显告警',
            },
          ],
          obs_logs_available: true,
        },
      }),
    );

    await useAppStore.getState().bootstrap();
    expect(useAppStore.getState().appDisplayVersion).toBe('alpha0.4');
    expect(useAppStore.getState().appSemver).toBe('0.4.0-alpha.4');
    expect(useAppStore.getState().gpuDiagnostics?.obs_running_on_igpu).toBe(true);
    expect(useAppStore.getState().diagnosticSummary?.segment_count).toBe(2);

    // Calling setObsGpuPreference('remove') sets restart_pending=true; subsequent obs-status -> idle triggers refreshGpuDiagnostics()
    ipcMock.setObsGpuPreference.mockResolvedValueOnce({
      ...initialGpu,
      restart_pending: true,
      obs_gpu_preference: 'not_set',
    });
    ipcMock.getGpuDiagnostics.mockResolvedValueOnce({
      ...initialGpu,
      restart_pending: false,
      obs_running_on_igpu: false,
      warning_message: null,
    });
    await useAppStore.getState().setObsGpuPreference('remove');
    expect(useAppStore.getState().gpuDiagnostics?.restart_pending).toBe(true);
    expect(useAppStore.getState().updatingGpuPreference).toBe(false);
    expect(useAppStore.getState().toasts.at(-1)?.level).toBe('success');

    useAppStore.getState().handleObsStateChanged({ state: 'idle' });
    await vi.waitFor(() =>
      expect(ipcMock.getGpuDiagnostics).toHaveBeenCalledTimes(1),
    );
    expect(useAppStore.getState().gpuDiagnostics?.restart_pending).toBe(false);
    expect(useAppStore.getState().gpuDiagnostics?.obs_running_on_igpu).toBe(false);

    // exportDiagnosticZip forwards targetPath, includeObsLogs, revealAfterExport and pushes success toast
    ipcMock.exportDiagnosticZip.mockResolvedValueOnce({
      zip_path: 'C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip',
      size_bytes: 42_000,
      included_files: ['agent.md', 'summary.json'],
      anomaly_count: 1,
    });
    const res = await useAppStore
      .getState()
      .exportDiagnosticZip(
        'C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip',
        true,
        true,
      );
    expect(ipcMock.exportDiagnosticZip).toHaveBeenCalledWith(
      'C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip',
      true,
      true,
    );
    expect(res?.size_bytes).toBe(42_000);
    expect(useAppStore.getState().exportingDiagnostic).toBe(false);
    expect(useAppStore.getState().toasts.at(-1)?.level).toBe('success');
  });

  it('handles gpu-diagnostics-updated event, disconnected/connecting -> idle refetch, refreshDiagnosticSummary, and error toasts', async () => {
    const updatedDiag: GpuDiagnostics = {
      adapters: [],
      is_hybrid_laptop: true,
      selected_encoder: 'jim_nvenc',
      selected_encoder_id: 'jim_nvenc',
      encoder_probes: [],
      obs_gpu_preference: 'high_performance',
      obs_actual_d3d11_adapter: 'NVIDIA GeForce RTX 4070 Laptop GPU',
      nvenc_cuda_fallback: false,
      obs_running_on_igpu: false,
      is_managed_portable_obs: true,
      restart_pending: false,
      warning_message: null,
    };

    // Real-time event handler replaces gpuDiagnostics immediately
    useAppStore.getState().handleGpuDiagnosticsUpdated(updatedDiag);
    expect(useAppStore.getState().gpuDiagnostics).toEqual(updatedDiag);

    // Transition disconnected -> idle triggers refreshGpuDiagnostics even when restart_pending is false
    ipcMock.getGpuDiagnostics.mockResolvedValueOnce({
      ...updatedDiag,
      obs_actual_d3d11_adapter: 'RTX 4070',
    });
    useAppStore.setState({ obsState: { state: 'disconnected' } });
    useAppStore.getState().handleObsStateChanged({ state: 'idle' });
    await vi.waitFor(() =>
      expect(ipcMock.getGpuDiagnostics).toHaveBeenCalledTimes(1),
    );
    expect(useAppStore.getState().gpuDiagnostics?.obs_actual_d3d11_adapter).toBe(
      'RTX 4070',
    );

    // Transition connecting -> idle also triggers refreshGpuDiagnostics
    ipcMock.getGpuDiagnostics.mockResolvedValueOnce({
      ...updatedDiag,
      obs_actual_d3d11_adapter: 'RTX 4070 (reconnected)',
    });
    useAppStore.getState().handleObsStateChanged({ state: 'connecting' });
    useAppStore.getState().handleObsStateChanged({ state: 'idle' });
    await vi.waitFor(() =>
      expect(ipcMock.getGpuDiagnostics).toHaveBeenCalledTimes(2),
    );
    expect(useAppStore.getState().gpuDiagnostics?.obs_actual_d3d11_adapter).toBe(
      'RTX 4070 (reconnected)',
    );

    // refreshDiagnosticSummary populates diagnosticSummary
    ipcMock.getDiagnosticSummary.mockResolvedValueOnce({
      segment_count: 3,
      total_recorded_sec: 300,
      rough_cut_matches: 2,
      rough_cut_clips: 9,
      export_count: 1,
      anomaly_count: 0,
      anomalies: [],
      obs_logs_available: true,
    });
    const summary = await useAppStore.getState().refreshDiagnosticSummary();
    expect(summary?.segment_count).toBe(3);
    expect(useAppStore.getState().diagnosticSummary?.rough_cut_clips).toBe(9);

    // Error handling pushes error toasts and resets busy flags
    ipcMock.setObsGpuPreference.mockRejectedValueOnce(new Error('registry denied'));
    const prefRes = await useAppStore
      .getState()
      .setObsGpuPreference('high_performance');
    expect(prefRes).toBeNull();
    expect(useAppStore.getState().updatingGpuPreference).toBe(false);
    expect(useAppStore.getState().toasts.at(-1)).toMatchObject({
      level: 'error',
      message: 'registry denied',
    });

    ipcMock.exportDiagnosticZip.mockRejectedValueOnce(new Error('disk full'));
    const expRes = await useAppStore
      .getState()
      .exportDiagnosticZip(null, true, true);
    expect(expRes).toBeNull();
    expect(useAppStore.getState().exportingDiagnostic).toBe(false);
    expect(useAppStore.getState().toasts.at(-1)).toMatchObject({
      level: 'error',
      message: 'disk full',
    });
  });
});
