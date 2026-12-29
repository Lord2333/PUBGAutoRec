import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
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
    toAssetUrl: vi.fn((filePath: string) => `asset://localhost/${encodeURIComponent(filePath)}`),
    ipc: mockIpc,
  };
});

vi.mock('qrcode', () => ({
  default: {
    toDataURL: vi.fn().mockResolvedValue('data:image/png;base64,MOCK_QR'),
  },
}));

import QRCode from 'qrcode';
import { DEFAULT_APP_CONFIG } from '@/lib/ipc';
import { INITIAL_STORE_STATE, useAppStore } from '@/store/useAppStore';
import { SettingsModal } from '@/components/SettingsModal';
import { MontageView } from '@/components/MontageView';
import type {
  AppConfig,
  MatchManifest,
  PluginAuthResult,
  PluginManifest,
  ResolvedPaths,
} from '@/types/ipc';

function makeConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  const base = structuredClone(DEFAULT_APP_CONFIG);
  return {
    ...base,
    close_to_tray: base.close_to_tray ?? true,
    auto_enable_pubg_replay: base.auto_enable_pubg_replay ?? true,
    desktop_audio_device_id: base.desktop_audio_device_id ?? 'default',
    mic_audio_device_id: base.mic_audio_device_id ?? 'default',
    capture_pubg_audio_track: base.capture_pubg_audio_track ?? false,
    default_export_audio_mode: base.default_export_audio_mode ?? 'all',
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
      ...(base.plugins ?? { ephemeral_auth_on_exit: false, last_plugin_id: null }),
      ...(overrides.plugins ?? {}),
    },
    updater: {
      ...(base.updater ?? {
        auto_check_on_startup: true,
        include_prerelease: true,
        source: 'github',
        mirror_preset: 'gh_proxy',
        custom_mirror_url: '',
      }),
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
    demos_dir: 'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Demos',
    watermark_image: null,
    plugins_dir: 'D:\\PUBGAutoRec\\plugins',
    ...overrides,
  };
}

function makeTwoMatches(): MatchManifest[] {
  return [
    {
      schema_version: 1,
      match_id: 'match-erangel-1',
      folder_name: '2026-12-28_20-15-30_Erangel_4K_#3',
      started_at_ms: 1798460130000,
      map_raw: 'Baltic_Main',
      map_name: 'Erangel',
      mode: 'squad-fpp',
      player_name: 'PlayerA',
      kills: 4,
      rank: 3,
      match_duration_sec: 1660,
      clips: [
        {
          id: 'clip_01',
          file: 'clip_01.mp4',
          match_start_sec: 270,
          match_end_sec: 328,
          duration_sec: 58,
          trim_start_sec: 15,
          trim_end_sec: 53,
          selected: true,
          favorite: true,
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
            {
              id: 'evt_2',
              event_type: 'kill',
              match_time_sec: 318,
              offset_in_clip_sec: 48,
              actor: 'PlayerA',
              target: 'EnemyB',
              self_inflicted: false,
            },
          ],
        },
      ],
    },
    {
      schema_version: 1,
      match_id: 'match-taego-2',
      folder_name: '2026-12-28_19-42-10_Taego_2K_#12',
      started_at_ms: 1798458130000,
      map_raw: 'Tiger_Main',
      map_name: 'Taego',
      mode: 'squad-fpp',
      player_name: 'PlayerA',
      kills: 2,
      rank: 12,
      match_duration_sec: 1200,
      clips: [
        {
          id: 'clip_02',
          file: 'clip_02.mp4',
          match_start_sec: 500,
          match_end_sec: 545,
          duration_sec: 45,
          trim_start_sec: 10,
          trim_end_sec: 40,
          selected: true,
          favorite: false,
          events: [
            {
              id: 'evt_3',
              event_type: 'death',
              match_time_sec: 530,
              offset_in_clip_sec: 30,
              actor: 'PlayerA',
              target: 'PlayerA',
              self_inflicted: true,
            },
          ],
        },
      ],
    },
  ];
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

function makeSamplePlugins(): PluginManifest[] {
  return [
    {
      api_version: 1,
      id: 'pan115',
      name: '115 网盘',
      version: '0.2.0',
      category: 'cloud_drive',
      description: '扫码直连 115 网盘，支持秒传与阿里云 OSS 分片直传',
      runtime: 'native',
      entry: { windows: 'pan115-uploader.exe', unix: 'pan115-uploader' },
      args: [],
      auth: {
        mode: 'qr_or_cookie',
        login_fields: [
          {
            key: 'login_app',
            label: '扫码终端（防互踢）',
            type: 'select',
            default: 'alipaymini',
            options: [
              { value: 'alipaymini', label: '支付宝小程序' },
              { value: 'tv', label: 'TV 端' },
            ],
          },
          {
            key: 'cookie_override',
            label: '或直接粘贴 Cookie（可选）',
            type: 'password',
            required: false,
            placeholder: 'UID=...; CID=...',
          },
        ],
      },
      upload_fields: [],
      capabilities: { supports_progress: true, supports_cancel: true },
    },
    {
      api_version: 1,
      id: 'bilibili',
      name: 'B 站投稿',
      version: '0.2.0',
      category: 'social',
      description: 'TV 端扫码登录 + upos 多线路分片直传',
      runtime: 'native',
      entry: { windows: 'bilibili-uploader.exe', unix: 'bilibili-uploader' },
      args: [],
      auth: {
        mode: 'qr',
        login_fields: [],
      },
      upload_fields: [],
      capabilities: { supports_progress: true, supports_cancel: true },
    },
    {
      api_version: 1,
      id: 'douyin-assist',
      name: '抖音发布助手',
      version: '0.2.0',
      category: 'assistant',
      description: '一键复制标题与话题，打开创作者发布页并高亮定位成片',
      runtime: 'native',
      entry: { windows: 'douyin-assist.exe', unix: 'douyin-assist' },
      args: [],
      auth: {
        mode: 'none',
        login_fields: [],
      },
      upload_fields: [],
      capabilities: { supports_progress: false, supports_cancel: false },
    },
  ];
}

beforeEach(() => {
  vi.clearAllMocks();

  const defaultConfig = makeConfig();
  const defaultPaths = makePaths();

  mockIpc.saveAppConfig.mockImplementation(async (cfg: AppConfig) => ({
    config: cfg,
    paths: defaultPaths,
    warnings: [],
  }));
  mockIpc.copyWatermarkToPortable.mockResolvedValue('./assets/watermark.png');
  mockIpc.saveMontageDraft.mockResolvedValue(undefined);
  mockIpc.startExport.mockResolvedValue({
    job_id: 'job_montage_1',
    output_path: 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Montage.mp4',
  });
  mockIpc.subscribeEvents.mockResolvedValue(() => {});
  mockIpc.openFolder.mockResolvedValue(undefined);
  mockIpc.listPlugins.mockResolvedValue({ plugins: [], warnings: [] });
  mockIpc.pluginAuthStatus.mockImplementation(async (pluginId: string) => ({
    plugin_id: pluginId,
    logged_in: false,
    account_name: null,
    message: null,
  }));
  mockIpc.pluginAuthLogin.mockImplementation(async (pluginId: string) => ({
    plugin_id: pluginId,
    logged_in: true,
    account_name: '测试账号',
    message: '绑定成功',
  }));
  mockIpc.cancelPluginAuth.mockResolvedValue(undefined);
  mockIpc.pluginAuthLogout.mockImplementation(async (pluginId: string) => ({
    plugin_id: pluginId,
    logged_in: false,
    account_name: null,
    message: '已清除凭证',
  }));
  mockIpc.openExternalUrl.mockResolvedValue(undefined);
  mockIpc.checkPubgStatus.mockResolvedValue(false);
  mockIpc.checkPubgReplaySetting.mockResolvedValue({
    status: 'enabled',
    ini_path: 'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
    was_readonly_restored: false,
    message: 'PUBG 回放（Demo）录制已开启',
  });
  mockIpc.listObsAudioDevices.mockResolvedValue({ desktop: [], mic: [] });
  mockIpc.retryRoughCut.mockResolvedValue(undefined);
  mockIpc.dismissRoughCutJob.mockResolvedValue(undefined);
  mockIpc.checkForUpdates.mockResolvedValue({
    current_version: '0.4.0-alpha.4',
    has_update: false,
    can_auto_apply: false,
    latest_tag: 'alpha0.4',
    latest_version: '0.4.0-alpha.4',
    prerelease: true,
    published_at: null,
    notes: '',
    release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases',
    download_url: null,
    sha256: null,
    size_bytes: null,
    source_used: 'github',
  });
  mockIpc.downloadAndApplyUpdate.mockResolvedValue(undefined);
  mockIpc.cancelUpdateDownload.mockResolvedValue(undefined);
  mockIpc.confirmAppExit.mockResolvedValue(undefined);
  mockIpc.getGpuDiagnostics.mockResolvedValue({
    adapters: [],
    is_hybrid_laptop: false,
    selected_encoder: 'jim_nvenc',
    selected_encoder_id: 'jim_nvenc',
    encoder_probes: [],
    obs_gpu_preference: 'not_set',
    obs_actual_d3d11_adapter: null,
    nvenc_cuda_fallback: false,
    obs_running_on_igpu: false,
    is_managed_portable_obs: true,
    restart_pending: false,
    warning_message: null,
  });
  mockIpc.setObsGpuPreference.mockImplementation(
    async (mode: 'high_performance' | 'remove') => ({
      adapters: [],
      is_hybrid_laptop: true,
      selected_encoder: 'jim_nvenc',
      selected_encoder_id: 'jim_nvenc',
      encoder_probes: [],
      obs_gpu_preference: mode === 'high_performance' ? 'high_performance' : 'not_set',
      obs_actual_d3d11_adapter: null,
      nvenc_cuda_fallback: false,
      obs_running_on_igpu: false,
      is_managed_portable_obs: true,
      restart_pending: true,
      warning_message: null,
    }),
  );
  mockIpc.getDiagnosticSummary.mockResolvedValue({
    segment_count: 0,
    total_recorded_sec: 0,
    rough_cut_matches: 0,
    rough_cut_clips: 0,
    export_count: 0,
    anomaly_count: 0,
    anomalies: [],
    obs_logs_available: true,
  });
  mockIpc.exportDiagnosticZip.mockResolvedValue({
    zip_path: 'D:\\PUBGAutoRec\\logs\\PUBGAutoRec-diag-20261229-120000.zip',
    size_bytes: 16384,
    included_files: ['agent.md', 'summary.json'],
    anomaly_count: 0,
  });
  mockIpc.pickSaveZipPath.mockResolvedValue(null);

  useAppStore.setState({
    ...structuredClone(INITIAL_STORE_STATE),
    initialized: true,
    appDisplayVersion: 'alpha0.4',
    appSemver: '0.4.0-alpha.4',
    config: defaultConfig,
    paths: defaultPaths,
    matches: [],
    montageDraft: { schema_version: 1, items: [] },
  });
});

afterEach(() => {
  cleanup();
});

describe('SettingsModal', () => {
  it('returns null when closed', () => {
    const { container } = render(
      <SettingsModal isOpen={false} onClose={vi.fn()} />,
    );
    expect(container.firstChild).toBeNull();
  });

  it('toggles watermark text/image modes, copies portable image, updates text & opacity, and saves exact WatermarkConfig', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();

    mockIpc.pickImageFile.mockResolvedValue('C:\\Users\\Netcafe\\Downloads\\brand.png');
    mockIpc.copyWatermarkToPortable.mockResolvedValue('./assets/watermark.png');

    render(<SettingsModal isOpen={true} onClose={onClose} />);

    // Version badge in footer matches alpha0.4 (0.4.0-alpha.4)
    expect(screen.getByText('PUBGAutoRec alpha0.4 (0.4.0-alpha.4)')).toBeInTheDocument();

    // Switch to 自定义水印 tab
    await user.click(screen.getByRole('tab', { name: /自定义水印/ }));

    // Enable watermark
    const enableToggle = screen.getByLabelText(/启用水印/);
    expect(enableToggle).not.toBeChecked();
    await user.click(enableToggle);
    expect(enableToggle).toBeChecked();

    // Default mode is 文字水印 -> text fields visible, image fields absent
    expect(screen.getByLabelText('水印文字')).toBeInTheDocument();
    expect(screen.getByLabelText('字号')).toBeInTheDocument();
    expect(screen.getByLabelText('文字颜色')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /选择图片/ })).not.toBeInTheDocument();

    // Switch to 图片水印 -> image fields visible, text fields absent
    await user.click(screen.getByRole('button', { name: /图片水印/ }));
    expect(screen.queryByLabelText('水印文字')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /选择图片/ })).toBeInTheDocument();
    expect(screen.getByLabelText(/复制到便携目录/)).toBeChecked();
    const scaleSlider = screen.getByLabelText(/宽度缩放 %/);
    expect(scaleSlider).toBeInTheDocument();

    // Pick image while portable copy is enabled -> invokes copyWatermarkToPortable
    await user.click(screen.getByRole('button', { name: /选择图片/ }));
    await waitFor(() => {
      expect(mockIpc.copyWatermarkToPortable).toHaveBeenCalledWith(
        'C:\\Users\\Netcafe\\Downloads\\brand.png',
      );
    });
    expect(screen.getByLabelText('水印图片路径')).toHaveValue('./assets/watermark.png');

    // Preview must resolve against allowlisted portable path (with native OS separators), not raw Downloads path
    const previewImg = within(screen.getByTestId('watermark-preview')).getByAltText('水印预览');
    expect(previewImg).toHaveAttribute(
      'src',
      `asset://localhost/${encodeURIComponent('D:\\PUBGAutoRec\\assets\\watermark.png')}`,
    );

    // Adjust image width scale %
    fireEvent.change(scaleSlider, { target: { value: '20' } });

    // Switch back to 文字水印 -> text fields restored
    await user.click(screen.getByRole('button', { name: /文字水印/ }));
    const textInput = screen.getByLabelText('水印文字');
    await user.clear(textInput);
    await user.type(textInput, '下饭时刻');

    const fontSizeInput = screen.getByLabelText('字号');
    fireEvent.change(fontSizeInput, { target: { value: '36' } });

    const colorInput = screen.getByLabelText('文字颜色');
    fireEvent.change(colorInput, { target: { value: '#F5A623' } });

    // Position top_left, margins, and opacity 60% -> 0.6
    await user.click(screen.getByRole('button', { name: '左上' }));
    fireEvent.change(screen.getByLabelText('横向边距'), { target: { value: '32' } });
    fireEvent.change(screen.getByLabelText('纵向边距'), { target: { value: '18' } });
    const opacitySlider = screen.getByLabelText('透明度');
    fireEvent.change(opacitySlider, { target: { value: '60' } });

    // Live 16:9 mini preview shows updated watermark text
    const preview = screen.getByTestId('watermark-preview');
    expect(within(preview).getByText('下饭时刻')).toBeInTheDocument();

    // Click 保存设置 and assert exact WatermarkConfig sent to ipc.saveAppConfig
    await user.click(screen.getByRole('button', { name: /保存设置/ }));

    await waitFor(() => {
      expect(mockIpc.saveAppConfig).toHaveBeenCalledTimes(1);
    });

    const savedArg = mockIpc.saveAppConfig.mock.calls[0][0] as AppConfig;
    expect(savedArg.watermark).toEqual({
      enabled: true,
      mode: 'text',
      text: '下饭时刻',
      font_size: 36,
      color: '#F5A623',
      font_path: null,
      image_path: './assets/watermark.png',
      scale_percent: 20,
      position: 'top_left',
      margin_x: 32,
      margin_y: 18,
      opacity: 0.6,
    });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('resets custom directories to portable defaults and updates recording/event settings', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();

    useAppStore.setState({
      config: makeConfig({
        cache_dir: 'E:\\CustomCache',
        clips_dir: 'E:\\CustomClips',
        export_dir: 'E:\\CustomExports',
        pubg_demos_dir: 'E:\\CustomDemos',
      }),
    });

    render(<SettingsModal isOpen={true} onClose={onClose} />);

    // Browse button invokes ipc.pickDirectory
    mockIpc.pickDirectory.mockResolvedValueOnce('F:\\NetcafeCache');
    await user.click(screen.getByRole('button', { name: /浏览 缓存目录/ }));
    await waitFor(() => {
      expect(screen.getByRole('textbox', { name: /^缓存目录/ })).toHaveValue('F:\\NetcafeCache');
    });

    // Reset portable paths on tab 1
    await user.click(screen.getByRole('button', { name: /恢复默认便携路径/ }));
    expect(screen.getByRole('textbox', { name: /^缓存目录/ })).toHaveValue('./cache');
    expect(screen.getByRole('textbox', { name: /^素材目录/ })).toHaveValue('./clips');
    expect(screen.getByRole('textbox', { name: /^导出目录/ })).toHaveValue('./exports');
    expect(screen.getByRole('textbox', { name: /^PUBG 回放目录/ })).toHaveValue('');

    // Switch to 事件与粗剪 and update merge_gap_sec
    await user.click(screen.getByRole('tab', { name: /事件与粗剪/ }));
    fireEvent.change(screen.getByLabelText('相邻事件自动合并间隔'), {
      target: { value: '30' },
    });

    // Switch to 录制与热键 and switch capture mode to display
    await user.click(screen.getByRole('tab', { name: /录制与热键/ }));
    await user.click(screen.getByRole('button', { name: /显示器捕获/ }));

    await user.click(screen.getByRole('button', { name: /保存设置/ }));

    await waitFor(() => {
      expect(mockIpc.saveAppConfig).toHaveBeenCalledTimes(1);
    });
    const savedArg = mockIpc.saveAppConfig.mock.calls[0][0] as AppConfig;
    expect(savedArg.cache_dir).toBe('./cache');
    expect(savedArg.clips_dir).toBe('./clips');
    expect(savedArg.export_dir).toBe('./exports');
    expect(savedArg.pubg_demos_dir).toBeNull();
    expect(savedArg.merge_gap_sec).toBe(30);
    expect(savedArg.capture_mode).toBe('display');
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('displays discovered plugins, actions, QR inline drawer, and saves ephemeral_auth_on_exit in 上传插件 tab', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    const samplePlugins = makeSamplePlugins();

    mockIpc.listPlugins.mockResolvedValue({
      plugins: samplePlugins.map((manifest) => ({
        manifest,
        dir: `D:\\PUBGAutoRec\\plugins\\${manifest.id}`,
        entry_path: `D:\\PUBGAutoRec\\plugins\\${manifest.id}\\${manifest.entry.windows}`,
      })),
      warnings: ['broken-plugin: 缺少必需字段 api_version'],
    });
    mockIpc.pluginAuthStatus.mockImplementation(async (pluginId: string) =>
      pluginId === 'pan115'
        ? {
            plugin_id: 'pan115',
            logged_in: true,
            account_name: '115用户_9527',
            message: '登录有效',
          }
        : {
            plugin_id: pluginId,
            logged_in: false,
            account_name: null,
            message: null,
          },
    );

    useAppStore.setState({
      plugins: samplePlugins,
      pluginWarnings: ['broken-plugin: 缺少必需字段 api_version'],
      pluginAuth: {
        pan115: {
          plugin_id: 'pan115',
          logged_in: true,
          account_name: '115用户_9527',
          message: '登录有效',
        },
        bilibili: {
          plugin_id: 'bilibili',
          logged_in: false,
          account_name: null,
          message: null,
        },
      },
    });

    render(<SettingsModal isOpen={true} onClose={onClose} />);

    // Click 5th tab 上传插件
    await user.click(screen.getByRole('tab', { name: /上传插件/ }));

    // Top bar: plugins_dir hint + refresh & open folder buttons
    expect(screen.getByText(/D:\\PUBGAutoRec\\plugins/)).toBeInTheDocument();
    const refreshBtn = screen.getByRole('button', { name: /刷新插件列表/ });
    const openDirBtn = screen.getByRole('button', { name: /打开 \.\/plugins\/ 目录/ });
    expect(refreshBtn).toBeInTheDocument();
    expect(openDirBtn).toBeInTheDocument();

    // Manifest warning box renders
    expect(screen.getByText(/broken-plugin: 缺少必需字段 api_version/)).toBeInTheDocument();

    // Verify all 3 discovered plugin cards render with badges & auth statuses
    const pan115Card = screen.getByTestId('plugin-card-pan115');
    expect(within(pan115Card).getByText('115 网盘')).toBeInTheDocument();
    expect(within(pan115Card).getByText('v0.2.0')).toBeInTheDocument();
    expect(within(pan115Card).getByText('网盘')).toBeInTheDocument();
    expect(within(pan115Card).getByText('115用户_9527')).toBeInTheDocument();

    const biliCard = screen.getByTestId('plugin-card-bilibili');
    expect(within(biliCard).getByText('B 站投稿')).toBeInTheDocument();
    expect(within(biliCard).getByText('视频平台')).toBeInTheDocument();
    expect(within(biliCard).getByText('未绑定')).toBeInTheDocument();

    const douyinCard = screen.getByTestId('plugin-card-douyin-assist');
    expect(within(douyinCard).getByText('抖音发布助手')).toBeInTheDocument();
    expect(within(douyinCard).getByText('发布助手')).toBeInTheDocument();
    expect(within(douyinCard).getByText('免登录')).toBeInTheDocument();
    expect(within(douyinCard).queryByRole('button', { name: /绑定账号/ })).not.toBeInTheDocument();

    // Clicking 打开 ./plugins/ 目录 calls ipc.openFolder('plugins')
    await user.click(openDirBtn);
    await waitFor(() => {
      expect(mockIpc.openFolder).toHaveBeenCalledWith('plugins', undefined);
    });

    // Clicking 刷新插件列表 invokes ipc.listPlugins
    await user.click(refreshBtn);
    await waitFor(() => {
      expect(mockIpc.listPlugins).toHaveBeenCalledTimes(1);
    });

    // Inline login drawer + QR rendering on bilibili card
    await user.click(within(biliCard).getByRole('button', { name: /绑定账号/ }));
    const biliDrawer = screen.getByTestId('plugin-login-drawer-bilibili');
    expect(biliDrawer).toBeInTheDocument();

    act(() => {
      useAppStore.setState({
        activeQr: {
          session_id: 'qr_1',
          plugin_id: 'bilibili',
          event_type: 'qr',
          qr_content: 'https://passport.bilibili.com/h5-app/passport/login/scan?navhide=1',
          status: 'waiting',
          hint: '请使用 B 站 App 扫码',
          expires_in_sec: 120,
          message: null,
        },
      });
    });

    const qrImg = await within(biliDrawer).findByAltText('登录二维码');
    expect(qrImg).toHaveAttribute('src', 'data:image/png;base64,MOCK_QR');

    await user.click(within(biliDrawer).getByRole('button', { name: '取消' }));
    expect(screen.queryByTestId('plugin-login-drawer-bilibili')).not.toBeInTheDocument();

    // Re-login drawer on pan115 renders login_fields and invokes ipc.pluginAuthLogin
    await user.click(within(pan115Card).getByRole('button', { name: /重登/ }));
    const pan115Drawer = screen.getByTestId('plugin-login-drawer-pan115');
    expect(within(pan115Drawer).getByLabelText(/扫码终端/)).toHaveValue('alipaymini');
    await user.type(
      within(pan115Drawer).getByLabelText(/Cookie/),
      'UID=1; CID=2; SEID=3',
    );
    await user.click(within(pan115Drawer).getByRole('button', { name: /确认绑定/ }));
    await waitFor(() => {
      expect(mockIpc.pluginAuthLogin).toHaveBeenCalledWith('pan115', {
        login_app: 'alipaymini',
        cookie_override: 'UID=1; CID=2; SEID=3',
      });
    });

    // Unbind action on logged-in pan115 card
    await user.click(within(pan115Card).getByRole('button', { name: /解绑/ }));
    await waitFor(() => {
      expect(mockIpc.pluginAuthLogout).toHaveBeenCalledWith('pan115');
    });

    // Toggle netcafe safety switch (下机即焚) and save
    const ephemeralToggle = screen.getByLabelText(
      /退出软件时自动清空所有插件登录凭证（下机即焚）/,
    );
    expect(ephemeralToggle).not.toBeChecked();
    await user.click(ephemeralToggle);
    expect(ephemeralToggle).toBeChecked();

    await user.click(screen.getByRole('button', { name: /保存设置/ }));

    await waitFor(() => {
      expect(mockIpc.saveAppConfig).toHaveBeenCalledTimes(1);
    });
    const savedArg = mockIpc.saveAppConfig.mock.calls[0][0] as AppConfig;
    expect(savedArg.plugins.ephemeral_auth_on_exit).toBe(true);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('renders clean empty state in 上传插件 tab when no plugins are installed', async () => {
    const user = userEvent.setup();

    useAppStore.setState({
      plugins: [],
      pluginWarnings: [],
    });

    render(<SettingsModal isOpen={true} onClose={vi.fn()} />);

    await user.click(screen.getByRole('tab', { name: /上传插件/ }));

    expect(screen.getByText(/尚未检测到上传插件/)).toBeInTheDocument();
    expect(screen.getByText(/PUBGAutoRec-plugins-alpha0\.4-win-x64\.zip/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /打开 \.\/plugins\/ 目录/ })).toBeInTheDocument();
  });

  it('ignores stale login resolution from plugin A after switching to plugin B and starting B login', async () => {
    const user = userEvent.setup();
    const samplePlugins = makeSamplePlugins();

    let resolvePan115!: (val: PluginAuthResult) => void;
    let resolveBili!: (val: PluginAuthResult) => void;

    mockIpc.pluginAuthLogin.mockImplementation((pluginId: string) => {
      if (pluginId === 'pan115') {
        return new Promise<PluginAuthResult>((resolve) => {
          resolvePan115 = resolve;
        });
      }
      return new Promise<PluginAuthResult>((resolve) => {
        resolveBili = resolve;
      });
    });

    useAppStore.setState({
      plugins: samplePlugins,
      pluginAuth: {
        pan115: { plugin_id: 'pan115', logged_in: false, account_name: null, message: null },
        bilibili: { plugin_id: 'bilibili', logged_in: false, account_name: null, message: null },
      },
    });

    render(<SettingsModal isOpen={true} onClose={vi.fn()} />);
    await user.click(screen.getByRole('tab', { name: /上传插件/ }));

    // Start QR login on plugin A (pan115)
    const pan115Card = screen.getByTestId('plugin-card-pan115');
    await user.click(within(pan115Card).getByRole('button', { name: /绑定账号/ }));
    const pan115Drawer = screen.getByTestId('plugin-login-drawer-pan115');
    await user.click(within(pan115Drawer).getByRole('button', { name: /扫码绑定/ }));

    // Switch to plugin B (bilibili) and start B login before A resolves
    const biliCard = screen.getByTestId('plugin-card-bilibili');
    await user.click(within(biliCard).getByRole('button', { name: /绑定账号/ }));
    expect(mockIpc.cancelPluginAuth).toHaveBeenCalledWith('pan115');

    const biliDrawer = screen.getByTestId('plugin-login-drawer-bilibili');
    await user.click(within(biliDrawer).getByRole('button', { name: /扫码绑定/ }));
    expect(within(biliDrawer).getByRole('button', { name: /等待扫码中/ })).toBeDisabled();

    // Now plugin A's cancelled login resolves with an error payload
    await act(async () => {
      resolvePan115({
        plugin_id: 'pan115',
        logged_in: false,
        account_name: null,
        message: '115 登录已取消',
      });
      await Promise.resolve();
    });

    // B's drawer must remain open, free of A's error, and still in-flight
    expect(screen.getByTestId('plugin-login-drawer-bilibili')).toBeInTheDocument();
    expect(within(biliDrawer).queryByText('115 登录已取消')).not.toBeInTheDocument();
    expect(within(biliDrawer).getByRole('button', { name: /等待扫码中/ })).toBeDisabled();

    // Completing B's login closes B's drawer and updates B's account display
    await act(async () => {
      resolveBili({
        plugin_id: 'bilibili',
        logged_in: true,
        account_name: 'UP主_测试',
        message: '绑定成功',
      });
      await Promise.resolve();
    });

    await waitFor(() => {
      expect(screen.queryByTestId('plugin-login-drawer-bilibili')).not.toBeInTheDocument();
    });
    expect(within(biliCard).getByText('UP主_测试')).toBeInTheDocument();
  });

  it('scopes activeQr strictly to expanded plugin and avoids re-encoding QR on qr_status poll updates', async () => {
    const user = userEvent.setup();
    const samplePlugins = makeSamplePlugins();
    const toDataUrlMock = vi.mocked(QRCode.toDataURL);

    useAppStore.setState({
      plugins: samplePlugins,
      pluginAuth: {
        pan115: { plugin_id: 'pan115', logged_in: false, account_name: null, message: null },
        bilibili: { plugin_id: 'bilibili', logged_in: false, account_name: null, message: null },
      },
    });

    render(<SettingsModal isOpen={true} onClose={vi.fn()} />);
    await user.click(screen.getByRole('tab', { name: /上传插件/ }));

    const biliCard = screen.getByTestId('plugin-card-bilibili');
    await user.click(within(biliCard).getByRole('button', { name: /绑定账号/ }));
    const biliDrawer = screen.getByTestId('plugin-login-drawer-bilibili');

    // Emit activeQr belonging to pan115 -> must NOT leak into bilibili drawer
    act(() => {
      useAppStore.getState().handlePluginQr({
        session_id: 'qr_pan115',
        plugin_id: 'pan115',
        event_type: 'qr',
        qr_content: 'https://115.com/qr/1',
        status: 'waiting',
        hint: '请使用 115 App 扫码',
        expires_in_sec: 120,
        message: null,
      });
    });

    expect(within(biliDrawer).queryByAltText('登录二维码')).not.toBeInTheDocument();
    expect(within(biliDrawer).queryByText('请使用 115 App 扫码')).not.toBeInTheDocument();
    expect(toDataUrlMock).not.toHaveBeenCalled();

    // Emit qr for bilibili -> encodes once
    act(() => {
      useAppStore.getState().handlePluginQr({
        session_id: 'qr_bili',
        plugin_id: 'bilibili',
        event_type: 'qr',
        qr_content: 'https://passport.bilibili.com/qr/1',
        status: 'waiting',
        hint: '请使用 B 站 App 扫码',
        expires_in_sec: 180,
        message: null,
      });
    });

    const qrImg = await within(biliDrawer).findByAltText('登录二维码');
    expect(qrImg).toHaveAttribute('src', 'data:image/png;base64,MOCK_QR');
    expect(toDataUrlMock).toHaveBeenCalledTimes(1);

    // Emit qr_status poll update for same QR -> updates status text WITHOUT re-encoding QR
    act(() => {
      useAppStore.getState().handlePluginQr({
        session_id: 'qr_bili',
        plugin_id: 'bilibili',
        event_type: 'qr_status',
        qr_content: null,
        status: 'scanned',
        hint: null,
        expires_in_sec: null,
        message: '已扫码，请在手机确认',
      });
    });

    expect(within(biliDrawer).getByText('已扫码，请在手机确认')).toBeInTheDocument();
    expect(within(biliDrawer).getByAltText('登录二维码')).toBeInTheDocument();
    expect(toDataUrlMock).toHaveBeenCalledTimes(1);

    // Emit new qr_content for bilibili -> re-encodes with new content
    act(() => {
      useAppStore.getState().handlePluginQr({
        session_id: 'qr_bili_2',
        plugin_id: 'bilibili',
        event_type: 'qr',
        qr_content: 'https://passport.bilibili.com/qr/2',
        status: 'waiting',
        hint: '二维码已刷新',
        expires_in_sec: 180,
        message: null,
      });
    });

    await waitFor(() => {
      expect(toDataUrlMock).toHaveBeenCalledTimes(2);
    });
    expect(toDataUrlMock).toHaveBeenLastCalledWith(
      'https://passport.bilibili.com/qr/2',
      { width: 200, margin: 2 },
    );

    // Switch drawer to pan115 while activeQr belongs to bilibili -> must NOT show bilibili QR/hint
    const pan115Card = screen.getByTestId('plugin-card-pan115');
    await user.click(within(pan115Card).getByRole('button', { name: /绑定账号/ }));
    const pan115Drawer = screen.getByTestId('plugin-login-drawer-pan115');
    expect(within(pan115Drawer).queryByAltText('登录二维码')).not.toBeInTheDocument();
    expect(within(pan115Drawer).queryByText('二维码已刷新')).not.toBeInTheDocument();
    expect(within(pan115Drawer).queryByText(/有效期约 180 秒/)).not.toBeInTheDocument();
  });

  it('renders dual audio device pickers, tray/replay toggles, and About tab with update red dot & source switcher', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();

    mockIpc.listObsAudioDevices.mockResolvedValue({
      desktop: [
        { id: 'default', name: 'Default' },
        { id: '{guid-vm}', name: 'Voicemeeter Input (VB-Audio)' },
      ],
      mic: [
        { id: 'default', name: 'Default' },
        { id: '{guid-usb-mic}', name: 'HyperX QuadCast USB Mic' },
      ],
    });
    mockIpc.checkPubgReplaySetting.mockResolvedValue({
      status: 'auto_enabled',
      ini_path: 'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
      was_readonly_restored: true,
      message: '已自动开启 PUBG 回放录制并恢复只读属性',
    });

    useAppStore.setState({
      obsState: { state: 'idle' },
      obsAudioDevices: {
        desktop: [
          { id: 'default', name: 'Default' },
          { id: '{guid-vm}', name: 'Voicemeeter Input (VB-Audio)' },
        ],
        mic: [
          { id: 'default', name: 'Default' },
          { id: '{guid-usb-mic}', name: 'HyperX QuadCast USB Mic' },
        ],
      },
      config: makeConfig({
        desktop_audio_device_id: '{saved-netcafe-device}',
        mic_audio_device_id: 'default',
      }),
      pubgReplayCheck: {
        status: 'disabled_while_running',
        ini_path: 'C:\\Users\\Netcafe\\AppData\\Local\\TslGame\\Saved\\Config\\WindowsNoEditor\\GameUserSettings.ini',
        was_readonly_restored: false,
        message: '检测到 PUBG 正在运行且回放录制已关闭',
      },
      availableUpdate: {
        current_version: '0.4.0-alpha.4',
        has_update: true,
        can_auto_apply: true,
        latest_tag: 'alpha0.5',
        latest_version: '0.5.0-alpha.5',
        prerelease: true,
        published_at: '2026-12-30T08:00:00Z',
        notes: '修复多声卡识别并优化粗剪队列',
        release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.5',
        download_url:
          'https://github.com/Lord2333/PUBGAutoRec/releases/download/alpha0.5/PUBGAutoRec-alpha0.5-win-x64.exe',
        sha256: 'a'.repeat(64),
        size_bytes: 7_340_032,
        source_used: 'github',
      },
    });

    render(<SettingsModal isOpen={true} onClose={onClose} />);

    // Red dot is visible on the About tab before even switching tabs
    expect(screen.getByTestId('settings-about-update-dot')).toBeInTheDocument();

    // Switch to 录制与热键 -> auto-refreshes OBS audio devices because obsState.state === 'idle'
    await user.click(screen.getByRole('tab', { name: /录制与热键/ }));
    await waitFor(() => {
      expect(mockIpc.listObsAudioDevices).toHaveBeenCalledTimes(1);
    });

    // 4-way CaptureMode selector
    expect(screen.getByRole('button', { name: /游戏窗口/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /全屏游戏/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /窗口捕获 \(WGC 无注入\)/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /显示器捕获/ })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /全屏游戏/ }));

    // Dual audio device pickers preserve default + previously saved device + enumerated devices
    const desktopSelect = screen.getByLabelText(/电脑音频设备/) as HTMLSelectElement;
    const micSelect = screen.getByLabelText(/麦克风设备/) as HTMLSelectElement;
    expect(desktopSelect.value).toBe('{saved-netcafe-device}');
    expect(
      Array.from(desktopSelect.options).map((o) => o.value),
    ).toEqual(expect.arrayContaining(['default', '{guid-vm}', '{saved-netcafe-device}']));
    await user.selectOptions(desktopSelect, '{guid-vm}');
    await user.selectOptions(micSelect, '{guid-usb-mic}');

    // Manual 刷新设备 button calls listObsAudioDevices again
    await user.click(screen.getByRole('button', { name: /刷新设备/ }));
    await waitFor(() => {
      expect(mockIpc.listObsAudioDevices).toHaveBeenCalledTimes(2);
    });

    // Track 4 toggle & Win11 24H2+ hint
    expect(
      screen.getByText(/仅建议 Win11 24H2\+ 开启，可彻底剔除 KOOK\/YY 开黑语音/),
    ).toBeInTheDocument();
    const track4Toggle = screen.getByLabelText(/录制纯 PUBG 游戏音轨 \(Track 4\)/);
    expect(track4Toggle).not.toBeChecked();
    await user.click(track4Toggle);
    expect(track4Toggle).toBeChecked();

    // Default export audio mode select
    const exportAudioSelect = screen.getByLabelText(/默认导出音轨模式/);
    await user.selectOptions(exportAudioSelect, 'exclude_mic');
    expect(exportAudioSelect).toHaveValue('exclude_mic');

    // Tray & PUBG replay toggles + status badge + immediate check button
    const trayToggle = screen.getByLabelText(/点击关闭按钮最小化到系统托盘/);
    expect(trayToggle).toBeChecked();
    await user.click(trayToggle);
    expect(trayToggle).not.toBeChecked();

    expect(screen.getByText(/启动时自动检查并开启 PUBG 回放 \(Demo\) 录制/)).toBeInTheDocument();
    expect(screen.getByTestId('pubg-replay-status-badge')).toHaveTextContent('运行中未开启');

    await user.click(screen.getByRole('button', { name: /立即检查\/开启/ }));
    await waitFor(() => {
      expect(mockIpc.checkPubgReplaySetting).toHaveBeenCalledWith(true, true);
    });
    expect(screen.getByTestId('pubg-replay-status-badge')).toHaveTextContent('已自动开启');

    // Switch to 关于 tab
    await user.click(screen.getByRole('tab', { name: /关于/ }));
    expect(screen.getByText('alpha0.4 (0.4.0-alpha.4)')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /检查更新/ })).toBeInTheDocument();

    // GitHub repo link opens externally
    await user.click(
      screen.getByRole('button', { name: /https:\/\/github\.com\/Lord2333\/PUBGAutoRec/ }),
    );
    expect(mockIpc.openExternalUrl).toHaveBeenCalledWith(
      'https://github.com/Lord2333/PUBGAutoRec',
    );

    // Update card details & actions
    const updateCard = screen.getByTestId('about-update-card');
    expect(within(updateCard).getByText('alpha0.5')).toBeInTheDocument();
    expect(within(updateCard).getByText(/7\.0 MB/)).toBeInTheDocument();
    expect(within(updateCard).getByText(/修复多声卡识别并优化粗剪队列/)).toBeInTheDocument();

    await user.click(within(updateCard).getByRole('button', { name: /浏览器打开 Release 页/ }));
    expect(mockIpc.openExternalUrl).toHaveBeenCalledWith(
      'https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.5',
    );

    const applyBtn = within(updateCard).getByRole('button', { name: /一键更新并重启/ });
    expect(applyBtn).toBeEnabled();
    await user.click(applyBtn);
    await waitFor(() => {
      expect(mockIpc.downloadAndApplyUpdate).toHaveBeenCalledTimes(1);
    });

    // Live download progress + cancel button while downloading
    act(() => {
      useAppStore.setState({
        updateDownloading: true,
        updateProgress: {
          downloaded_bytes: 3_670_016,
          total_bytes: 7_340_032,
          percent: 50,
          stage: 'downloading',
        },
      });
    });

    expect(applyBtn).toBeDisabled();
    expect(within(updateCard).getByTestId('about-update-progress')).toHaveTextContent('50%');
    await user.click(within(updateCard).getByRole('button', { name: /取消下载/ }));
    await waitFor(() => {
      expect(mockIpc.cancelUpdateDownload).toHaveBeenCalledTimes(1);
    });

    // Click 保存设置 and verify all alpha0.4 fields are saved cleanly
    await user.click(screen.getByRole('button', { name: /保存设置/ }));
    await waitFor(() => {
      expect(onClose).toHaveBeenCalledTimes(1);
    });
    expect(mockIpc.saveAppConfig).toHaveBeenCalled();
    const saved = mockIpc.saveAppConfig.mock.calls.at(-1)?.[0] as AppConfig;
    expect(saved.capture_mode).toBe('game_fullscreen');
    expect(saved.desktop_audio_device_id).toBe('{guid-vm}');
    expect(saved.mic_audio_device_id).toBe('{guid-usb-mic}');
    expect(saved.capture_pubg_audio_track).toBe(true);
    expect(saved.default_export_audio_mode).toBe('exclude_mic');
    expect(saved.close_to_tray).toBe(false);
  });

  it('saves mirror updater config before calling checkForUpdates when clicking 检查更新 and shows up-to-date status', async () => {
    const user = userEvent.setup();
    const callOrder: string[] = [];

    mockIpc.saveAppConfig.mockImplementation(async (cfg: AppConfig) => {
      callOrder.push('saveAppConfig');
      return {
        config: cfg,
        paths: makePaths(),
        warnings: [],
      };
    });
    mockIpc.checkForUpdates.mockImplementation(async () => {
      callOrder.push('checkForUpdates');
      return {
        current_version: '0.4.0-alpha.4',
        has_update: false,
        can_auto_apply: false,
        latest_tag: 'alpha0.4',
        latest_version: '0.4.0-alpha.4',
        prerelease: true,
        published_at: null,
        notes: '',
        release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases',
        download_url: null,
        sha256: null,
        size_bytes: null,
        source_used: 'mirror:ghfast',
      };
    });

    render(<SettingsModal isOpen={true} onClose={vi.fn()} />);

    await user.click(screen.getByRole('tab', { name: /关于/ }));
    expect(screen.queryByTestId('settings-about-update-dot')).not.toBeInTheDocument();

    // Switch to 国内加速镜像 and pick custom HTTPS mirror prefix, then switch to ghfast
    await user.click(screen.getByRole('button', { name: /国内加速镜像/ }));
    const presetSelect = screen.getByLabelText(/镜像预设/);
    await user.selectOptions(presetSelect, 'custom');
    const customInput = screen.getByLabelText(/自定义 HTTPS 镜像前缀/);
    await user.type(customInput, 'https://mirror.example.com/');
    await user.selectOptions(presetSelect, 'ghfast');

    // Toggle prerelease off
    const prereleaseToggle = screen.getByLabelText(/接收测试版 \(alpha\/beta\)/);
    expect(prereleaseToggle).toBeChecked();
    await user.click(prereleaseToggle);
    expect(prereleaseToggle).not.toBeChecked();

    // Click 检查更新 -> must save dirty updater config FIRST, then invoke checkForUpdates
    await user.click(screen.getByRole('button', { name: /检查更新/ }));

    await waitFor(() => {
      expect(mockIpc.checkForUpdates).toHaveBeenCalledTimes(1);
    });

    expect(callOrder).toEqual(['saveAppConfig', 'checkForUpdates']);
    const savedCfg = mockIpc.saveAppConfig.mock.calls[0][0] as AppConfig;
    expect(savedCfg.updater).toEqual({
      auto_check_on_startup: true,
      include_prerelease: false,
      source: 'mirror',
      mirror_preset: 'ghfast',
      custom_mirror_url: 'https://mirror.example.com/',
    });

    // Up-to-date banner appears when has_update === false
    expect(screen.getByTestId('about-up-to-date')).toHaveTextContent(/当前已是最新版本/);
  });

  it('saves dirty mirror updater config before invoking downloadAndApplyUpdate on 一键更新并重启', async () => {
    const user = userEvent.setup();
    const callOrder: string[] = [];

    mockIpc.saveAppConfig.mockImplementation(async (cfg: AppConfig) => {
      callOrder.push('saveAppConfig');
      return {
        config: cfg,
        paths: makePaths(),
        warnings: [],
      };
    });
    mockIpc.downloadAndApplyUpdate.mockImplementation(async () => {
      callOrder.push('downloadAndApplyUpdate');
    });

    useAppStore.setState({
      availableUpdate: {
        current_version: '0.4.0-alpha.4',
        has_update: true,
        can_auto_apply: true,
        latest_tag: 'alpha0.5',
        latest_version: '0.5.0-alpha.5',
        prerelease: true,
        published_at: '2026-12-30T08:00:00Z',
        notes: 'Update from startup check',
        release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.5',
        download_url:
          'https://github.com/Lord2333/PUBGAutoRec/releases/download/alpha0.5/PUBGAutoRec-alpha0.5-win-x64.exe',
        sha256: 'b'.repeat(64),
        size_bytes: 6_815_744,
        source_used: 'github',
      },
    });

    render(<SettingsModal isOpen={true} onClose={vi.fn()} />);

    await user.click(screen.getByRole('tab', { name: /关于/ }));
    await user.click(screen.getByRole('button', { name: /国内加速镜像/ }));
    await user.selectOptions(screen.getByLabelText(/镜像预设/), 'ghfast');

    await user.click(screen.getByRole('button', { name: /一键更新并重启/ }));

    await waitFor(() => {
      expect(mockIpc.downloadAndApplyUpdate).toHaveBeenCalledTimes(1);
    });
    expect(callOrder).toEqual(['saveAppConfig', 'downloadAndApplyUpdate']);
    const savedCfg = mockIpc.saveAppConfig.mock.calls[0][0] as AppConfig;
    expect(savedCfg.updater.source).toBe('mirror');
    expect(savedCfg.updater.mirror_preset).toBe('ghfast');
  });

  it('rejects malformed custom HTTPS mirror URLs (empty host, slash-only, whitespace) and guards Escape when overlay modals are open', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();

    useAppStore.setState({
      availableUpdate: {
        current_version: '0.4.0-alpha.4',
        has_update: true,
        can_auto_apply: true,
        latest_tag: 'alpha0.5',
        latest_version: '0.5.0-alpha.5',
        prerelease: true,
        published_at: '2026-12-30T08:00:00Z',
        notes: 'Notes',
        release_url: 'https://github.com/Lord2333/PUBGAutoRec/releases/tag/alpha0.5',
        download_url:
          'https://github.com/Lord2333/PUBGAutoRec/releases/download/alpha0.5/PUBGAutoRec-alpha0.5-win-x64.exe',
        sha256: 'c'.repeat(64),
        size_bytes: 6_815_744,
        source_used: 'github',
      },
    });

    render(<SettingsModal isOpen={true} onClose={onClose} />);

    // Escape must NOT close SettingsModal while PubgReplayAlertModal or CloseConfirmModal is open
    act(() => {
      useAppStore.setState({ pubgReplayModalOpen: true });
    });
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();

    act(() => {
      useAppStore.setState({ pubgReplayModalOpen: false, closeConfirmOpen: true });
    });
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).not.toHaveBeenCalled();

    act(() => {
      useAppStore.setState({ closeConfirmOpen: false });
    });

    // Switch to 关于 -> 国内加速镜像 -> 自定义前缀
    await user.click(screen.getByRole('tab', { name: /关于/ }));
    await user.click(screen.getByRole('button', { name: /国内加速镜像/ }));
    await user.selectOptions(screen.getByLabelText(/镜像预设/), 'custom');
    const customInput = screen.getByLabelText(/自定义 HTTPS 镜像前缀/);

    for (const invalidUrl of ['https://', 'https:///', 'https://mirror.example.com/ bad']) {
      fireEvent.change(customInput, { target: { value: invalidUrl } });
      await user.click(screen.getByRole('button', { name: /检查更新/ }));
      await user.click(screen.getByRole('button', { name: /一键更新并重启/ }));
      await user.click(screen.getByRole('button', { name: /保存设置/ }));
    }

    expect(mockIpc.saveAppConfig).not.toHaveBeenCalled();
    expect(mockIpc.checkForUpdates).not.toHaveBeenCalled();
    expect(mockIpc.downloadAndApplyUpdate).not.toHaveBeenCalled();
    expect(screen.getByRole('alert')).toHaveTextContent(/不能包含空白字符/);

    // Escape closes SettingsModal normally once overlay modals are closed
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe('MontageView', () => {
  it('adds clips from 2 matches, reorders item 2 up, trims locally without calling updateClip, and exports in reordered sequence', async () => {
    const user = userEvent.setup();
    const matches = makeTwoMatches();

    useAppStore.setState({
      matches,
      activeMatchFolder: matches[0].folder_name,
      activeClipId: matches[0].clips[0].id,
      montageDraft: { schema_version: 1, items: [] },
    });

    render(<MontageView />);

    // Add clip_01 from Match 1 (Erangel)
    const match1Card = screen.getByTestId(
      'montage-source-2026-12-28_20-15-30_Erangel_4K_#3-clip_01',
    );
    await user.click(within(match1Card).getByRole('button', { name: /\+ 加入合集/ }));

    // Add clip_02 from Match 2 (Taego)
    const match2Card = screen.getByTestId(
      'montage-source-2026-12-28_19-42-10_Taego_2K_#12-clip_02',
    );
    await user.click(within(match2Card).getByRole('button', { name: /\+ 加入合集/ }));

    // Verify 2 items in queue in original order [clip_01, clip_02]
    await waitFor(() => {
      expect(useAppStore.getState().montageDraft.items).toHaveLength(2);
    });
    const initialQueueItems = screen.getAllByTestId(/^montage-item-/);
    expect(initialQueueItems).toHaveLength(2);
    expect(initialQueueItems[0]).toHaveAttribute('data-clip-id', 'clip_01');
    expect(initialQueueItems[1]).toHaveAttribute('data-clip-id', 'clip_02');

    // Move item #2 (clip_02) UP -> queue becomes [clip_02, clip_01]
    const moveUpItem2 = within(initialQueueItems[1]).getByRole('button', { name: /上移/ });
    await user.click(moveUpItem2);

    await waitFor(() => {
      const reordered = screen.getAllByTestId(/^montage-item-/);
      expect(reordered[0]).toHaveAttribute('data-clip-id', 'clip_02');
      expect(reordered[1]).toHaveAttribute('data-clip-id', 'clip_01');
    });

    // Adjust local trim on item #1 (clip_02, duration 45s, originally [10, 40]) to [5, 32]
    const firstQueueItem = screen.getAllByTestId(/^montage-item-/)[0];
    const startSlider = within(firstQueueItem).getByLabelText('#1 起始位置');
    const endSlider = within(firstQueueItem).getByLabelText('#1 结束位置');
    fireEvent.change(startSlider, { target: { value: '5' } });
    fireEvent.change(endSlider, { target: { value: '32' } });

    await waitFor(() => {
      const items = useAppStore.getState().montageDraft.items;
      expect(items[0].clip_id).toBe('clip_02');
      expect(items[0].trim_start_sec).toBe(5);
      expect(items[0].trim_end_sec).toBe(32);
    });

    // Click 合成导出合集 MP4
    await user.click(screen.getByRole('button', { name: /合成导出合集 MP4/ }));

    await waitFor(() => {
      expect(mockIpc.startExport).toHaveBeenCalledTimes(1);
    });

    // CRITICAL ISOLATION ASSERTIONS:
    // 1. saveMontageDraft was called for add / reorder / local trim
    expect(mockIpc.saveMontageDraft).toHaveBeenCalled();
    const lastSavedDraft =
      mockIpc.saveMontageDraft.mock.calls[mockIpc.saveMontageDraft.mock.calls.length - 1][0];
    expect(lastSavedDraft.schema_version).toBe(1);
    expect(lastSavedDraft.items.map((i: { clip_id: string }) => i.clip_id)).toEqual([
      'clip_02',
      'clip_01',
    ]);
    expect(lastSavedDraft.items[0].trim_start_sec).toBe(5);
    expect(lastSavedDraft.items[0].trim_end_sec).toBe(32);

    // 2. updateClip was NEVER called on source matches!
    expect(mockIpc.updateClip).not.toHaveBeenCalled();

    // 3. Source match clip_02 keeps its original trim [10, 40] untouched
    const sourceTaegoClip = useAppStore
      .getState()
      .matches.find((m) => m.folder_name === '2026-12-28_19-42-10_Taego_2K_#12')
      ?.clips.find((c) => c.id === 'clip_02');
    expect(sourceTaegoClip?.trim_start_sec).toBe(10);
    expect(sourceTaegoClip?.trim_end_sec).toBe(40);

    // 4. startExport was called with segments in the exact reordered sequence & local trim
    expect(mockIpc.startExport).toHaveBeenCalledWith({
      label: 'Montage',
      segments: [
        {
          match_folder: '2026-12-28_19-42-10_Taego_2K_#12',
          clip_id: 'clip_02',
          trim_start_sec: 5,
          trim_end_sec: 32,
        },
        {
          match_folder: '2026-12-28_20-15-30_Erangel_4K_#3',
          clip_id: 'clip_01',
          trim_start_sec: 15,
          trim_end_sec: 53,
        },
      ],
      audio_mode: 'all',
    });
  });
});
