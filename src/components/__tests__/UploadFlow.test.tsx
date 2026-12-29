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

const mockQrToDataURL = vi.hoisted(() => vi.fn());

vi.mock('@/lib/ipc', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/ipc')>();
  return {
    ...actual,
    toAssetUrl: vi.fn((filePath: string) => `asset://localhost/${encodeURIComponent(filePath)}`),
    ipc: mockIpc,
  };
});

vi.mock('qrcode', () => ({
  default: { toDataURL: mockQrToDataURL },
  toDataURL: mockQrToDataURL,
}));

import { DEFAULT_APP_CONFIG } from '@/lib/ipc';
import { INITIAL_STORE_STATE, useAppStore } from '@/store/useAppStore';
import { ExportProgressModal } from '@/components/ExportProgressModal';
import { FoldersView } from '@/components/FoldersView';
import { TopBar } from '@/components/TopBar';
import { UploadModal } from '@/components/UploadModal';
import type {
  AppConfig,
  ExportedVideoInfo,
  ExportMetaRecord,
  PluginManifest,
  ResolvedPaths,
} from '@/types/ipc';

const PAN115_PLUGIN: PluginManifest = {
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
          { value: 'alipaymini', label: '支付宝小程序（推荐，不踢手机端）' },
          { value: 'wechatmini', label: '微信小程序' },
          { value: 'qandroid', label: '115 管理端 Android' },
          { value: 'tv', label: 'TV 端' },
          { value: 'web', label: '网页端' },
        ],
      },
      {
        key: 'cookie_override',
        label: '或直接粘贴 Cookie（可选）',
        type: 'password',
        required: false,
        placeholder: 'UID=...; CID=...; SEID=...; KID=...',
      },
    ],
  },
  upload_fields: [
    {
      key: 'target_cid',
      label: '目标目录 CID（0 为根目录）',
      type: 'text',
      default: '0',
      required: true,
    },
    {
      key: 'remote_name',
      label: '远端文件名',
      type: 'text',
      default_template: '{{filename}}',
      required: true,
    },
  ],
  capabilities: {
    supports_progress: true,
    supports_cancel: true,
  },
};

const BILIBILI_PLUGIN: PluginManifest = {
  api_version: 1,
  id: 'bilibili',
  name: '哔哩哔哩 (B站)',
  version: '0.2.0',
  category: 'social',
  description: 'B站 TV 端扫码登录 + upos 多线路分片直传 + App 接口投稿',
  runtime: 'native',
  entry: { windows: 'bilibili-uploader.exe', unix: 'bilibili-uploader' },
  args: [],
  auth: {
    mode: 'qr',
    login_fields: [],
  },
  upload_fields: [
    {
      key: 'title',
      label: '稿件标题',
      type: 'text',
      default_template: 'PUBG {{map}} {{kills}}杀下饭/高光实录',
      required: true,
    },
    {
      key: 'tid',
      label: '投稿分区',
      type: 'select',
      default: '171',
      required: true,
      options: [
        { value: '171', label: '电子竞技' },
        { value: '65', label: '网络游戏' },
        { value: '17', label: '单机游戏' },
      ],
    },
    {
      key: 'tag',
      label: '视频标签',
      type: 'tags',
      default: 'PUBG,绝地求生,下饭操作',
      required: true,
    },
    {
      key: 'desc',
      label: '稿件简介',
      type: 'textarea',
      default_template: 'PUBGAutoRec 本地录制导出 - {{map}} {{kills}}杀',
      required: false,
    },
    {
      key: 'cover_sec',
      label: '封面抽帧秒数',
      type: 'number',
      default: 2,
      required: false,
    },
    {
      key: 'auto_cover',
      label: '自动截取封面',
      type: 'checkbox',
      default: true,
      required: false,
    },
  ],
  capabilities: {
    supports_progress: true,
    supports_cancel: true,
  },
};

function makeConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  const base = structuredClone(DEFAULT_APP_CONFIG);
  return {
    ...base,
    ...overrides,
    plugins: {
      ...base.plugins,
      ...(overrides.plugins ?? {}),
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

const SAMPLE_META: ExportMetaRecord = {
  file_name: 'PUBGAutoRec_2026-12-28_Erangel.mp4',
  map_name: 'Erangel',
  kills: 4,
  rank: 3,
  label: 'Erangel',
  created_at_ms: 1798460130000,
};

beforeEach(() => {
  vi.clearAllMocks();

  mockQrToDataURL.mockResolvedValue('data:image/png;base64,MOCKQR');
  mockIpc.openFolder.mockResolvedValue(undefined);
  mockIpc.listPlugins.mockResolvedValue({ plugins: [], warnings: [] });
  mockIpc.getExportMeta.mockResolvedValue(null);
  mockIpc.listExportedVideos.mockResolvedValue([]);
  mockIpc.getStorageStats.mockResolvedValue({
    cache_bytes: 0,
    clips_bytes: 0,
    exports_bytes: 0,
  });
  mockIpc.cancelPluginAuth.mockResolvedValue(undefined);
  mockIpc.cancelUpload.mockResolvedValue(undefined);
  mockIpc.openExternalUrl.mockResolvedValue(undefined);
  mockIpc.subscribeEvents.mockResolvedValue(() => {});
  mockIpc.getGpuDiagnostics.mockResolvedValue(null);
  mockIpc.setObsGpuPreference.mockResolvedValue(null);
  mockIpc.getDiagnosticSummary.mockResolvedValue(null);
  mockIpc.exportDiagnosticZip.mockResolvedValue(null);
  mockIpc.pickSaveZipPath.mockResolvedValue(null);

  useAppStore.setState({
    ...structuredClone(INITIAL_STORE_STATE),
    initialized: true,
    config: makeConfig(),
    paths: makePaths(),
  });
});

afterEach(() => {
  cleanup();
});

describe('UploadFlow', () => {
  it('renders null when closed and shows empty-plugins guidance with openFolder("plugins") action', async () => {
    const user = userEvent.setup();

    const { container, rerender } = render(<UploadModal />);
    expect(container.firstChild).toBeNull();

    act(() => {
      useAppStore.setState({
        uploadModalOpen: true,
        uploadTargetPath: 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4',
        plugins: [],
        pluginWarnings: [],
      });
    });
    rerender(<UploadModal />);

    expect(screen.getByTestId('upload-empty-plugins')).toBeInTheDocument();
    expect(screen.getByText(/PUBGAutoRec-plugins-alpha0\.4-win-x64\.zip/)).toBeInTheDocument();
    expect(screen.getByText(/docs\/PLUGIN_PROTOCOL\.md/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /打开插件目录/ }));
    expect(mockIpc.openFolder).toHaveBeenCalledTimes(1);
    expect(mockIpc.openFolder.mock.calls[0]?.[0]).toBe('plugins');

    await user.click(screen.getByRole('button', { name: /刷新插件列表/ }));
    expect(mockIpc.listPlugins).toHaveBeenCalledTimes(1);
  });

  it('renders pan115 login_fields (alipaymini select + optional Cookie) when logged out and displays QR code on 扫码绑定', async () => {
    const user = userEvent.setup();

    mockIpc.pluginAuthLogin.mockImplementation(
      () =>
        new Promise(() => {
          useAppStore.getState().handlePluginQr({
            session_id: 'qr-session-1',
            plugin_id: 'pan115',
            event_type: 'qr',
            qr_content: 'https://115.com/scan?uid=mock-uid',
            status: 'waiting',
            hint: '请使用 115 App 扫描二维码',
            expires_in_sec: 120,
            message: null,
          });
        }),
    );

    useAppStore.setState({
      uploadModalOpen: true,
      uploadTargetPath: 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4',
      plugins: [PAN115_PLUGIN, BILIBILI_PLUGIN],
      pluginAuth: {
        pan115: {
          plugin_id: 'pan115',
          logged_in: false,
          account_name: null,
          message: '请先绑定 115 账号',
        },
      },
    });

    render(<UploadModal />);

    const loginAppSelect = screen.getByLabelText(/扫码终端/) as HTMLSelectElement;
    expect(loginAppSelect.value).toBe('alipaymini');

    const cookieInput = screen.getByLabelText(/Cookie/) as HTMLInputElement;
    expect(cookieInput).toBeInTheDocument();
    expect(cookieInput.type).toBe('password');

    await user.click(screen.getByRole('button', { name: /扫码绑定/ }));

    await waitFor(() => {
      expect(mockIpc.pluginAuthLogin).toHaveBeenCalledWith('pan115', {
        login_app: 'alipaymini',
        cookie_override: '',
      });
    });

    const qrImg = await screen.findByAltText('登录二维码');
    expect(qrImg).toHaveAttribute('src', 'data:image/png;base64,MOCKQR');
    expect(mockQrToDataURL).toHaveBeenCalledWith('https://115.com/scan?uid=mock-uid', {
      width: 220,
      margin: 2,
    });
    expect(screen.getByText('请使用 115 App 扫描二维码')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /取消扫码/ }));
    expect(mockIpc.cancelPluginAuth).toHaveBeenCalledWith('pan115');
  });

  it('pre-fills bilibili Schema upload_fields from uploadTargetMeta, calls startUpload, and backgrounds into TopBar pill', async () => {
    const user = userEvent.setup();
    const targetPath = 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4';

    mockIpc.startUpload.mockResolvedValue({
      job_id: 'job_bili_42',
      plugin_id: 'bilibili',
      file_path: targetPath,
    });

    useAppStore.setState({
      uploadModalOpen: true,
      uploadTargetPath: targetPath,
      uploadTargetMeta: SAMPLE_META,
      plugins: [PAN115_PLUGIN, BILIBILI_PLUGIN],
      pluginAuth: {
        pan115: {
          plugin_id: 'pan115',
          logged_in: false,
          account_name: null,
          message: null,
        },
        bilibili: {
          plugin_id: 'bilibili',
          logged_in: true,
          account_name: '绝地高光UP主',
          message: '登录有效',
        },
      },
    });

    render(
      <>
        <TopBar />
        <UploadModal />
      </>,
    );

    // Select bilibili plugin pill
    await user.click(screen.getByRole('button', { name: /哔哩哔哩/ }));

    // Account info + pre-filled template fields rendered
    expect(screen.getByText('绝地高光UP主')).toBeInTheDocument();

    const titleInput = screen.getByLabelText(/稿件标题/) as HTMLInputElement;
    expect(titleInput.value).toBe('PUBG Erangel 4杀下饭/高光实录');

    const descInput = screen.getByLabelText(/稿件简介/) as HTMLTextAreaElement;
    expect(descInput.value).toBe('PUBGAutoRec 本地录制导出 - Erangel 4杀');

    const tidSelect = screen.getByLabelText(/投稿分区/) as HTMLSelectElement;
    expect(tidSelect.value).toBe('171');

    const tagInput = screen.getByLabelText(/视频标签/) as HTMLInputElement;
    expect(tagInput.value).toBe('PUBG,绝地求生,下饭操作');

    const coverSecInput = screen.getByLabelText(/封面抽帧秒数/) as HTMLInputElement;
    expect(coverSecInput.value).toBe('2');

    const autoCoverCheckbox = screen.getByLabelText(/自动截取封面/) as HTMLInputElement;
    expect(autoCoverCheckbox.checked).toBe(true);

    // Submit form -> calls ipc.startUpload
    await user.click(screen.getByRole('button', { name: /开始上传/ }));

    await waitFor(() => {
      expect(mockIpc.startUpload).toHaveBeenCalledWith({
        plugin_id: 'bilibili',
        file_path: targetPath,
        fields: {
          title: 'PUBG Erangel 4杀下饭/高光实录',
          tid: '171',
          tag: 'PUBG,绝地求生,下饭操作',
          desc: 'PUBGAutoRec 本地录制导出 - Erangel 4杀',
          cover_sec: 2,
          auto_cover: true,
        },
      });
    });

    // Simulate backend progress event
    act(() => {
      useAppStore.getState().handleUploadProgress({
        job_id: 'job_bili_42',
        plugin_id: 'bilibili',
        percent: 42,
        uploaded_bytes: 44_040_192,
        total_bytes: 104_857_600,
        speed_bps: 8_388_608,
        stage: 'uploading',
        message: '正在上传分片 4/10',
      });
    });

    const jobCard = await screen.findByTestId('upload-job-job_bili_42');
    expect(within(jobCard).getByText('正在上传')).toBeInTheDocument();
    expect(within(jobCard).getByText('42%')).toBeInTheDocument();
    expect(within(jobCard).getByText('8.00 MB/s')).toBeInTheDocument();

    // Click 后台运行 -> closes modal without cancelling, TopBar shows active upload progress pill
    await user.click(within(jobCard).getByRole('button', { name: /后台运行/ }));

    expect(screen.queryByTestId('upload-modal')).not.toBeInTheDocument();
    expect(mockIpc.cancelUpload).not.toHaveBeenCalled();

    const header = screen.getByRole('banner');
    const pillButton = within(header).getByRole('button', { name: /上传中.*42%/ });
    expect(pillButton).toBeInTheDocument();
    expect(pillButton.className).toContain('whitespace-nowrap');

    const storageStats = within(header).getByTestId('topbar-storage-stats');
    const pubgPill = within(header).getByTestId('topbar-pubg-status');
    const obsPill = within(header).getByTestId('topbar-obs-status');
    expect(
      pillButton.compareDocumentPosition(storageStats) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      storageStats.compareDocumentPosition(pubgPill) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      pubgPill.compareDocumentPosition(obsPill) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();

    // Clicking TopBar pill reopens UploadModal showing completed URL & openExternalUrl action
    await user.click(pillButton);
    expect(screen.getByTestId('upload-modal')).toBeInTheDocument();

    act(() => {
      useAppStore.getState().handleUploadFinished({
        job_id: 'job_bili_42',
        plugin_id: 'bilibili',
        success: true,
        cancelled: false,
        url: 'https://www.bilibili.com/video/BV1xx411c7mD',
        error_code: null,
        message: '投稿成功',
      });
    });

    const completedCard = await screen.findByTestId('upload-job-job_bili_42');
    expect(
      within(completedCard).getByText('https://www.bilibili.com/video/BV1xx411c7mD'),
    ).toBeInTheDocument();

    await user.click(within(completedCard).getByRole('button', { name: /打开链接/ }));
    expect(mockIpc.openExternalUrl).toHaveBeenCalledWith(
      'https://www.bilibili.com/video/BV1xx411c7mD',
    );
  });

  it('opens UploadModal targeting the MP4 path from ExportProgressModal 一键上传 and FoldersView 上传', async () => {
    const user = userEvent.setup();
    const exportedPath = 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4';
    const folderVideoPath = 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Taego.mp4';

    mockIpc.getExportMeta.mockResolvedValue(SAMPLE_META);

    // 1. ExportProgressModal completed state -> click 一键上传
    useAppStore.setState({
      plugins: [PAN115_PLUGIN],
      pluginAuth: {
        pan115: {
          plugin_id: 'pan115',
          logged_in: true,
          account_name: '115用户_01',
          message: null,
        },
      },
      exportJob: {
        job_id: 'exp_1',
        output_path: exportedPath,
        label: 'Erangel',
        percent: 100,
        out_time_sec: 35,
        total_sec: 35,
        status: 'completed',
        error: null,
      },
    });

    const { unmount } = render(
      <>
        <ExportProgressModal />
        <UploadModal />
      </>,
    );

    await user.click(screen.getByRole('button', { name: /一键上传/ }));

    await waitFor(() => {
      expect(useAppStore.getState().uploadModalOpen).toBe(true);
      expect(useAppStore.getState().uploadTargetPath).toBe(exportedPath);
    });
    expect(screen.getByTestId('upload-modal')).toBeInTheDocument();
    expect(screen.getByText(exportedPath)).toBeInTheDocument();

    unmount();

    // 2. FoldersView exported MP4 row -> click 上传
    const videos: ExportedVideoInfo[] = [
      {
        file_name: 'PUBGAutoRec_2026-12-28_Taego.mp4',
        full_path: folderVideoPath,
        size_bytes: 52_428_800,
        modified_ms: 1798460130000,
      },
    ];
    mockIpc.listExportedVideos.mockResolvedValue(videos);
    mockIpc.getExportMeta.mockResolvedValue({
      file_name: 'PUBGAutoRec_2026-12-28_Taego.mp4',
      map_name: 'Taego',
      kills: 6,
      rank: 1,
      label: 'Taego',
      created_at_ms: 1798460130000,
    });

    useAppStore.setState({
      uploadModalOpen: false,
      uploadTargetPath: null,
      uploadTargetMeta: null,
      exportedVideos: videos,
    });

    render(
      <>
        <FoldersView />
        <UploadModal />
      </>,
    );

    const rowUploadButton = await screen.findByRole('button', { name: /^上传$/ });
    await user.click(rowUploadButton);

    await waitFor(() => {
      expect(useAppStore.getState().uploadModalOpen).toBe(true);
      expect(useAppStore.getState().uploadTargetPath).toBe(folderVideoPath);
    });
    expect(screen.getByTestId('upload-modal')).toBeInTheDocument();
    expect(screen.getByText(folderVideoPath)).toBeInTheDocument();
  });

  it('validates required fields before invoking startUpload', async () => {
    const user = userEvent.setup();
    const targetPath = 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4';

    useAppStore.setState({
      uploadModalOpen: true,
      uploadTargetPath: targetPath,
      uploadTargetMeta: SAMPLE_META,
      plugins: [BILIBILI_PLUGIN],
      pluginAuth: {
        bilibili: {
          plugin_id: 'bilibili',
          logged_in: true,
          account_name: '绝地高光UP主',
          message: null,
        },
      },
    });

    render(<UploadModal />);

    const titleInput = screen.getByLabelText(/稿件标题/);
    await user.clear(titleInput);
    await user.click(screen.getByRole('button', { name: /开始上传/ }));

    expect(screen.getByRole('alert')).toHaveTextContent(/稿件标题/);
    expect(mockIpc.startUpload).not.toHaveBeenCalled();
  });

  it('respects last_plugin_id, checks unknown auth, supports logout, stage labels, cancel, copy URL, and dismiss', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    mockIpc.pluginAuthStatus.mockResolvedValue({
      plugin_id: 'bilibili',
      logged_in: true,
      account_name: '测试UP主',
      message: null,
    });
    mockIpc.pluginAuthLogout.mockResolvedValue({
      plugin_id: 'bilibili',
      logged_in: false,
      account_name: null,
      message: '已清除凭证',
    });

    useAppStore.setState({
      uploadModalOpen: true,
      uploadTargetPath: 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4',
      uploadTargetMeta: SAMPLE_META,
      config: makeConfig({
        plugins: {
          ephemeral_auth_on_exit: true,
          last_plugin_id: 'bilibili',
        },
      }),
      plugins: [PAN115_PLUGIN, BILIBILI_PLUGIN],
      pluginAuth: {},
      uploadJobs: {
        job_hash: {
          job_id: 'job_hash',
          plugin_id: 'pan115',
          file_path: 'D:\\PUBGAutoRec\\exports\\a.mp4',
          file_name: 'a.mp4',
          percent: 15,
          uploaded_bytes: 0,
          total_bytes: 100_000_000,
          speed_bps: 0,
          stage: 'hashing',
          message: '正在计算 SHA1',
          status: 'running',
          url: null,
          error_code: null,
          unread: true,
          started_at_ms: 2000,
        },
        job_done: {
          job_id: 'job_done',
          plugin_id: 'bilibili',
          file_path: 'D:\\PUBGAutoRec\\exports\\b.mp4',
          file_name: 'b.mp4',
          percent: 100,
          uploaded_bytes: 50_000_000,
          total_bytes: 50_000_000,
          speed_bps: 0,
          stage: 'finalizing',
          message: '投稿成功',
          status: 'completed',
          url: 'https://www.bilibili.com/video/BV1test999',
          error_code: null,
          unread: true,
          started_at_ms: 1000,
        },
      },
    });

    render(<UploadModal />);

    // Marks uploads read on open & triggers checkPluginAuth for preferred bilibili plugin
    await waitFor(() => {
      expect(mockIpc.pluginAuthStatus).toHaveBeenCalledWith('bilibili');
      expect(useAppStore.getState().uploadJobs.job_done?.unread).toBe(false);
    });

    // Hashing stage label & cancel button
    const hashCard = screen.getByTestId('upload-job-job_hash');
    expect(within(hashCard).getByText('计算秒传校验')).toBeInTheDocument();
    await user.click(within(hashCard).getByRole('button', { name: /取消上传/ }));
    expect(mockIpc.cancelUpload).toHaveBeenCalledWith('job_hash');

    // Completed job copy URL + dismiss record
    const doneCard = screen.getByTestId('upload-job-job_done');
    await user.click(within(doneCard).getByRole('button', { name: /复制链接/ }));
    expect(writeText).toHaveBeenCalledWith('https://www.bilibili.com/video/BV1test999');

    await user.click(within(doneCard).getByRole('button', { name: /清除记录/ }));
    expect(screen.queryByTestId('upload-job-job_done')).not.toBeInTheDocument();

    // Logout button triggers pluginAuthLogout
    const logoutBtn = await screen.findByRole('button', { name: /切换\/解绑/ });
    await user.click(logoutBtn);
    expect(mockIpc.pluginAuthLogout).toHaveBeenCalledWith('bilibili');
  });

  it('cancels in-flight QR login on plugin switch and modal close without deadlocking or stale-attempt clobbering', async () => {
    const user = userEvent.setup();

    let rejectPan115!: (err: Error) => void;
    let resolveBili!: (val: {
      plugin_id: string;
      logged_in: boolean;
      account_name: string | null;
      message: string | null;
    }) => void;

    mockIpc.pluginAuthLogin.mockImplementation((pluginId: string) => {
      if (pluginId === 'pan115') {
        return new Promise((_resolve, reject) => {
          rejectPan115 = reject;
        });
      }
      return new Promise((resolve) => {
        resolveBili = resolve;
        useAppStore.getState().handlePluginQr({
          session_id: 'qr-bili-1',
          plugin_id: 'bilibili',
          event_type: 'qr',
          qr_content: 'https://passport.bilibili.com/qr/mock',
          status: 'waiting',
          hint: '请使用 B站 App 扫码',
          expires_in_sec: 120,
          message: null,
        });
      });
    });

    useAppStore.setState({
      uploadModalOpen: true,
      uploadTargetPath: 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4',
      plugins: [PAN115_PLUGIN, BILIBILI_PLUGIN],
      pluginAuth: {
        pan115: { plugin_id: 'pan115', logged_in: false, account_name: null, message: null },
        bilibili: { plugin_id: 'bilibili', logged_in: false, account_name: null, message: null },
      },
    });

    render(<UploadModal />);

    // 1. Start slow QR login on pan115 (before activeQr even arrives) -> 取消扫码 is already shown
    await user.click(screen.getByRole('button', { name: /扫码绑定/ }));
    expect(screen.getByRole('button', { name: /取消扫码/ })).toBeInTheDocument();

    // 2. Switch to bilibili -> pan115 login cancelled, bilibili 扫码绑定 is NOT deadlocked
    await user.click(screen.getByRole('button', { name: /哔哩哔哩/ }));
    await waitFor(() => {
      expect(mockIpc.cancelPluginAuth).toHaveBeenCalledWith('pan115');
    });

    const biliLoginBtn = screen.getByRole('button', { name: /扫码绑定/ });
    expect(biliLoginBtn).not.toBeDisabled();

    // 3. Start bilibili QR login, then reject stale pan115 attempt -> must NOT clobber bilibili
    await user.click(biliLoginBtn);
    await screen.findByAltText('登录二维码');

    await act(async () => {
      rejectPan115(new Error('pan115 cancelled'));
      await Promise.resolve();
    });

    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /扫码绑定/ })).toBeDisabled();
    expect(screen.getByRole('button', { name: /取消扫码/ })).toBeInTheDocument();

    // 4. Close modal while bilibili login is still running -> cancels bilibili & clears activeQr
    await user.click(screen.getByRole('button', { name: /^关闭$/ }));
    await waitFor(() => {
      expect(mockIpc.cancelPluginAuth).toHaveBeenCalledWith('bilibili');
      expect(useAppStore.getState().activeQr).toBeNull();
    });

    // Resolve lingering promise cleanly so no unhandled rejection remains
    resolveBili({
      plugin_id: 'bilibili',
      logged_in: false,
      account_name: null,
      message: '已取消',
    });
  });

  it('clears stale QR image while refreshed qr_content encodes and preserves decimal number editing', async () => {
    const user = userEvent.setup();
    const targetPath = 'D:\\PUBGAutoRec\\exports\\PUBGAutoRec_2026-12-28_Erangel.mp4';

    let resolveQr2!: (url: string) => void;
    mockQrToDataURL
      .mockResolvedValueOnce('data:image/png;base64,QR_V1')
      .mockImplementationOnce(
        () =>
          new Promise<string>((resolve) => {
            resolveQr2 = resolve;
          }),
      );

    mockIpc.startUpload.mockResolvedValue({
      job_id: 'job_decimal_1',
      plugin_id: 'bilibili',
      file_path: targetPath,
    });

    useAppStore.setState({
      uploadModalOpen: true,
      uploadTargetPath: targetPath,
      uploadTargetMeta: SAMPLE_META,
      plugins: [PAN115_PLUGIN, BILIBILI_PLUGIN],
      pluginAuth: {
        pan115: { plugin_id: 'pan115', logged_in: false, account_name: null, message: null },
        bilibili: { plugin_id: 'bilibili', logged_in: true, account_name: 'UP主', message: null },
      },
      activeQr: {
        session_id: 'qr-s1',
        plugin_id: 'pan115',
        event_type: 'qr',
        qr_content: 'https://115.com/qr/v1',
        status: 'waiting',
        hint: '请扫码',
        expires_in_sec: 120,
        message: null,
      },
    });

    render(<UploadModal />);

    const qrImgV1 = await screen.findByAltText('登录二维码');
    expect(qrImgV1).toHaveAttribute('src', 'data:image/png;base64,QR_V1');

    // Refresh qr_content for same plugin -> stale QR_V1 must disappear immediately while encoding v2
    act(() => {
      useAppStore.getState().handlePluginQr({
        session_id: 'qr-s2',
        plugin_id: 'pan115',
        event_type: 'qr',
        qr_content: 'https://115.com/qr/v2',
        status: 'waiting',
        hint: '请扫描新二维码',
        expires_in_sec: 120,
        message: null,
      });
    });

    expect(screen.queryByAltText('登录二维码')).not.toBeInTheDocument();
    expect(screen.getByText(/正在生成二维码/)).toBeInTheDocument();

    await act(async () => {
      resolveQr2('data:image/png;base64,QR_V2');
      await Promise.resolve();
    });

    const qrImgV2 = await screen.findByAltText('登录二维码');
    expect(qrImgV2).toHaveAttribute('src', 'data:image/png;base64,QR_V2');

    // Switch to logged-in bilibili and type decimal value into number field
    await user.click(screen.getByRole('button', { name: /哔哩哔哩/ }));
    const coverSecInput = screen.getByLabelText(/封面抽帧秒数/) as HTMLInputElement;
    await user.clear(coverSecInput);
    await user.type(coverSecInput, '2.5');
    expect(coverSecInput.value).toBe('2.5');

    await user.click(screen.getByRole('button', { name: /开始上传/ }));
    await waitFor(() => {
      expect(mockIpc.startUpload).toHaveBeenCalledWith(
        expect.objectContaining({
          plugin_id: 'bilibili',
          fields: expect.objectContaining({
            cover_sec: 2.5,
          }),
        }),
      );
    });
  });
});
