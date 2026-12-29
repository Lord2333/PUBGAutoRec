import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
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

import { DEFAULT_APP_CONFIG } from '@/lib/ipc';
import { INITIAL_STORE_STATE, useAppStore } from '@/store/useAppStore';
import { TopBar } from '@/components/TopBar';
import { SettingsModal } from '@/components/SettingsModal';
import type {
  AppConfig,
  DiagnosticSummaryPreview,
  GpuDiagnostics,
  ResolvedPaths,
} from '@/types/ipc';

const originalActions = (() => {
  const state = useAppStore.getState();
  return {
    refreshGpuDiagnostics: state.refreshGpuDiagnostics,
    setObsGpuPreference: state.setObsGpuPreference,
    refreshDiagnosticSummary: state.refreshDiagnosticSummary,
    exportDiagnosticZip: state.exportDiagnosticZip,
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

function makeHybridGpuDiagnostics(
  overrides: Partial<GpuDiagnostics> = {},
): GpuDiagnostics {
  return {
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
    obs_gpu_preference: 'not_set',
    obs_actual_d3d11_adapter: 'AMD Radeon(TM) 780M Graphics',
    nvenc_cuda_fallback: true,
    obs_running_on_igpu: true,
    is_managed_portable_obs: true,
    restart_pending: false,
    warning_message: '检测到双显卡笔记本上 OBS 运行在核显上',
    ...overrides,
  };
}

function makeDiagnosticSummary(
  overrides: Partial<DiagnosticSummaryPreview> = {},
): DiagnosticSummaryPreview {
  return {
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
        message: '核显',
      },
    ],
    obs_logs_available: true,
    ...overrides,
  };
}

beforeEach(() => {
  vi.clearAllMocks();

  const defaultConfig = makeConfig();
  const defaultPaths = makePaths();
  const defaultGpu = makeHybridGpuDiagnostics();
  const defaultDiag = makeDiagnosticSummary();

  mockIpc.saveAppConfig.mockImplementation(async (cfg: AppConfig) => ({
    config: cfg,
    paths: defaultPaths,
    warnings: [],
  }));
  mockIpc.listObsAudioDevices.mockResolvedValue({ desktop: [], mic: [] });
  mockIpc.checkPubgStatus.mockResolvedValue(false);
  mockIpc.getGpuDiagnostics.mockResolvedValue(defaultGpu);
  mockIpc.setObsGpuPreference.mockResolvedValue({
    ...defaultGpu,
    restart_pending: true,
  });
  mockIpc.getDiagnosticSummary.mockResolvedValue(defaultDiag);
  mockIpc.exportDiagnosticZip.mockResolvedValue({
    zip_path: 'D:\\PUBGAutoRec\\logs\\diag.zip',
    size_bytes: 20480,
    included_files: ['agent.md'],
    anomaly_count: 1,
  });
  mockIpc.pickSaveZipPath.mockResolvedValue(null);

  useAppStore.setState({
    ...structuredClone(INITIAL_STORE_STATE),
    ...originalActions,
    initialized: true,
    appDisplayVersion: 'alpha0.4',
    appSemver: '0.4.0-alpha.4',
    config: defaultConfig,
    paths: defaultPaths,
    obsState: { state: 'idle' },
    pubgRunning: true,
    storageStats: {
      cache_bytes: 120 * 1024 * 1024,
      clips_bytes: 45 * 1024 * 1024,
      exports_bytes: 10 * 1024 * 1024,
    },
    gpuDiagnostics: null,
    diagnosticSummary: null,
  });
});

afterEach(() => {
  cleanup();
});

describe('Alpha0.4 TopBar & SettingsModal', () => {
  it('places TopBar PUBG status pill on the right between storage telemetry and OBS pill at unified 12px size', () => {
    render(<TopBar />);

    const storage = screen.getByTestId('topbar-storage-stats');
    const pubg = screen.getByTestId('topbar-pubg-status');
    const obs = screen.getByTestId('topbar-obs-status');

    expect(
      storage.compareDocumentPosition(pubg) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      pubg.compareDocumentPosition(obs) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();

    expect(pubg.className).toContain('text-[12px]');
    expect(pubg.className).toContain('whitespace-nowrap');
    expect(obs.className).toContain('whitespace-nowrap');
    expect(storage.className).toContain('whitespace-nowrap');

    // Left brand area holds only brand name + alpha0.4 version badge, not PUBG status
    const header = screen.getByRole('banner');
    const leftContainer = header.firstElementChild as HTMLElement;
    const rightContainer = header.lastElementChild as HTMLElement;
    expect(within(leftContainer).getByText('PUBGAutoRec')).toBeInTheDocument();
    expect(within(leftContainer).getByText('alpha0.4')).toBeInTheDocument();
    expect(within(leftContainer).queryByTestId('topbar-pubg-status')).not.toBeInTheDocument();
    expect(within(rightContainer).getByTestId('topbar-pubg-status')).toBeInTheDocument();
  });

  it('fixes SettingsModal Flexbox chain so TabBar never shrinks or scrolls vertically', () => {
    render(<SettingsModal isOpen={true} onClose={vi.fn()} />);

    const dialog = screen.getByRole('dialog', { name: '系统设置' });
    const header = dialog.firstElementChild as HTMLElement;
    const footer = dialog.lastElementChild as HTMLElement;
    const tablist = screen.getByRole('tablist', { name: '设置分类' });
    const tabpanel = screen.getByRole('tabpanel');

    expect(header.className).toContain('shrink-0');
    expect(footer.className).toContain('shrink-0');
    expect(tablist.className).toContain('shrink-0');
    expect(tablist.className).toContain('overflow-x-auto');
    expect(tablist.className).toContain('overflow-y-hidden');
    expect(tabpanel.className).toContain('flex-1');
    expect(tabpanel.className).toContain('min-h-0');

    const tabs = screen.getAllByRole('tab');
    expect(tabs).toHaveLength(6);
    for (const tab of tabs) {
      expect(tab.className).toContain('shrink-0');
      expect(tab.className).toContain('whitespace-nowrap');
    }
  });

  it('renders 4th WindowWgc capture mode, hybrid GPU card with opt-in Optimus buttons, and About diagnostic ZIP card', async () => {
    const user = userEvent.setup();
    const gpuFixture = makeHybridGpuDiagnostics();
    const diagFixture = makeDiagnosticSummary();
    const refreshGpuSpy = vi.fn().mockResolvedValue(gpuFixture);
    const refreshDiagSpy = vi.fn().mockResolvedValue(diagFixture);
    const setObsGpuPrefSpy = vi.fn().mockResolvedValue(null);
    const exportDiagSpy = vi.fn().mockResolvedValue({
      zip_path: 'D:\\PUBGAutoRec\\logs\\diag.zip',
      size_bytes: 20480,
      included_files: ['agent.md'],
      anomaly_count: 1,
    });
    mockIpc.pickSaveZipPath.mockResolvedValueOnce(
      'C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip',
    );

    useAppStore.setState({
      gpuDiagnostics: gpuFixture,
      diagnosticSummary: diagFixture,
      refreshGpuDiagnostics: refreshGpuSpy,
      refreshDiagnosticSummary: refreshDiagSpy,
      setObsGpuPreference: setObsGpuPrefSpy,
      exportDiagnosticZip: exportDiagSpy,
    });

    render(<SettingsModal isOpen={true} onClose={vi.fn()} />);

    // Switch to 录制与热键 tab -> auto-calls refreshGpuDiagnostics
    await user.click(screen.getByRole('tab', { name: /录制与热键/ }));
    expect(refreshGpuSpy).toHaveBeenCalledTimes(1);

    // 4th WindowWgc capture mode in 2x2 grid with explicit windowed vs fullscreen guidance
    const wgcBtn = screen.getByRole('button', { name: /窗口捕获 \(WGC 无注入\)/ });
    expect(wgcBtn.parentElement?.className).toContain('sm:grid-cols-2');
    expect(wgcBtn).toHaveTextContent(
      '推荐无边框窗口/窗口化玩家使用；独占全屏请优先使用「游戏窗口」或「全屏游戏」',
    );
    await user.click(wgcBtn);
    expect(wgcBtn).toHaveAttribute('aria-pressed', 'true');

    // GPU / Optimus card displays adapters, active OBS 30.2.3 encoder ID, D3D11 adapter, amber warning & disclaimer
    const gpuCard = screen.getByTestId('settings-gpu-card');
    expect(gpuCard).toHaveTextContent('jim_nvenc');
    expect(gpuCard).toHaveTextContent('AMD Radeon(TM) 780M Graphics');
    expect(gpuCard).toHaveTextContent('NVIDIA GeForce RTX 4070 Laptop GPU');
    expect(screen.getByTestId('settings-gpu-warning')).toHaveTextContent(
      '检测到双显卡笔记本上 OBS 运行在核显上',
    );
    expect(gpuCard).toHaveTextContent(
      '仅写入当前用户 HKCU\\...\\UserGpuPreferences 指向当前 obs64.exe 路径，网吧/U 盘换机可随时一键移除，不会静默写入',
    );

    await user.click(screen.getByRole('button', { name: /锁定便携 OBS 使用高性能独显/ }));
    expect(setObsGpuPrefSpy).toHaveBeenCalledWith('high_performance');
    await user.click(screen.getByRole('button', { name: /移除显卡偏好/ }));
    expect(setObsGpuPrefSpy).toHaveBeenCalledWith('remove');

    // Switch to 关于 tab -> auto-calls refreshDiagnosticSummary
    await user.click(screen.getByRole('tab', { name: /关于/ }));
    expect(refreshDiagSpy).toHaveBeenCalledTimes(1);

    const diagCard = screen.getByTestId('settings-diagnostic-card');
    expect(diagCard).toHaveTextContent(
      '本次会话：已录制 2 段（02:05）· 粗剪 1 局 / 6 片段 · 导出 1 次',
    );
    expect(screen.getByTestId('settings-diagnostic-anomaly-badge')).toHaveTextContent(
      '1 项异常',
    );
    expect(diagCard).toHaveTextContent(
      '诊断包内置 agent.md 指引与脱敏日志，可直接拖给 AI 或开发者定位问题（已自动抹除密码、Cookie 与系统用户名）',
    );
    expect(screen.getByRole('checkbox', { name: /附带便携 OBS 日志/ })).toBeChecked();

    await user.click(screen.getByRole('button', { name: /导出诊断包 \(\.zip\)/ }));
    expect(mockIpc.pickSaveZipPath).toHaveBeenCalledWith(
      expect.stringMatching(/^PUBGAutoRec-diag-\d{8}-\d{6}\.zip$/),
    );
    expect(exportDiagSpy).toHaveBeenCalledWith(
      'C:\\Users\\Test\\Desktop\\PUBGAutoRec-diag-20261229-120000.zip',
      true,
      true,
    );

    await user.click(screen.getByRole('button', { name: /快速导出到 logs 并打开/ }));
    expect(exportDiagSpy).toHaveBeenCalledWith(null, true, true);
    expect(mockIpc.saveAppConfig).not.toHaveBeenCalled();
  });

  it('handles restart_pending, busy disabled states, external OBS guard, includeObsLogs toggle, and window_wgc save', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    const refreshGpuSpy = vi.fn().mockResolvedValue(null);
    const refreshDiagSpy = vi.fn().mockResolvedValue(null);
    const exportDiagSpy = vi.fn().mockResolvedValue(null);

    useAppStore.setState({
      gpuDiagnostics: makeHybridGpuDiagnostics({
        restart_pending: true,
        is_managed_portable_obs: true,
      }),
      diagnosticSummary: makeDiagnosticSummary({
        anomaly_count: 0,
        anomalies: [],
      }),
      updatingGpuPreference: true,
      exportingDiagnostic: false,
      refreshGpuDiagnostics: refreshGpuSpy,
      refreshDiagnosticSummary: refreshDiagSpy,
      exportDiagnosticZip: exportDiagSpy,
    });

    render(<SettingsModal isOpen={true} onClose={onClose} />);

    // Recording tab: restart_pending indicator visible and buttons disabled while updatingGpuPreference=true
    await user.click(screen.getByRole('tab', { name: /录制与热键/ }));
    expect(screen.getByTestId('settings-gpu-restart-pending')).toBeInTheDocument();
    expect(
      screen.getByRole('button', { name: /锁定便携 OBS 使用高性能独显/ }),
    ).toBeDisabled();
    expect(screen.getByRole('button', { name: /移除显卡偏好/ })).toBeDisabled();

    // External BYO OBS must NOT render Optimus registry buttons
    act(() => {
      useAppStore.setState({
        updatingGpuPreference: false,
        gpuDiagnostics: makeHybridGpuDiagnostics({
          is_managed_portable_obs: false,
          restart_pending: false,
        }),
      });
    });
    expect(
      screen.queryByRole('button', { name: /锁定便携 OBS 使用高性能独显/ }),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /移除显卡偏好/ })).not.toBeInTheDocument();

    // Select window_wgc before switching to About
    await user.click(screen.getByRole('button', { name: /窗口捕获 \(WGC 无注入\)/ }));

    // About tab: no anomaly badge when anomaly_count === 0; uncheck OBS logs; cancelled save dialog is a no-op
    await user.click(screen.getByRole('tab', { name: /关于/ }));
    expect(screen.queryByTestId('settings-diagnostic-anomaly-badge')).not.toBeInTheDocument();

    const includeLogsCheckbox = screen.getByRole('checkbox', { name: /附带便携 OBS 日志/ });
    await user.click(includeLogsCheckbox);
    expect(includeLogsCheckbox).not.toBeChecked();

    mockIpc.pickSaveZipPath.mockResolvedValueOnce(null);
    await user.click(screen.getByRole('button', { name: /导出诊断包 \(\.zip\)/ }));
    expect(exportDiagSpy).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: /快速导出到 logs 并打开/ }));
    expect(exportDiagSpy).toHaveBeenCalledWith(null, false, true);

    // Buttons disabled while exportingDiagnostic is true
    act(() => {
      useAppStore.setState({ exportingDiagnostic: true });
    });
    expect(screen.getByRole('button', { name: /导出诊断包 \(\.zip\)/ })).toBeDisabled();
    expect(screen.getByRole('button', { name: /快速导出到 logs 并打开/ })).toBeDisabled();

    // Save persists capture_mode = 'window_wgc'
    await user.click(screen.getByRole('button', { name: /保存设置/ }));
    await waitFor(() => {
      expect(mockIpc.saveAppConfig).toHaveBeenCalledTimes(1);
    });
    const saved = mockIpc.saveAppConfig.mock.calls[0][0] as AppConfig;
    expect(saved.capture_mode).toBe('window_wgc');
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
