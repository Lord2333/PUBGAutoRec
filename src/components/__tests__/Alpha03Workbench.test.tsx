import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const mockIpc = vi.hoisted(() => ({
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
}));

vi.mock('@/lib/ipc', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/ipc')>();
  return {
    ...actual,
    toAssetUrl: vi.fn(
      (filePath: string) => `asset://localhost/${encodeURIComponent(filePath)}`,
    ),
    ipc: mockIpc,
  };
});

vi.mock('qrcode', () => ({
  default: {
    toDataURL: vi.fn().mockResolvedValue('data:image/png;base64,MOCK_QR'),
  },
}));

import { App } from '@/App';
import { DEFAULT_APP_CONFIG, type SubscribeEventHandlers } from '@/lib/ipc';
import { INITIAL_STORE_STATE, useAppStore } from '@/store/useAppStore';
import { ClipActionBar } from '@/components/ClipActionBar';
import { LeftRail } from '@/components/LeftRail';
import { MontageView } from '@/components/MontageView';
import { PubgReplayAlertModal } from '@/components/PubgReplayAlertModal';
import { RoughCutQueuePanel } from '@/components/RoughCutQueuePanel';
import { TopBar } from '@/components/TopBar';
import type {
  AppConfig,
  ExportAudioMode,
  ExportRequest,
  ExportSegmentInput,
  MatchManifest,
  PubgReplayCheckResult,
  ResolvedPaths,
  RoughCutJobRecord,
  UpdateCheckResult,
} from '@/types/ipc';

const originalActions = (() => {
  const state = useAppStore.getState();
  return {
    bootstrap: state.bootstrap,
    refreshPubgStatus: state.refreshPubgStatus,
    retryRoughCut: state.retryRoughCut,
    dismissRoughCutJob: state.dismissRoughCutJob,
    openFolder: state.openFolder,
    checkPubgReplay: state.checkPubgReplay,
    dismissPubgReplayModal: state.dismissPubgReplayModal,
    setExportAudioMode: state.setExportAudioMode,
    startExport: state.startExport,
    confirmAppExit: state.confirmAppExit,
  };
})();

function makeConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  const base = structuredClone(DEFAULT_APP_CONFIG);
  return {
    ...base,
    ...overrides,
    event_windows: {
      ...base.event_windows,
      ...(overrides.event_windows ?? {}),
    },
    watermark: {
      ...base.watermark,
      ...(overrides.watermark ?? {}),
    },
    plugins: {
      ...base.plugins,
      ...(overrides.plugins ?? {}),
    },
    updater: {
      ...base.updater,
      ...(overrides.updater ?? {}),
    },
  };
}

function makePaths(overrides: Partial<ResolvedPaths> = {}): ResolvedPaths {
  return {
    app_root: 'D:\\PUBGAutoRec',
    cache_dir: 'D:\\PUBGAutoRec\\cache',
    clips_dir: 'D:\\PUBGAutoRec\\clips',
    export_dir: 'D:\\PUBGAutoRec\\exports',
    plugins_dir: 'D:\\PUBGAutoRec\\plugins',
    demos_dir: 'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Demos',
    watermark_image: null,
    ...overrides,
  };
}

function makeSampleMatch(): MatchManifest {
  return {
    schema_version: 1,
    match_id: 'match-erangel-alpha03',
    folder_name: '2026-12-28_21-00-00_Erangel_4K_#2',
    started_at_ms: 1798462800000,
    map_raw: 'Baltic_Main',
    map_name: 'Erangel',
    mode: 'squad-fpp',
    player_name: 'PlayerA',
    kills: 4,
    rank: 2,
    match_duration_sec: 1520,
    clips: [
      {
        id: 'clip_01',
        file: 'clip_01.mp4',
        match_start_sec: 240,
        match_end_sec: 295,
        duration_sec: 55,
        trim_start_sec: 10,
        trim_end_sec: 48,
        selected: true,
        favorite: true,
        audio_track_count: 4,
        audio_track_labels: ['full_mix', 'desktop_only', 'mic_only', 'game_only'],
        events: [
          {
            id: 'evt_1',
            event_type: 'kill',
            match_time_sec: 270,
            offset_in_clip_sec: 30,
            actor: 'PlayerA',
            target: 'EnemyX',
            self_inflicted: false,
          },
        ],
      },
    ],
  };
}

function makeUpdateAvailable(overrides: Partial<UpdateCheckResult> = {}): UpdateCheckResult {
  return {
    current_version: '0.4.0-alpha.4',
    has_update: true,
    can_auto_apply: true,
    latest_tag: 'alpha0.5',
    latest_version: '0.5.0-alpha.5',
    prerelease: true,
    published_at: '2026-12-30T00:00:00Z',
    notes: '稳定性与多音轨优化',
    release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.5',
    download_url:
      'https://github.com/Lord2333/PUBGAutoRec/releases/download/alpha0.5/PUBGAutoRec-alpha0.5-win-x64.exe',
    sha256: 'a'.repeat(64),
    size_bytes: 7340032,
    source_used: 'github',
    ...overrides,
  };
}

function makeRoughCutJob(overrides: Partial<RoughCutJobRecord> = {}): RoughCutJobRecord {
  return {
    job_id: 'job-default',
    label: 'Erangel 4K',
    map_name: 'Erangel',
    phase: 'queued',
    completed_clips: 0,
    total_clips: 5,
    message: '',
    cache_path: 'D:\\PUBGAutoRec\\cache\\raw_01.mp4',
    demo_dir: 'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Demos\\match.demo',
    rec_start_ms: 1798462800000,
    manual_marks_ms: [],
    created_at_ms: 1798462800000,
    updated_at_ms: 1798462850000,
    ...overrides,
  };
}

function extractAudioModeFromStartExportCall(call: unknown[]): ExportAudioMode | undefined {
  if (typeof call[0] === 'object' && call[0] !== null && 'audio_mode' in call[0]) {
    return (call[0] as ExportRequest).audio_mode;
  }
  return call[2] as ExportAudioMode | undefined;
}

beforeAll(() => {
  Object.defineProperty(HTMLMediaElement.prototype, 'play', {
    configurable: true,
    value: vi.fn().mockResolvedValue(undefined),
  });
  Object.defineProperty(HTMLMediaElement.prototype, 'pause', {
    configurable: true,
    value: vi.fn(),
  });
});

beforeEach(() => {
  vi.clearAllMocks();

  mockIpc.startExport.mockResolvedValue({
    job_id: 'export-job-1',
    output_path: 'D:\\PUBGAutoRec\\exports\\Erangel_export.mp4',
  });
  mockIpc.openFolder.mockResolvedValue(undefined);
  mockIpc.retryRoughCut.mockResolvedValue(undefined);
  mockIpc.dismissRoughCutJob.mockResolvedValue(undefined);
  mockIpc.checkPubgStatus.mockResolvedValue(true);
  mockIpc.checkPubgReplaySetting.mockResolvedValue({
    status: 'enabled',
    ini_path: 'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
    was_readonly_restored: false,
    message: '已开启',
  } satisfies PubgReplayCheckResult);
  mockIpc.subscribeEvents.mockResolvedValue(() => {});
  mockIpc.confirmAppExit.mockResolvedValue(undefined);
  mockIpc.getGpuDiagnostics.mockResolvedValue(null);
  mockIpc.setObsGpuPreference.mockResolvedValue(null);
  mockIpc.getDiagnosticSummary.mockResolvedValue(null);
  mockIpc.exportDiagnosticZip.mockResolvedValue(null);
  mockIpc.pickSaveZipPath.mockResolvedValue(null);

  useAppStore.setState({
    ...structuredClone(INITIAL_STORE_STATE),
    ...originalActions,
    initialized: true,
    appDisplayVersion: 'alpha0.4',
    appSemver: '0.4.0-alpha.4',
    config: makeConfig(),
    paths: makePaths(),
    matches: [],
    montageDraft: { schema_version: 1, items: [] },
    exportAudioMode: 'all',
  });
});

afterEach(() => {
  cleanup();
  useAppStore.setState({
    ...structuredClone(INITIAL_STORE_STATE),
    ...originalActions,
  });
});

describe('Alpha 0.3 Workbench', () => {
  it('shows PUBG status pill on right side of TopBar between storage and OBS pill, removes LeftRail OBS button, and displays update red dot', async () => {
    const user = userEvent.setup();
    const refreshPubgStatusSpy = vi.fn().mockResolvedValue(true);

    useAppStore.setState({
      pubgRunning: true,
      obsState: { state: 'idle' },
      availableUpdate: makeUpdateAvailable(),
      refreshPubgStatus:
        refreshPubgStatusSpy as unknown as typeof originalActions.refreshPubgStatus,
    });

    render(
      <>
        <TopBar />
        <LeftRail />
      </>,
    );

    const storageStats = screen.getByTestId('topbar-storage-stats');
    const pubgPill = screen.getByTestId('topbar-pubg-status');
    expect(pubgPill).toHaveTextContent('PUBG 运行中');
    expect(pubgPill.className).toContain('text-[12px]');
    expect(pubgPill.className).toContain('whitespace-nowrap');
    expect(screen.queryByText(/手动标记/)).not.toBeInTheDocument();

    const obsButton = screen.getByTestId('topbar-obs-status');
    expect(obsButton).toBeInTheDocument();
    expect(obsButton.className).toContain('whitespace-nowrap');
    expect(storageStats.className).toContain('whitespace-nowrap');
    expect(storageStats.parentElement).toBe(pubgPill.parentElement);
    expect(pubgPill.parentElement).toBe(obsButton.parentElement);
    expect(
      storageStats.compareDocumentPosition(pubgPill) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      pubgPill.compareDocumentPosition(obsButton) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    // Only TopBar renders an OBS button; LeftRail OBS button has been removed
    expect(screen.getAllByRole('button', { name: /OBS/i })).toEqual([obsButton]);

    expect(screen.getByTestId('leftrail-update-dot')).toBeInTheDocument();

    await user.click(pubgPill);
    expect(refreshPubgStatusSpy).toHaveBeenCalledTimes(1);
  });

  it('shows PUBG 未运行 and hides LeftRail update dot when no update is available', () => {
    useAppStore.setState({
      pubgRunning: false,
      obsState: { state: 'disconnected' },
      availableUpdate: null,
    });

    render(
      <>
        <TopBar />
        <LeftRail />
      </>,
    );

    expect(screen.getByTestId('topbar-pubg-status')).toHaveTextContent('PUBG 未运行');
    expect(screen.queryByTestId('leftrail-update-dot')).not.toBeInTheDocument();
  });

  it('renders RoughCutQueuePanel progress, failed reason, and triggers retryRoughCut / openFolder / dismissRoughCutJob', async () => {
    const user = userEvent.setup();
    const retryRoughCutSpy = vi.fn().mockResolvedValue(undefined);
    const dismissRoughCutJobSpy = vi.fn().mockResolvedValue(undefined);
    const openFolderSpy = vi.fn().mockResolvedValue(undefined);

    const cuttingJob = makeRoughCutJob({
      job_id: 'job-cutting',
      label: 'Erangel 4K 高光',
      map_name: 'Erangel',
      phase: 'cutting',
      completed_clips: 2,
      total_clips: 5,
      message: '正在切片第 3 段事件片段',
    });
    const failedJob = makeRoughCutJob({
      job_id: 'job-failed',
      label: 'Taego 2K',
      map_name: 'Taego',
      phase: 'failed',
      completed_clips: 0,
      total_clips: 3,
      message: '未生成新 Demo：检测到 PUBG 回放录制已关闭，原片已保留在缓存目录',
    });
    const completedJob = makeRoughCutJob({
      job_id: 'job-completed',
      label: 'Miramar 吃鸡局',
      map_name: 'Miramar',
      phase: 'completed',
      completed_clips: 4,
      total_clips: 4,
      message: '',
    });

    useAppStore.setState({
      roughCutJobs: [cuttingJob, failedJob, completedJob],
      retryRoughCut: retryRoughCutSpy as unknown as typeof originalActions.retryRoughCut,
      dismissRoughCutJob:
        dismissRoughCutJobSpy as unknown as typeof originalActions.dismissRoughCutJob,
      openFolder: openFolderSpy as unknown as typeof originalActions.openFolder,
    });

    render(<RoughCutQueuePanel />);

    expect(screen.getByTestId('rough-cut-queue-panel')).toBeInTheDocument();
    expect(screen.getByText(/正在粗剪 2\/5 段/)).toBeInTheDocument();
    expect(screen.getByRole('progressbar', { name: '粗剪进度' })).toHaveAttribute(
      'aria-valuenow',
      '40',
    );
    expect(screen.getByText('粗剪失败')).toBeInTheDocument();
    expect(
      screen.getByText('未生成新 Demo：检测到 PUBG 回放录制已关闭，原片已保留在缓存目录'),
    ).toBeInTheDocument();
    expect(screen.getByText('粗剪完成 (4 段)')).toBeInTheDocument();

    const failedCard = screen.getByTestId('rough-cut-job-job-failed');
    await user.click(within(failedCard).getByRole('button', { name: /重试粗剪/ }));
    expect(retryRoughCutSpy).toHaveBeenCalledWith('job-failed');

    await user.click(within(failedCard).getByRole('button', { name: /打开缓存目录/ }));
    expect(openFolderSpy).toHaveBeenCalledWith('cache');

    await user.click(within(failedCard).getByRole('button', { name: /清除/ }));
    expect(dismissRoughCutJobSpy).toHaveBeenCalledWith('job-failed');

    const completedCard = screen.getByTestId('rough-cut-job-job-completed');
    await user.click(within(completedCard).getByRole('button', { name: /清除/ }));
    expect(dismissRoughCutJobSpy).toHaveBeenCalledWith('job-completed');
  });

  it('returns null for empty RoughCutQueuePanel and renders queued/waiting_file/parsing phase texts', () => {
    useAppStore.setState({ roughCutJobs: [] });
    const { container } = render(<RoughCutQueuePanel />);
    expect(container.firstChild).toBeNull();

    act(() => {
      useAppStore.setState({
        roughCutJobs: [
          makeRoughCutJob({ job_id: 'j-q', phase: 'queued', map_name: 'Sanhok', label: 'Sanhok' }),
          makeRoughCutJob({ job_id: 'j-w', phase: 'waiting_file', map_name: 'Vikendi', label: 'Vikendi' }),
          makeRoughCutJob({ job_id: 'j-p', phase: 'parsing', map_name: 'Rondo', label: 'Rondo' }),
        ],
      });
    });

    expect(screen.getByText('排队中')).toBeInTheDocument();
    expect(screen.getByText('等待原片落盘')).toBeInTheDocument();
    expect(screen.getByText('解析回放')).toBeInTheDocument();
  });

  it('passes selected ExportAudioMode from ClipActionBar to startExport and shows PubgReplayAlertModal', async () => {
    const user = userEvent.setup();
    const match = makeSampleMatch();

    const startExportSpy = vi.fn(
      async (
        labelOrReq: string | ExportRequest,
        segments?: ExportSegmentInput[],
        audioMode?: ExportAudioMode,
      ) => {
        if (typeof labelOrReq === 'string') {
          return originalActions.startExport(labelOrReq, segments ?? [], audioMode);
        }
        return originalActions.startExport(labelOrReq);
      },
    );
    const checkPubgReplaySpy = vi.fn().mockResolvedValue(null);
    const dismissPubgReplayModalSpy = vi.fn();

    useAppStore.setState({
      matches: [match],
      activeMatchFolder: match.folder_name,
      activeClipId: 'clip_01',
      exportAudioMode: 'all',
      startExport: startExportSpy as unknown as typeof originalActions.startExport,
      pubgReplayModalOpen: true,
      pubgReplayCheck: {
        status: 'disabled_while_running',
        ini_path:
          'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
        was_readonly_restored: false,
        message: 'PUBG 正在运行且回放录制已关闭',
      },
      checkPubgReplay: checkPubgReplaySpy as unknown as typeof originalActions.checkPubgReplay,
      dismissPubgReplayModal:
        dismissPubgReplayModalSpy as unknown as typeof originalActions.dismissPubgReplayModal,
    });

    render(
      <>
        <ClipActionBar />
        <PubgReplayAlertModal />
      </>,
    );

    // 1. Select 'exclude_mic' in ClipActionBar audio select and click export
    const audioSelect = screen.getByLabelText('导出音轨');
    await user.selectOptions(audioSelect, 'exclude_mic');
    expect(useAppStore.getState().exportAudioMode).toBe('exclude_mic');

    await user.click(screen.getByTestId('export-match-btn'));
    expect(startExportSpy).toHaveBeenCalledTimes(1);
    expect(extractAudioModeFromStartExportCall(startExportSpy.mock.calls[0])).toBe('exclude_mic');
    expect(mockIpc.startExport).toHaveBeenCalledWith(
      expect.objectContaining({
        audio_mode: 'exclude_mic',
      }),
    );

    // 2. Verify PubgReplayAlertModal (disabled_while_running) displays exact path and actions
    const modal = screen.getByTestId('pubg-replay-alert-modal');
    expect(within(modal).getByText('PUBG 回放（Demo）录制已关闭')).toBeInTheDocument();
    expect(within(modal).getByText('设置 → 游戏玩法 → 功能 → 回放')).toBeInTheDocument();

    await user.click(within(modal).getByRole('button', { name: /我已开启，重新检查/ }));
    expect(checkPubgReplaySpy).toHaveBeenCalledWith(false);

    await user.click(within(modal).getByRole('button', { name: /稍后处理/ }));
    expect(dismissPubgReplayModalSpy).toHaveBeenCalledTimes(1);
  });

  it('passes selected ExportAudioMode from MontageView to startExport', async () => {
    const user = userEvent.setup();
    const match = makeSampleMatch();

    const startExportSpy = vi.fn(
      async (
        labelOrReq: string | ExportRequest,
        segments?: ExportSegmentInput[],
        audioMode?: ExportAudioMode,
      ) => {
        if (typeof labelOrReq === 'string') {
          return originalActions.startExport(labelOrReq, segments ?? [], audioMode);
        }
        return originalActions.startExport(labelOrReq);
      },
    );

    useAppStore.setState({
      matches: [match],
      montageDraft: {
        schema_version: 1,
        items: [
          {
            id: 'montage-1',
            match_folder: match.folder_name,
            clip_id: 'clip_01',
            trim_start_sec: 10,
            trim_end_sec: 30,
          },
        ],
      },
      exportAudioMode: 'all',
      startExport: startExportSpy as unknown as typeof originalActions.startExport,
    });

    render(<MontageView />);

    const audioSelect = screen.getByLabelText('导出音轨');
    await user.selectOptions(audioSelect, 'game_only');
    expect(useAppStore.getState().exportAudioMode).toBe('game_only');

    await user.click(screen.getByRole('button', { name: /合成导出合集 MP4/ }));
    expect(startExportSpy).toHaveBeenCalledTimes(1);
    expect(extractAudioModeFromStartExportCall(startExportSpy.mock.calls[0])).toBe('game_only');
    expect(mockIpc.startExport).toHaveBeenCalledWith(
      expect.objectContaining({
        audio_mode: 'game_only',
      }),
    );
  });

  it('renders PubgReplayAlertModal auto_enabled (with readonly restored note), disabled, error, and closed states cleanly', async () => {
    const user = userEvent.setup();
    const dismissSpy = vi.fn();
    const checkSpy = vi.fn().mockResolvedValue(null);

    // Closed state -> null
    useAppStore.setState({
      pubgReplayModalOpen: false,
      pubgReplayCheck: null,
      checkPubgReplay: checkSpy as unknown as typeof originalActions.checkPubgReplay,
      dismissPubgReplayModal:
        dismissSpy as unknown as typeof originalActions.dismissPubgReplayModal,
    });
    const { container } = render(<PubgReplayAlertModal />);
    expect(container.firstChild).toBeNull();

    // auto_enabled + was_readonly_restored
    act(() => {
      useAppStore.setState({
        pubgReplayModalOpen: true,
        pubgReplayCheck: {
          status: 'auto_enabled',
          ini_path:
            'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
          was_readonly_restored: true,
          message: '已自动开启 PUBG 回放录制',
        },
      });
    });

    expect(screen.getByText('已自动开启 PUBG 回放录制')).toBeInTheDocument();
    expect(screen.getByText(/云端设置/)).toBeInTheDocument();
    expect(screen.getByText(/恢复只读属性/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '知道了' }));
    expect(dismissSpy).toHaveBeenCalledTimes(1);

    // disabled state
    act(() => {
      useAppStore.setState({
        pubgReplayModalOpen: true,
        pubgReplayCheck: {
          status: 'disabled',
          ini_path:
            'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
          was_readonly_restored: false,
          message: '回放录制当前处于关闭状态',
        },
      });
    });

    expect(screen.getByText('PUBG 回放（Demo）录制已关闭')).toBeInTheDocument();
    expect(screen.getByText('回放录制当前处于关闭状态')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /立即自动开启/ }));
    expect(checkSpy).toHaveBeenCalledWith(true);

    // error state
    act(() => {
      useAppStore.setState({
        pubgReplayModalOpen: true,
        pubgReplayCheck: {
          status: 'error',
          ini_path: 'C:\\bad\\GameUserSettings.ini',
          was_readonly_restored: false,
          message: '权限不足，无法读取 GameUserSettings.ini',
        },
      });
    });

    expect(screen.getByText('PUBG 回放设置检查失败')).toBeInTheDocument();
    expect(screen.getByText('权限不足，无法读取 GameUserSettings.ini')).toBeInTheDocument();
  });

  it('mounts RoughCutQueuePanel in empty library, wires all alpha0.4 subscribeEvents handlers, and shows persistent replay warning banner in App', async () => {
    const user = userEvent.setup();
    let capturedHandlers: SubscribeEventHandlers | undefined;
    mockIpc.subscribeEvents.mockImplementation(async (handlers: SubscribeEventHandlers) => {
      capturedHandlers = handlers;
      return () => {};
    });

    const bootstrapSpy = vi.fn().mockResolvedValue(undefined);
    const checkPubgReplaySpy = vi.fn().mockResolvedValue(null);

    useAppStore.setState({
      activeNav: 'library',
      matches: [],
      roughCutJobs: [],
      pubgRunning: false,
      availableUpdate: null,
      pubgReplayCheck: null,
      pubgReplayModalOpen: false,
      bootstrap: bootstrapSpy as unknown as typeof originalActions.bootstrap,
      checkPubgReplay: checkPubgReplaySpy as unknown as typeof originalActions.checkPubgReplay,
    });

    render(<App />);

    expect(mockIpc.subscribeEvents).toHaveBeenCalledTimes(1);
    expect(capturedHandlers).toBeDefined();
    expect(screen.getByText('等待 PUBG 对局自动录屏与粗剪')).toBeInTheDocument();
    expect(screen.queryByTestId('rough-cut-queue-panel')).not.toBeInTheDocument();

    // onPubgStatus -> TopBar pill updates to PUBG 运行中
    act(() => {
      capturedHandlers?.onPubgStatus?.({ running: true });
    });
    expect(screen.getByTestId('topbar-pubg-status')).toHaveTextContent('PUBG 运行中');

    // onRoughCutStatus -> RoughCutQueuePanel mounts at top of library even while matches.length === 0
    act(() => {
      capturedHandlers?.onRoughCutStatus?.(
        makeRoughCutJob({
          job_id: 'app-cutting-1',
          map_name: 'Erangel',
          label: 'Erangel 空库粗剪测试',
          phase: 'cutting',
          completed_clips: 2,
          total_clips: 5,
        }),
      );
    });
    expect(screen.getByTestId('rough-cut-queue-panel')).toBeInTheDocument();
    expect(screen.getByText(/正在粗剪 2\/5 段/)).toBeInTheDocument();
    expect(screen.getByText('等待 PUBG 对局自动录屏与粗剪')).toBeInTheDocument();

    // onUpdateAvailable -> LeftRail update red dot appears
    act(() => {
      capturedHandlers?.onUpdateAvailable?.(makeUpdateAvailable());
    });
    expect(screen.getByTestId('leftrail-update-dot')).toBeInTheDocument();

    // onUpdateProgress -> store receives download progress
    act(() => {
      capturedHandlers?.onUpdateProgress?.({
        downloaded_bytes: 2048,
        total_bytes: 4096,
        percent: 50,
        stage: 'downloading',
      });
    });
    expect(useAppStore.getState().updateProgress).toEqual({
      downloaded_bytes: 2048,
      total_bytes: 4096,
      percent: 50,
      stage: 'downloading',
    });

    // onPubgReplayAlert(disabled_while_running) -> opens modal AND persistent slim amber banner
    act(() => {
      capturedHandlers?.onPubgReplayAlert?.({
        status: 'disabled_while_running',
        ini_path:
          'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
        was_readonly_restored: false,
        message: '检测到 PUBG 正在运行且回放录制已关闭',
      });
    });

    expect(screen.getByTestId('pubg-replay-alert-modal')).toBeInTheDocument();
    const banner = screen.getByTestId('pubg-replay-warning-banner');
    expect(banner).toBeInTheDocument();
    expect(within(banner).getByText('设置 → 游戏玩法 → 功能 → 回放')).toBeInTheDocument();

    await user.click(within(banner).getByRole('button', { name: /重新检查/ }));
    expect(checkPubgReplaySpy).toHaveBeenCalledWith(false);
  });

  it('lists all 4 active workloads in App close-confirm-modal and forwards update/exit reason to confirmAppExit', async () => {
    const user = userEvent.setup();
    let capturedHandlers: SubscribeEventHandlers | undefined;
    mockIpc.subscribeEvents.mockImplementation(async (handlers: SubscribeEventHandlers) => {
      capturedHandlers = handlers;
      return () => {};
    });

    const bootstrapSpy = vi.fn().mockResolvedValue(undefined);
    const confirmAppExitSpy = vi.fn(async (reason?: string) =>
      originalActions.confirmAppExit(reason),
    );

    useAppStore.setState({
      bootstrap: bootstrapSpy as unknown as typeof originalActions.bootstrap,
      confirmAppExit: confirmAppExitSpy as unknown as typeof originalActions.confirmAppExit,
    });

    render(<App />);
    expect(capturedHandlers).toBeDefined();

    // 1. Update reason with all 4 workloads active
    act(() => {
      capturedHandlers?.onCloseConfirmNeeded?.({
        active_count: 4,
        active_uploads: 2,
        is_recording: true,
        active_rough_cuts: true,
        active_export: true,
        reason: 'update',
      });
    });

    const updateModal = screen.getByTestId('close-confirm-modal');
    expect(within(updateModal).getByText('更新前确认')).toBeInTheDocument();
    expect(within(updateModal).getByText('后台上传')).toBeInTheDocument();
    expect(within(updateModal).getByText(/2 个视频正在上传中/)).toBeInTheDocument();
    expect(within(updateModal).getByText('正在录屏')).toBeInTheDocument();
    expect(within(updateModal).getByText('正在粗剪')).toBeInTheDocument();
    expect(within(updateModal).getByText('正在合成导出')).toBeInTheDocument();

    await user.click(within(updateModal).getByRole('button', { name: /停止任务并更新重启/ }));
    expect(confirmAppExitSpy).toHaveBeenCalledWith('update');
    expect(mockIpc.confirmAppExit).toHaveBeenCalledWith('update');

    // 2. Exit reason with all 4 workloads active
    act(() => {
      useAppStore.getState().setCloseConfirmOpen(false);
    });
    act(() => {
      capturedHandlers?.onCloseConfirmNeeded?.({
        active_count: 4,
        active_uploads: 1,
        is_recording: true,
        active_rough_cuts: true,
        active_export: true,
        reason: 'exit',
      });
    });

    const exitModal = screen.getByTestId('close-confirm-modal');
    expect(within(exitModal).getByText('退出确认')).toBeInTheDocument();
    expect(within(exitModal).getByText('后台上传')).toBeInTheDocument();
    expect(within(exitModal).getByText(/1 个视频正在上传中/)).toBeInTheDocument();
    expect(within(exitModal).getByText('正在录屏')).toBeInTheDocument();
    expect(within(exitModal).getByText('正在粗剪')).toBeInTheDocument();
    expect(within(exitModal).getByText('正在合成导出')).toBeInTheDocument();

    await user.click(within(exitModal).getByRole('button', { name: /停止任务并退出/ }));
    expect(confirmAppExitSpy).toHaveBeenCalledWith('exit');
    expect(mockIpc.confirmAppExit).toHaveBeenCalledWith('exit');
  });
});
