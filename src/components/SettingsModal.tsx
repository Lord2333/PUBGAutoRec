import { useEffect, useMemo, useRef, useState } from 'react';
import QRCode from 'qrcode';
import {
  AlertCircle,
  AlertTriangle,
  Check,
  CheckCircle2,
  Cpu,
  Download,
  ExternalLink,
  FileArchive,
  FolderOpen,
  Globe,
  HardDrive,
  Image as ImageIcon,
  Info,
  Keyboard,
  Loader2,
  LogIn,
  LogOut,
  Puzzle,
  QrCode,
  RefreshCw,
  RotateCcw,
  Save,
  Scissors,
  Settings,
  ShieldAlert,
  Stamp,
  Type,
  Video,
  Volume2,
  X,
} from 'lucide-react';
import { ipc, joinPath, toAssetUrl } from '@/lib/ipc';
import { useAppStore } from '@/store/useAppStore';
import type {
  AppConfig,
  CaptureMode,
  EventWindow,
  EventWindowsConfig,
  ExportAudioMode,
  FieldSchema,
  MirrorPreset,
  ObsAudioDevice,
  ObsGpuPreference,
  PluginCategory,
  PluginManifest,
  PubgReplayCheckStatus,
  RecordResolution,
  UpdaterConfig,
  UpdateSource,
  WatermarkConfig,
  WatermarkMode,
  WatermarkPosition,
} from '@/types/ipc';

export interface SettingsModalProps {
  isOpen: boolean;
  onClose: () => void;
}

type SettingsTab =
  | 'storage'
  | 'events'
  | 'recording'
  | 'watermark'
  | 'plugins'
  | 'about';
type EventWindowKey = keyof EventWindowsConfig;

const TABS: Array<{ id: SettingsTab; label: string; icon: typeof HardDrive }> = [
  { id: 'storage', label: '存储路径', icon: HardDrive },
  { id: 'events', label: '事件与粗剪', icon: Scissors },
  { id: 'recording', label: '录制与热键', icon: Video },
  { id: 'watermark', label: '自定义水印', icon: Stamp },
  { id: 'plugins', label: '上传插件', icon: Puzzle },
  { id: 'about', label: '关于', icon: Info },
];

const EVENT_ROWS: Array<{
  key: EventWindowKey;
  label: string;
  desc: string;
  dotClass: string;
}> = [
  {
    key: 'knockout',
    label: '击倒敌人',
    desc: '自己击倒敌方玩家时触发粗剪',
    dotClass: 'bg-emerald-400',
  },
  {
    key: 'kill',
    label: '击杀敌人',
    desc: '自己淘汰敌方玩家时触发粗剪',
    dotClass: 'bg-[#F5A623]',
  },
  {
    key: 'knocked',
    label: '自己被击倒',
    desc: '被击倒或自伤倒地（下饭素材）',
    dotClass: 'bg-orange-400',
  },
  {
    key: 'death',
    label: '自己阵亡',
    desc: '阵亡成盒、自雷、摔死或毒死',
    dotClass: 'bg-red-500',
  },
  {
    key: 'manual',
    label: '手动标记',
    desc: '游戏过程中按下手动热键打点',
    dotClass: 'bg-sky-400',
  },
];

const WATERMARK_POSITIONS: Array<{
  value: WatermarkPosition;
  label: string;
}> = [
  { value: 'top_left', label: '左上' },
  { value: 'top_right', label: '右上' },
  { value: 'bottom_left', label: '左下' },
  { value: 'bottom_right', label: '右下' },
];

const GITHUB_REPO_URL = 'https://github.com/Lord2333/PUBGAutoRec';

const DEFAULT_UPDATER_CONFIG: UpdaterConfig = {
  auto_check_on_startup: true,
  include_prerelease: true,
  source: 'github',
  mirror_preset: 'gh_proxy',
  custom_mirror_url: '',
};

const EXPORT_AUDIO_MODES: Array<{ value: ExportAudioMode; label: string }> = [
  { value: 'all', label: '保留全部声音' },
  { value: 'exclude_mic', label: '剔除麦克风' },
  { value: 'game_only', label: '纯游戏原声' },
  { value: 'mute', label: '静音' },
];

const MIRROR_PRESETS: Array<{ value: MirrorPreset; label: string }> = [
  { value: 'gh_proxy', label: 'gh-proxy.com' },
  { value: 'ghfast', label: 'ghfast.top' },
  { value: 'custom', label: '自定义前缀' },
];

function cloneConfig(cfg: AppConfig): AppConfig {
  return {
    ...cfg,
    close_to_tray: cfg.close_to_tray ?? true,
    auto_enable_pubg_replay: cfg.auto_enable_pubg_replay ?? true,
    desktop_audio_device_id: cfg.desktop_audio_device_id || 'default',
    mic_audio_device_id: cfg.mic_audio_device_id || 'default',
    capture_pubg_audio_track: cfg.capture_pubg_audio_track ?? false,
    default_export_audio_mode: cfg.default_export_audio_mode ?? 'all',
    event_windows: {
      knockout: { ...cfg.event_windows.knockout },
      kill: { ...cfg.event_windows.kill },
      knocked: { ...cfg.event_windows.knocked },
      death: { ...cfg.event_windows.death },
      manual: { ...cfg.event_windows.manual },
    },
    watermark: { ...cfg.watermark },
    plugins: {
      ephemeral_auth_on_exit: cfg.plugins?.ephemeral_auth_on_exit ?? false,
      last_plugin_id: cfg.plugins?.last_plugin_id ?? null,
    },
    updater: {
      auto_check_on_startup:
        cfg.updater?.auto_check_on_startup ?? DEFAULT_UPDATER_CONFIG.auto_check_on_startup,
      include_prerelease:
        cfg.updater?.include_prerelease ?? DEFAULT_UPDATER_CONFIG.include_prerelease,
      source: cfg.updater?.source ?? DEFAULT_UPDATER_CONFIG.source,
      mirror_preset: cfg.updater?.mirror_preset ?? DEFAULT_UPDATER_CONFIG.mirror_preset,
      custom_mirror_url:
        cfg.updater?.custom_mirror_url ?? DEFAULT_UPDATER_CONFIG.custom_mirror_url,
    },
  };
}

function sanitizeConfig(draft: AppConfig): AppConfig {
  return {
    ...draft,
    cache_dir: draft.cache_dir.trim() || './cache',
    clips_dir: draft.clips_dir.trim() || './clips',
    export_dir: draft.export_dir.trim() || './exports',
    pubg_demos_dir: draft.pubg_demos_dir?.trim() || null,
    player_nickname_override: draft.player_nickname_override?.trim() || null,
    manual_hotkey: draft.manual_hotkey.trim() || 'F8',
    close_to_tray: Boolean(draft.close_to_tray),
    auto_enable_pubg_replay: Boolean(draft.auto_enable_pubg_replay),
    desktop_audio_device_id: draft.desktop_audio_device_id?.trim() || 'default',
    mic_audio_device_id: draft.mic_audio_device_id?.trim() || 'default',
    capture_pubg_audio_track: Boolean(draft.capture_pubg_audio_track),
    default_export_audio_mode: draft.default_export_audio_mode ?? 'all',
    watermark: {
      ...draft.watermark,
      font_path: draft.watermark.font_path?.trim() || null,
      image_path: draft.watermark.image_path?.trim() || null,
    },
    plugins: {
      ephemeral_auth_on_exit: Boolean(draft.plugins?.ephemeral_auth_on_exit),
      last_plugin_id: draft.plugins?.last_plugin_id ?? null,
    },
    updater: {
      auto_check_on_startup: Boolean(
        draft.updater?.auto_check_on_startup ?? DEFAULT_UPDATER_CONFIG.auto_check_on_startup,
      ),
      include_prerelease: Boolean(
        draft.updater?.include_prerelease ?? DEFAULT_UPDATER_CONFIG.include_prerelease,
      ),
      source: draft.updater?.source ?? DEFAULT_UPDATER_CONFIG.source,
      mirror_preset: draft.updater?.mirror_preset ?? DEFAULT_UPDATER_CONFIG.mirror_preset,
      custom_mirror_url: draft.updater?.custom_mirror_url?.trim() ?? '',
    },
  };
}

function validateCustomMirrorUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (!trimmed) {
    return '自定义镜像前缀不能为空';
  }
  if (/\s/.test(trimmed)) {
    return '自定义镜像前缀不能包含空白字符';
  }
  if (!trimmed.startsWith('https://')) {
    return '自定义镜像前缀必须以 https:// 开头';
  }
  const rest = trimmed.slice('https://'.length).replace(/\/+$/, '');
  if (!rest || rest.startsWith('/')) {
    return '自定义镜像前缀缺少有效主机名';
  }
  const host = rest.split('/')[0];
  if (!host) {
    return '自定义镜像前缀缺少有效主机名';
  }
  return null;
}

function validateUpdaterMirror(cfg: AppConfig): string | null {
  if (cfg.updater.source === 'mirror' && cfg.updater.mirror_preset === 'custom') {
    return validateCustomMirrorUrl(cfg.updater.custom_mirror_url);
  }
  return null;
}

function buildAudioDeviceOptions(
  devices: ObsAudioDevice[],
  currentId: string,
): ObsAudioDevice[] {
  const result: ObsAudioDevice[] = [];
  const seen = new Set<string>();

  if (!devices.some((d) => d.id === 'default')) {
    result.push({ id: 'default', name: '默认设备 (跟随系统)' });
    seen.add('default');
  }

  for (const dev of devices) {
    if (!dev.id || seen.has(dev.id)) continue;
    seen.add(dev.id);
    result.push(dev);
  }

  const normalizedCurrent = currentId?.trim() || 'default';
  if (!seen.has(normalizedCurrent)) {
    result.push({
      id: normalizedCurrent,
      name: `已保存设备 (${normalizedCurrent})`,
    });
  }

  return result;
}

function getReplayStatusMeta(status: PubgReplayCheckStatus | null | undefined): {
  label: string;
  className: string;
} {
  switch (status) {
    case 'enabled':
      return {
        label: '已开启',
        className: 'bg-[#22C55E]/15 text-[#22C55E] border-[#22C55E]/30',
      };
    case 'auto_enabled':
      return {
        label: '已自动开启',
        className: 'bg-emerald-500/15 text-emerald-300 border-emerald-500/30',
      };
    case 'disabled_while_running':
      return {
        label: '运行中未开启',
        className: 'bg-[#F5A623]/15 text-[#F5A623] border-[#F5A623]/30',
      };
    case 'disabled':
      return {
        label: '已关闭',
        className: 'bg-red-500/15 text-red-300 border-red-500/30',
      };
    case 'not_configured':
      return {
        label: '未配置',
        className: 'bg-amber-500/15 text-amber-300 border-amber-500/30',
      };
    case 'file_not_found':
      return {
        label: '未找到游戏配置',
        className: 'bg-white/8 text-slate-400 border-white/12',
      };
    case 'error':
      return {
        label: '检查失败',
        className: 'bg-red-500/15 text-red-300 border-red-500/30',
      };
    default:
      return {
        label: '未检查',
        className: 'bg-white/8 text-slate-400 border-white/12',
      };
  }
}

function formatBytesMb(bytes: number | null | undefined): string {
  if (typeof bytes !== 'number' || !Number.isFinite(bytes) || bytes < 0) {
    return '—';
  }
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatPublishedAt(iso: string | null | undefined): string {
  if (!iso || !iso.trim()) return '—';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, '0');
  const d = String(date.getDate()).padStart(2, '0');
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  return `${y}-${m}-${d} ${hh}:${mm}`;
}

function formatMMSS(sec: number | null | undefined): string {
  if (typeof sec !== 'number' || !Number.isFinite(sec) || sec <= 0) {
    return '00:00';
  }
  const totalSeconds = Math.floor(sec);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}

function buildDefaultDiagnosticZipName(now: Date = new Date()): string {
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, '0');
  const d = String(now.getDate()).padStart(2, '0');
  const hh = String(now.getHours()).padStart(2, '0');
  const mm = String(now.getMinutes()).padStart(2, '0');
  const ss = String(now.getSeconds()).padStart(2, '0');
  return `PUBGAutoRec-diag-${y}${m}${d}-${hh}${mm}${ss}.zip`;
}

function formatVramLabel(vramMb: number | null | undefined): string {
  if (typeof vramMb !== 'number' || !Number.isFinite(vramMb) || vramMb <= 0) {
    return '';
  }
  if (vramMb >= 1024) {
    return `${(vramMb / 1024).toFixed(1)} GB`;
  }
  return `${Math.round(vramMb)} MB`;
}

function getGpuPreferenceLabel(pref: ObsGpuPreference | null | undefined): string {
  switch (pref) {
    case 'high_performance':
      return '高性能独显 (GpuPreference=2)';
    case 'power_saving':
      return '省电/核显 (GpuPreference=1)';
    case 'not_set':
      return '系统默认（未写入偏好）';
    default:
      return '未知';
  }
}

function getEncoderFriendlyLabel(encoderId: string | null | undefined): string {
  switch (encoderId) {
    case 'jim_nvenc':
      return 'NVIDIA NVENC 硬件编码';
    case 'h264_texture_amf':
      return 'AMD AMF 硬件编码';
    case 'obs_qsv11_v2':
      return 'Intel QuickSync 硬件编码';
    case 'obs_x264':
      return 'CPU 软编码 (x264)';
    default:
      return encoderId || '未知';
  }
}

function getUpdateStageLabel(stage: string | null | undefined): string {
  switch (stage) {
    case 'downloading':
      return '正在下载新版本...';
    case 'verifying':
      return '正在校验 SHA-256...';
    case 'ready':
      return '校验通过，准备重启更新...';
    case 'cancelled':
      return '已取消下载';
    default:
      return stage || '正在下载更新...';
  }
}

function getPluginCategoryMeta(category: PluginCategory): {
  label: string;
  className: string;
} {
  switch (category) {
    case 'cloud_drive':
      return {
        label: '网盘',
        className: 'bg-sky-500/15 text-sky-300 border-sky-500/25',
      };
    case 'social':
      return {
        label: '视频平台',
        className: 'bg-[#F5A623]/15 text-[#F5A623] border-[#F5A623]/25',
      };
    case 'assistant':
      return {
        label: '发布助手',
        className: 'bg-emerald-500/15 text-emerald-300 border-emerald-500/25',
      };
    default:
      return {
        label: category,
        className: 'bg-white/8 text-slate-300 border-white/10',
      };
  }
}

function buildInitialLoginValues(fields: FieldSchema[]): Record<string, unknown> {
  const values: Record<string, unknown> = {};
  for (const field of fields) {
    if (field.default !== undefined && field.default !== null) {
      if (field.type === 'tags' && Array.isArray(field.default)) {
        values[field.key] = field.default.map((item) => String(item)).join(',');
      } else {
        values[field.key] = field.default;
      }
    } else if (field.type === 'checkbox') {
      values[field.key] = false;
    } else if (field.type === 'select') {
      values[field.key] = field.options?.[0]?.value ?? '';
    } else {
      values[field.key] = '';
    }
  }
  return values;
}

function hasFilledCookieField(
  fields: FieldSchema[],
  values: Record<string, unknown>,
): boolean {
  return fields.some((field) => {
    if (!field.key.toLowerCase().includes('cookie')) return false;
    const raw = values[field.key];
    return typeof raw === 'string' && raw.trim().length > 0;
  });
}

function getQrStatusText(status: string | null, message: string | null): string {
  if (message && message.trim().length > 0) {
    return message;
  }
  switch (status) {
    case 'waiting':
      return '请使用手机 App 扫描二维码';
    case 'scanned':
      return '已扫码，请在手机端确认登录';
    case 'confirmed':
      return '已确认，正在完成账号绑定...';
    case 'expired':
      return '二维码已过期，请重新发起扫码';
    case 'cancelled':
      return '已取消扫码';
    default:
      return '等待扫码...';
  }
}

function PluginLoginFieldInput({
  pluginId,
  field,
  value,
  disabled,
  onChange,
}: {
  pluginId: string;
  field: FieldSchema;
  value: unknown;
  disabled: boolean;
  onChange: (next: unknown) => void;
}) {
  const inputId = `plugin-login-${pluginId}-${field.key}`;

  if (field.type === 'checkbox') {
    return (
      <label
        htmlFor={inputId}
        className="flex items-center gap-2 text-xs text-slate-200 cursor-pointer select-none"
      >
        <input
          id={inputId}
          type="checkbox"
          checked={Boolean(value)}
          disabled={disabled}
          onChange={(e) => onChange(e.target.checked)}
          className="h-3.5 w-3.5 rounded border-white/20 bg-[#0F1116] accent-[#F5A623] disabled:opacity-50"
        />
        <span>{field.label}</span>
      </label>
    );
  }

  return (
    <div className="space-y-1">
      <label htmlFor={inputId} className="block text-xs font-medium text-slate-300">
        {field.label}
        {field.required && <span className="text-[#F5A623] ml-1">*</span>}
      </label>
      {field.type === 'select' ? (
        <select
          id={inputId}
          value={String(value ?? '')}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none disabled:opacity-50"
        >
          {(field.options ?? []).map((opt) => (
            <option key={opt.value} value={opt.value}>
              {opt.label}
            </option>
          ))}
        </select>
      ) : field.type === 'textarea' ? (
        <textarea
          id={inputId}
          rows={3}
          value={String(value ?? '')}
          placeholder={field.placeholder ?? undefined}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none disabled:opacity-50"
        />
      ) : field.type === 'number' ? (
        <input
          id={inputId}
          type="number"
          value={value === null || value === undefined ? '' : String(value)}
          placeholder={field.placeholder ?? undefined}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm tabular-nums text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none disabled:opacity-50"
        />
      ) : (
        <input
          id={inputId}
          type={field.type === 'password' ? 'password' : 'text'}
          value={String(value ?? '')}
          placeholder={
            field.placeholder ?? (field.type === 'tags' ? '多个标签用逗号分隔' : undefined)
          }
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none disabled:opacity-50"
        />
      )}
    </div>
  );
}

function clampInt(raw: string, min: number, max: number, fallback: number): number {
  const parsed = Number.parseInt(raw, 10);
  if (Number.isNaN(parsed)) return fallback;
  return Math.max(min, Math.min(max, parsed));
}

function normalizeHexColor(value: string): string {
  return /^#[0-9a-fA-F]{6}$/.test(value) ? value : '#ffffff';
}

function isAbsoluteOrUrl(value: string): boolean {
  return /^(?:[a-zA-Z]:[\\/]|[\\/]|https?:|asset:|data:|blob:)/i.test(value);
}

function resolvePreviewImagePath(
  imagePath: string | null,
  pickedLocalPath: string | null,
  savedImagePath: string | null,
  resolvedSavedPath: string | null,
  appRoot: string | null,
): string | null {
  if (!imagePath || imagePath.trim().length === 0) return null;
  if (pickedLocalPath) {
    return toAssetUrl(pickedLocalPath);
  }
  if (imagePath === savedImagePath && resolvedSavedPath) {
    return toAssetUrl(resolvedSavedPath);
  }
  const trimmed = imagePath.trim();
  if (!isAbsoluteOrUrl(trimmed) && appRoot) {
    const cleanRel = trimmed.replace(/^\.[\\/]+/, '');
    return toAssetUrl(joinPath(appRoot, cleanRel));
  }
  return toAssetUrl(trimmed);
}

function ToggleRow({
  id,
  label,
  description,
  checked,
  onChange,
}: {
  id: string;
  label: string;
  description?: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <label
      htmlFor={id}
      className="flex items-center justify-between gap-4 rounded-lg border border-white/8 bg-[#14171F]/70 px-3.5 py-2.5 cursor-pointer hover:border-white/15 transition-colors"
    >
      <div className="min-w-0">
        <div className="text-sm font-medium text-slate-100">{label}</div>
        {description && (
          <div className="text-xs text-slate-400 mt-0.5 leading-relaxed">{description}</div>
        )}
      </div>
      <div className="relative inline-flex items-center shrink-0">
        <input
          id={id}
          type="checkbox"
          checked={checked}
          onChange={(e) => onChange(e.target.checked)}
          className="peer sr-only"
        />
        <span className="h-5 w-9 rounded-full bg-white/15 transition-colors peer-checked:bg-[#F5A623] peer-focus-visible:ring-2 peer-focus-visible:ring-[#F5A623]/70" />
        <span className="pointer-events-none absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform peer-checked:translate-x-4" />
      </div>
    </label>
  );
}

export function SettingsModal({ isOpen, onClose }: SettingsModalProps) {
  const config = useAppStore((s) => s.config);
  const paths = useAppStore((s) => s.paths);
  const appDisplayVersion = useAppStore((s) => s.appDisplayVersion);
  const appSemver = useAppStore((s) => s.appSemver);
  const saveConfig = useAppStore((s) => s.saveConfig);
  const copyWatermarkToPortable = useAppStore((s) => s.copyWatermarkToPortable);
  const plugins = useAppStore((s) => s.plugins);
  const pluginWarnings = useAppStore((s) => s.pluginWarnings);
  const pluginAuth = useAppStore((s) => s.pluginAuth);
  const activeQr = useAppStore((s) => s.activeQr);
  const refreshPlugins = useAppStore((s) => s.refreshPlugins);
  const checkPluginAuth = useAppStore((s) => s.checkPluginAuth);
  const loginPlugin = useAppStore((s) => s.loginPlugin);
  const cancelPluginLogin = useAppStore((s) => s.cancelPluginLogin);
  const logoutPlugin = useAppStore((s) => s.logoutPlugin);
  const openFolder = useAppStore((s) => s.openFolder);
  const obsState = useAppStore((s) => s.obsState);
  const obsAudioDevices = useAppStore((s) => s.obsAudioDevices);
  const refreshObsAudioDevices = useAppStore((s) => s.refreshObsAudioDevices);
  const pubgReplayCheck = useAppStore((s) => s.pubgReplayCheck);
  const checkPubgReplay = useAppStore((s) => s.checkPubgReplay);
  const availableUpdate = useAppStore((s) => s.availableUpdate);
  const updateProgress = useAppStore((s) => s.updateProgress);
  const updateDownloading = useAppStore((s) => s.updateDownloading);
  const updateChecking = useAppStore((s) => s.updateChecking);
  const checkForUpdates = useAppStore((s) => s.checkForUpdates);
  const startUpdateDownload = useAppStore((s) => s.startUpdateDownload);
  const cancelUpdateDownload = useAppStore((s) => s.cancelUpdateDownload);
  const gpuDiagnostics = useAppStore((s) => s.gpuDiagnostics);
  const diagnosticSummary = useAppStore((s) => s.diagnosticSummary);
  const exportingDiagnostic = useAppStore((s) => s.exportingDiagnostic);
  const updatingGpuPreference = useAppStore((s) => s.updatingGpuPreference);
  const refreshGpuDiagnostics = useAppStore((s) => s.refreshGpuDiagnostics);
  const setObsGpuPreference = useAppStore((s) => s.setObsGpuPreference);
  const refreshDiagnosticSummary = useAppStore((s) => s.refreshDiagnosticSummary);
  const exportDiagnosticZip = useAppStore((s) => s.exportDiagnosticZip);

  const [activeTab, setActiveTab] = useState<SettingsTab>('storage');
  const [draft, setDraft] = useState<AppConfig | null>(() =>
    config ? cloneConfig(config) : null,
  );
  const [copyToPortable, setCopyToPortable] = useState(true);
  const [pickedLocalImage, setPickedLocalImage] = useState<string | null>(null);
  const [copyingImage, setCopyingImage] = useState(false);
  const [saving, setSaving] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  // Recording & About tab UI state
  const [refreshingAudioDevices, setRefreshingAudioDevices] = useState(false);
  const [refreshingGpuDiagnostics, setRefreshingGpuDiagnostics] = useState(false);
  const [checkingReplay, setCheckingReplay] = useState(false);
  const [localCheckingUpdate, setLocalCheckingUpdate] = useState(false);
  const [preparingUpdateDownload, setPreparingUpdateDownload] = useState(false);
  const [includeObsLogs, setIncludeObsLogs] = useState(true);
  const [pickingDiagPath, setPickingDiagPath] = useState(false);

  // Plugin tab UI state
  const [refreshingPlugins, setRefreshingPlugins] = useState(false);
  const [expandedPluginId, setExpandedPluginId] = useState<string | null>(null);
  const [loginValues, setLoginValues] = useState<Record<string, unknown>>({});
  const [loggingInPluginId, setLoggingInPluginId] = useState<string | null>(null);
  const [loggingOutPluginId, setLoggingOutPluginId] = useState<string | null>(null);
  const [loginError, setLoginError] = useState<string | null>(null);
  const [qrPreview, setQrPreview] = useState<{
    pluginId: string;
    qrContent: string;
    dataUrl: string;
  } | null>(null);

  const checkedAuthIdsRef = useRef<Set<string>>(new Set());
  const loggingInRef = useRef<string | null>(null);
  const loginAttemptIdRef = useRef(0);

  const activeQrPluginId = activeQr?.plugin_id ?? null;
  const activeQrContent = activeQr?.qr_content ?? null;
  const obsConnected = obsState.state === 'idle' || obsState.state === 'recording';

  useEffect(() => {
    loggingInRef.current = loggingInPluginId;
  }, [loggingInPluginId]);

  useEffect(() => {
    if (isOpen && config) {
      setDraft(cloneConfig(config));
      setPickedLocalImage(null);
      setErrorMsg(null);
    } else if (!isOpen) {
      checkedAuthIdsRef.current.clear();
      loginAttemptIdRef.current += 1;
      if (loggingInRef.current) {
        void cancelPluginLogin(loggingInRef.current);
      }
      setExpandedPluginId(null);
      setLoggingInPluginId(null);
      setLoggingOutPluginId(null);
      setLoginError(null);
      setQrPreview(null);
      setRefreshingAudioDevices(false);
      setRefreshingGpuDiagnostics(false);
      setCheckingReplay(false);
      setLocalCheckingUpdate(false);
      setPreparingUpdateDownload(false);
      setIncludeObsLogs(true);
      setPickingDiagPath(false);
    }
  }, [isOpen, config, cancelPluginLogin]);

  useEffect(() => {
    if (!isOpen || activeTab !== 'recording' || !obsConnected) return;
    void refreshObsAudioDevices();
  }, [isOpen, activeTab, obsConnected, refreshObsAudioDevices]);

  useEffect(() => {
    if (!isOpen || activeTab !== 'recording') return;
    void refreshGpuDiagnostics();
  }, [isOpen, activeTab, refreshGpuDiagnostics]);

  useEffect(() => {
    if (!isOpen || activeTab !== 'about') return;
    void refreshDiagnosticSummary();
  }, [isOpen, activeTab, refreshDiagnosticSummary]);

  useEffect(() => {
    if (!isOpen || activeTab !== 'plugins') return;
    for (const plugin of plugins) {
      if (
        plugin.auth.mode !== 'none' &&
        !(plugin.id in pluginAuth) &&
        !checkedAuthIdsRef.current.has(plugin.id)
      ) {
        checkedAuthIdsRef.current.add(plugin.id);
        void checkPluginAuth(plugin.id);
      }
    }
  }, [isOpen, activeTab, plugins, pluginAuth, checkPluginAuth]);

  useEffect(() => {
    if (!isOpen || !expandedPluginId || activeQrPluginId !== expandedPluginId) {
      setQrPreview(null);
      return;
    }
    if (!activeQrContent) {
      setQrPreview((prev) =>
        prev && prev.pluginId === expandedPluginId ? prev : null,
      );
      return;
    }

    let cancelled = false;
    setQrPreview(null);

    void QRCode.toDataURL(activeQrContent, { width: 200, margin: 2 })
      .then((dataUrl) => {
        if (!cancelled) {
          setQrPreview({
            pluginId: expandedPluginId,
            qrContent: activeQrContent,
            dataUrl,
          });
        }
      })
      .catch(() => {
        if (!cancelled) {
          setLoginError('二维码渲染失败，请重试');
        }
      });

    return () => {
      cancelled = true;
    };
  }, [isOpen, expandedPluginId, activeQrPluginId, activeQrContent]);

  useEffect(() => {
    if (!isOpen) return;
    const handleKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.key !== 'Escape' || saving) return;
      const { closeConfirmOpen, pubgReplayModalOpen } = useAppStore.getState();
      if (closeConfirmOpen || pubgReplayModalOpen) return;
      onClose();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [isOpen, saving, onClose]);

  const activeDraft = draft ?? (config ? cloneConfig(config) : null);

  const previewImageUrl = useMemo(() => {
    if (!activeDraft || !config) return null;
    return resolvePreviewImagePath(
      activeDraft.watermark.image_path,
      pickedLocalImage,
      config.watermark.image_path,
      paths?.watermark_image ?? null,
      paths?.app_root ?? null,
    );
  }, [activeDraft, config, pickedLocalImage, paths]);

  if (!isOpen || !config || !activeDraft) {
    return null;
  }

  const updateDraft = (updater: (prev: AppConfig) => AppConfig) => {
    setDraft((prev) => updater(prev ?? cloneConfig(config)));
  };

  const updateEventWindow = (key: EventWindowKey, patch: Partial<EventWindow>) => {
    updateDraft((prev) => ({
      ...prev,
      event_windows: {
        ...prev.event_windows,
        [key]: {
          ...prev.event_windows[key],
          ...patch,
        },
      },
    }));
  };

  const updateWatermark = (patch: Partial<WatermarkConfig>) => {
    updateDraft((prev) => ({
      ...prev,
      watermark: {
        ...prev.watermark,
        ...patch,
      },
    }));
  };

  const updateUpdater = (patch: Partial<UpdaterConfig>) => {
    updateDraft((prev) => ({
      ...prev,
      updater: {
        ...(prev.updater ?? DEFAULT_UPDATER_CONFIG),
        ...patch,
      },
    }));
  };

  const handleBrowseDir = async (
    field: 'cache_dir' | 'clips_dir' | 'export_dir' | 'pubg_demos_dir',
    title: string,
  ) => {
    try {
      const picked = await ipc.pickDirectory(title);
      if (picked) {
        updateDraft((prev) => ({
          ...prev,
          [field]: picked,
        }));
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '选择文件夹失败');
    }
  };

  const handleResetPortablePaths = () => {
    updateDraft((prev) => ({
      ...prev,
      cache_dir: './cache',
      clips_dir: './clips',
      export_dir: './exports',
      pubg_demos_dir: null,
    }));
  };

  const handlePickWatermarkImage = async () => {
    setErrorMsg(null);
    try {
      const picked = await ipc.pickImageFile('选择水印图片');
      if (!picked) return;
      if (copyToPortable) {
        setCopyingImage(true);
        try {
          const portablePath = await copyWatermarkToPortable(picked);
          if (portablePath) {
            setPickedLocalImage(null);
            updateWatermark({ image_path: portablePath });
          } else {
            setPickedLocalImage(picked);
            updateWatermark({ image_path: picked });
          }
        } finally {
          setCopyingImage(false);
        }
      } else {
        setPickedLocalImage(picked);
        updateWatermark({ image_path: picked });
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '选择或复制水印图片失败');
    }
  };

  const handleRefreshPlugins = async () => {
    setRefreshingPlugins(true);
    checkedAuthIdsRef.current.clear();
    try {
      await refreshPlugins();
      const refreshed = useAppStore.getState().plugins;
      await Promise.all(
        refreshed
          .filter((p) => p.auth.mode !== 'none')
          .map((p) => {
            checkedAuthIdsRef.current.add(p.id);
            return checkPluginAuth(p.id);
          }),
      );
    } finally {
      setRefreshingPlugins(false);
    }
  };

  const handleCancelLoginDrawer = async (pluginId: string) => {
    loginAttemptIdRef.current += 1;
    const shouldCancel = loggingInRef.current === pluginId;
    setExpandedPluginId((curr) => (curr === pluginId ? null : curr));
    setLoggingInPluginId((curr) => (curr === pluginId ? null : curr));
    setLoginError(null);
    setQrPreview(null);
    if (shouldCancel) {
      await cancelPluginLogin(pluginId);
    }
  };

  const handleToggleLoginDrawer = (plugin: PluginManifest) => {
    if (expandedPluginId === plugin.id) {
      void handleCancelLoginDrawer(plugin.id);
      return;
    }
    loginAttemptIdRef.current += 1;
    if (loggingInRef.current && loggingInRef.current !== plugin.id) {
      void cancelPluginLogin(loggingInRef.current);
      setLoggingInPluginId(null);
    }
    setExpandedPluginId(plugin.id);
    setLoginValues(buildInitialLoginValues(plugin.auth.login_fields));
    setLoginError(null);
    setQrPreview(null);
  };

  const handleSubmitPluginLogin = async (plugin: PluginManifest) => {
    const payload: Record<string, unknown> = {};
    for (const field of plugin.auth.login_fields) {
      const raw = loginValues[field.key];
      if (field.type === 'checkbox') {
        payload[field.key] = Boolean(raw);
        continue;
      }
      if (field.type === 'number') {
        const str = raw === null || raw === undefined ? '' : String(raw).trim();
        if (field.required && str.length === 0) {
          setLoginError(`请填写必填项：${field.label}`);
          return;
        }
        if (str.length > 0) {
          const parsed = Number(str);
          if (Number.isNaN(parsed)) {
            setLoginError(`请输入有效数字：${field.label}`);
            return;
          }
          payload[field.key] = parsed;
        }
        continue;
      }
      if (field.type === 'tags') {
        const tags = Array.isArray(raw)
          ? raw.map((item) => String(item).trim()).filter(Boolean)
          : String(raw ?? '')
              .split(/[,，]/)
              .map((item) => item.trim())
              .filter(Boolean);
        if (field.required && tags.length === 0) {
          setLoginError(`请填写必填项：${field.label}`);
          return;
        }
        payload[field.key] = tags.join(',');
        continue;
      }
      const str = typeof raw === 'string' ? raw : raw == null ? '' : String(raw);
      const trimmed = str.trim();
      if (field.required && trimmed.length === 0) {
        setLoginError(`请填写必填项：${field.label}`);
        return;
      }
      payload[field.key] = field.type === 'password' ? str : trimmed;
    }

    const attemptId = ++loginAttemptIdRef.current;
    setLoginError(null);
    setQrPreview(null);
    setLoggingInPluginId(plugin.id);
    try {
      const result = await loginPlugin(plugin.id, payload);
      if (loginAttemptIdRef.current !== attemptId) return;
      const latestAuth = result ?? useAppStore.getState().pluginAuth[plugin.id] ?? null;
      if (latestAuth?.logged_in) {
        setExpandedPluginId(null);
        setQrPreview(null);
        setLoginError(null);
      } else {
        setLoginError(latestAuth?.message || '账号绑定未完成，请检查输入或重试');
      }
    } catch (err) {
      if (loginAttemptIdRef.current !== attemptId) return;
      setLoginError(err instanceof Error ? err.message : '账号绑定失败，请重试');
    } finally {
      if (loginAttemptIdRef.current === attemptId) {
        setLoggingInPluginId((curr) => (curr === plugin.id ? null : curr));
      }
    }
  };

  const handleLogoutPlugin = async (pluginId: string) => {
    setLoggingOutPluginId(pluginId);
    try {
      await logoutPlugin(pluginId);
    } finally {
      setLoggingOutPluginId((curr) => (curr === pluginId ? null : curr));
    }
  };

  const handleRefreshAudioDevices = async () => {
    setRefreshingAudioDevices(true);
    try {
      await refreshObsAudioDevices();
    } finally {
      setRefreshingAudioDevices(false);
    }
  };

  const handleCheckReplay = async () => {
    setCheckingReplay(true);
    setErrorMsg(null);
    try {
      await checkPubgReplay(true, true);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '检查 PUBG 回放配置失败');
    } finally {
      setCheckingReplay(false);
    }
  };

  const handleCheckForUpdates = async () => {
    setErrorMsg(null);
    const sanitized = sanitizeConfig(activeDraft);
    const mirrorErr = validateUpdaterMirror(sanitized);
    if (mirrorErr) {
      setErrorMsg(mirrorErr);
      return;
    }

    setLocalCheckingUpdate(true);
    try {
      const baseline = sanitizeConfig(cloneConfig(config));
      if (JSON.stringify(sanitized) !== JSON.stringify(baseline)) {
        await saveConfig(sanitized);
      }
      await checkForUpdates();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '检查更新失败，请稍后重试');
    } finally {
      setLocalCheckingUpdate(false);
    }
  };

  const handleStartUpdateDownload = async () => {
    setErrorMsg(null);
    const sanitized = sanitizeConfig(activeDraft);
    const mirrorErr = validateUpdaterMirror(sanitized);
    if (mirrorErr) {
      setErrorMsg(mirrorErr);
      return;
    }

    setPreparingUpdateDownload(true);
    try {
      const baseline = sanitizeConfig(cloneConfig(config));
      if (JSON.stringify(sanitized) !== JSON.stringify(baseline)) {
        await saveConfig(sanitized);
      }
      await startUpdateDownload();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '启动更新下载失败，请稍后重试');
    } finally {
      setPreparingUpdateDownload(false);
    }
  };

  const handleRefreshGpuDiagnostics = async () => {
    setRefreshingGpuDiagnostics(true);
    try {
      await refreshGpuDiagnostics();
    } finally {
      setRefreshingGpuDiagnostics(false);
    }
  };

  const handleSetObsGpuPreference = async (mode: 'high_performance' | 'remove') => {
    setErrorMsg(null);
    try {
      await setObsGpuPreference(mode);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '更新便携 OBS 显卡偏好失败');
    }
  };

  const handleExportDiagnosticZipWithDialog = async () => {
    setErrorMsg(null);
    setPickingDiagPath(true);
    try {
      const defaultName = buildDefaultDiagnosticZipName();
      const chosenPath = await ipc.pickSaveZipPath(defaultName);
      if (!chosenPath) return;
      await exportDiagnosticZip(chosenPath, includeObsLogs, true);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '导出诊断包失败');
    } finally {
      setPickingDiagPath(false);
    }
  };

  const handleQuickExportDiagnosticZip = async () => {
    setErrorMsg(null);
    try {
      await exportDiagnosticZip(null, includeObsLogs, true);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '快速导出诊断包失败');
    }
  };

  const handleSave = async () => {
    setErrorMsg(null);
    const sanitized = sanitizeConfig(activeDraft);
    const mirrorErr = validateUpdaterMirror(sanitized);
    if (mirrorErr) {
      setErrorMsg(mirrorErr);
      return;
    }

    setSaving(true);
    try {
      await saveConfig(sanitized);
      onClose();
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : '保存设置失败，请重试');
    } finally {
      setSaving(false);
    }
  };

  const wm = activeDraft.watermark;
  const opacityPercent = Math.round(Math.max(0, Math.min(1, wm.opacity)) * 100);

  const previewPositionStyle = (() => {
    const mx = `${Math.min(40, (wm.margin_x / 1920) * 100).toFixed(2)}%`;
    const my = `${Math.min(40, (wm.margin_y / 1080) * 100).toFixed(2)}%`;
    switch (wm.position) {
      case 'top_left':
        return { top: my, left: mx };
      case 'top_right':
        return { top: my, right: mx };
      case 'bottom_left':
        return { bottom: my, left: mx };
      case 'bottom_right':
      default:
        return { bottom: my, right: mx };
    }
  })();

  const displayVersion = appDisplayVersion || 'alpha0.4';
  const semver = appSemver || '0.4.0-alpha.4';
  const desktopAudioOptions = buildAudioDeviceOptions(
    obsAudioDevices?.desktop ?? [],
    activeDraft.desktop_audio_device_id,
  );
  const micAudioOptions = buildAudioDeviceOptions(
    obsAudioDevices?.mic ?? [],
    activeDraft.mic_audio_device_id,
  );
  const replayStatusMeta = getReplayStatusMeta(pubgReplayCheck?.status);
  const updaterDraft = activeDraft.updater ?? DEFAULT_UPDATER_CONFIG;
  const isCheckingUpdates = updateChecking || localCheckingUpdate;
  const hasUpdateAvailable = Boolean(availableUpdate?.has_update);
  const isExportingDiag = exportingDiagnostic || pickingDiagPath;
  const diagSegmentCount = diagnosticSummary?.segment_count ?? 0;
  const diagTotalRecordedSec = diagnosticSummary?.total_recorded_sec ?? 0;
  const diagRoughCutMatches = diagnosticSummary?.rough_cut_matches ?? 0;
  const diagRoughCutClips = diagnosticSummary?.rough_cut_clips ?? 0;
  const diagExportCount = diagnosticSummary?.export_count ?? 0;
  const diagAnomalyCount = diagnosticSummary?.anomaly_count ?? 0;
  const diagAnomalies = diagnosticSummary?.anomalies ?? [];

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget && !saving) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="系统设置"
        className="w-full max-w-4xl max-h-[88vh] flex flex-col rounded-xl bg-[#14171F] border border-white/10 shadow-2xl overflow-hidden text-slate-100"
      >
        {/* Header */}
        <div className="shrink-0 flex items-center justify-between px-5 py-3.5 border-b border-white/8 bg-[#10131A]">
          <div className="flex items-center gap-3">
            <div className="h-8 w-8 rounded-lg bg-[#F5A623]/15 border border-[#F5A623]/30 flex items-center justify-center text-[#F5A623]">
              <Settings className="h-4 w-4" />
            </div>
            <div>
              <h2 className="text-base font-semibold text-white leading-tight">系统设置</h2>
              <p className="text-xs text-slate-400 mt-0.5">
                所有配置保存在程序根目录 config.json，支持 U 盘随身携带
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            disabled={saving}
            aria-label="关闭设置"
            className="h-8 w-8 rounded-lg flex items-center justify-center text-slate-400 hover:text-white hover:bg-white/8 transition-colors disabled:opacity-40"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* 6-Tab Bar */}
        <div
          role="tablist"
          aria-label="设置分类"
          className="shrink-0 flex items-center gap-1 px-5 pt-2 border-b border-white/8 bg-[#10131A]/70 overflow-x-auto overflow-y-hidden"
        >
          {TABS.map((tab) => {
            const Icon = tab.icon;
            const active = activeTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => setActiveTab(tab.id)}
                className={`relative shrink-0 flex items-center gap-2 px-4 py-2.5 text-sm font-medium rounded-t-lg transition-colors whitespace-nowrap ${
                  active
                    ? 'text-[#F5A623] bg-[#14171F]'
                    : 'text-slate-400 hover:text-slate-200 hover:bg-white/4'
                }`}
              >
                <Icon className="h-4 w-4" />
                <span>{tab.label}</span>
                {tab.id === 'about' && hasUpdateAvailable && (
                  <span
                    data-testid="settings-about-update-dot"
                    title="发现新版本"
                    aria-hidden="true"
                    className="h-2 w-2 rounded-full bg-[#EF4444] shrink-0"
                  />
                )}
                {active && (
                  <span className="absolute inset-x-0 bottom-0 h-0.5 bg-[#F5A623] rounded-full" />
                )}
              </button>
            );
          })}
        </div>

        {/* Tab Body */}
        <div role="tabpanel" className="flex-1 min-h-0 overflow-y-auto p-5 space-y-4">
          {/* Tab 1: 存储路径 */}
          {activeTab === 'storage' && (
            <>
              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                <div className="flex items-center justify-between gap-2">
                  <div>
                    <h3 className="text-sm font-semibold text-white">目录路径配置</h3>
                    <p className="text-xs text-slate-400 mt-0.5">
                      默认使用相对路径实现绿色便携；如修改盘符在另一台电脑不存在将自动回退默认目录
                    </p>
                  </div>
                  <button
                    type="button"
                    onClick={handleResetPortablePaths}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors shrink-0"
                  >
                    <RotateCcw className="h-3.5 w-3.5" />
                    恢复默认便携路径
                  </button>
                </div>

                <div className="space-y-3">
                  {(
                    [
                      {
                        field: 'cache_dir',
                        id: 'cfg-cache-dir',
                        label: '缓存目录 (cache_dir)',
                        placeholder: './cache',
                        hint: paths?.cache_dir
                          ? `当前解析：${paths.cache_dir}`
                          : '暂存整局 OBS 录制原片',
                        dialogTitle: '选择缓存目录',
                      },
                      {
                        field: 'clips_dir',
                        id: 'cfg-clips-dir',
                        label: '素材目录 (clips_dir)',
                        placeholder: './clips',
                        hint: paths?.clips_dir
                          ? `当前解析：${paths.clips_dir}`
                          : '按对局归档粗剪片段与 events.json',
                        dialogTitle: '选择素材目录',
                      },
                      {
                        field: 'export_dir',
                        id: 'cfg-export-dir',
                        label: '导出目录 (export_dir)',
                        placeholder: './exports',
                        hint: paths?.export_dir
                          ? `当前解析：${paths.export_dir}`
                          : '存放精剪合成导出的最终 MP4',
                        dialogTitle: '选择导出目录',
                      },
                      {
                        field: 'pubg_demos_dir',
                        id: 'cfg-demos-dir',
                        label: 'PUBG 回放目录 (pubg_demos_dir，可选)',
                        placeholder: '留空自动检测 %LOCALAPPDATA%\\TslGame\\Saved\\Demos',
                        hint: paths?.demos_dir
                          ? `当前解析：${paths.demos_dir}`
                          : '留空时运行时自动探测系统 PUBG Demos 目录',
                        dialogTitle: '选择 PUBG Demos 回放目录',
                      },
                    ] as const
                  ).map((item) => {
                    const value =
                      item.field === 'pubg_demos_dir'
                        ? activeDraft.pubg_demos_dir ?? ''
                        : activeDraft[item.field];
                    return (
                      <div key={item.field} className="space-y-1">
                        <div className="flex items-center justify-between gap-2">
                          <label
                            htmlFor={item.id}
                            className="text-xs font-medium text-slate-300"
                          >
                            {item.label}
                          </label>
                          <span className="text-[11px] text-slate-500 truncate max-w-[55%]">
                            {item.hint}
                          </span>
                        </div>
                        <div className="flex items-center gap-2">
                          <input
                            id={item.id}
                            type="text"
                            value={value}
                            placeholder={item.placeholder}
                            onChange={(e) => {
                              const nextVal = e.target.value;
                              updateDraft((prev) => ({
                                ...prev,
                                [item.field]:
                                  item.field === 'pubg_demos_dir'
                                    ? nextVal.trim() === ''
                                      ? null
                                      : nextVal
                                    : nextVal,
                              }));
                            }}
                            className="flex-1 rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none font-mono"
                          />
                          <button
                            type="button"
                            onClick={() => handleBrowseDir(item.field, item.dialogTitle)}
                            aria-label={`浏览 ${item.label}`}
                            className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-3 py-2 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors shrink-0"
                          >
                            <FolderOpen className="h-3.5 w-3.5" />
                            浏览
                          </button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>

              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-3">
                <h3 className="text-sm font-semibold text-white">缓存自动清理</h3>
                <ToggleRow
                  id="cfg-delete-cache-after-rough-cut"
                  label="粗剪成功后自动删除缓存原片"
                  description="仅在所有粗剪 MP4 片段与 events.json 校验写入成功后才删除原片，安全释放网吧硬盘空间"
                  checked={activeDraft.delete_cache_after_rough_cut}
                  onChange={(checked) =>
                    updateDraft((prev) => ({
                      ...prev,
                      delete_cache_after_rough_cut: checked,
                    }))
                  }
                />
                <ToggleRow
                  id="cfg-delete-zero-event-cache"
                  label="无事件对局自动删缓存"
                  description="对局结束后未产生任何启用事件且无手动标记时，自动清理该局缓存视频"
                  checked={activeDraft.delete_zero_event_cache}
                  onChange={(checked) =>
                    updateDraft((prev) => ({
                      ...prev,
                      delete_zero_event_cache: checked,
                    }))
                  }
                />
              </section>
            </>
          )}

          {/* Tab 2: 事件与粗剪 */}
          {activeTab === 'events' && (
            <>
              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-3">
                <div>
                  <h3 className="text-sm font-semibold text-white">事件检测与粗剪余量</h3>
                  <p className="text-xs text-slate-400 mt-0.5">
                    控制哪些对局事件会被自动粗剪，以及每个事件向前/向后保留的粗剪素材秒数
                  </p>
                </div>

                <div className="divide-y divide-white/6 rounded-lg border border-white/8 bg-[#14171F]/70 overflow-hidden">
                  {EVENT_ROWS.map((row) => {
                    const win = activeDraft.event_windows[row.key];
                    return (
                      <div
                        key={row.key}
                        className="flex flex-wrap items-center justify-between gap-3 px-3.5 py-2.5"
                      >
                        <label className="flex items-center gap-3 cursor-pointer min-w-[200px] flex-1">
                          <input
                            type="checkbox"
                            checked={win.enabled}
                            aria-label={`启用 ${row.label}`}
                            onChange={(e) =>
                              updateEventWindow(row.key, { enabled: e.target.checked })
                            }
                            className="h-4 w-4 rounded border-white/20 bg-[#0F1116] accent-[#F5A623]"
                          />
                          <span className={`h-2.5 w-2.5 rounded-full shrink-0 ${row.dotClass}`} />
                          <div>
                            <div className="text-sm font-medium text-slate-100">{row.label}</div>
                            <div className="text-xs text-slate-400">{row.desc}</div>
                          </div>
                        </label>

                        <div className="flex items-center gap-3 tabular-nums">
                          <div className="flex items-center gap-1.5">
                            <span className="text-xs text-slate-400">前</span>
                            <input
                              type="number"
                              min={0}
                              max={120}
                              value={win.pre_sec}
                              disabled={!win.enabled}
                              aria-label={`${row.label} 前置秒数`}
                              onChange={(e) =>
                                updateEventWindow(row.key, {
                                  pre_sec: clampInt(e.target.value, 0, 120, win.pre_sec),
                                })
                              }
                              className="w-16 rounded-md border border-white/10 bg-[#0F1116] px-2 py-1 text-center text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none disabled:opacity-40"
                            />
                            <span className="text-xs text-slate-400">s</span>
                          </div>
                          <div className="flex items-center gap-1.5">
                            <span className="text-xs text-slate-400">后</span>
                            <input
                              type="number"
                              min={0}
                              max={120}
                              value={win.post_sec}
                              disabled={!win.enabled}
                              aria-label={`${row.label} 后置秒数`}
                              onChange={(e) =>
                                updateEventWindow(row.key, {
                                  post_sec: clampInt(e.target.value, 0, 120, win.post_sec),
                                })
                              }
                              className="w-16 rounded-md border border-white/10 bg-[#0F1116] px-2 py-1 text-center text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none disabled:opacity-40"
                            />
                            <span className="text-xs text-slate-400">s</span>
                          </div>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>

              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                <h3 className="text-sm font-semibold text-white">聚类合并与默认精剪保留</h3>
                <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                  <div className="rounded-lg border border-white/8 bg-[#14171F]/70 p-3.5 space-y-2">
                    <label
                      htmlFor="cfg-merge-gap"
                      className="block text-sm font-medium text-slate-100"
                    >
                      相邻事件自动合并间隔
                    </label>
                    <p className="text-xs text-slate-400">
                      两个事件原始时间差不超过该秒数时自动合并为同一片段（默认 25s）
                    </p>
                    <div className="flex items-center gap-2 pt-1 tabular-nums">
                      <input
                        id="cfg-merge-gap"
                        type="number"
                        min={0}
                        max={180}
                        value={activeDraft.merge_gap_sec}
                        onChange={(e) =>
                          updateDraft((prev) => ({
                            ...prev,
                            merge_gap_sec: clampInt(
                              e.target.value,
                              0,
                              180,
                              prev.merge_gap_sec,
                            ),
                          }))
                        }
                        className="w-24 rounded-md border border-white/10 bg-[#0F1116] px-2.5 py-1.5 text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none"
                      />
                      <span className="text-xs text-slate-400">秒</span>
                    </div>
                  </div>

                  <div className="rounded-lg border border-white/8 bg-[#14171F]/70 p-3.5 space-y-2">
                    <div className="text-sm font-medium text-slate-100">默认精剪保留</div>
                    <p className="text-xs text-slate-400">
                      粗剪完成后每段素材默认的精剪起止余量，可在时间轴随时拖动微调
                    </p>
                    <div className="flex items-center gap-4 pt-1 tabular-nums">
                      <label className="flex items-center gap-1.5 text-xs text-slate-300">
                        <span>前</span>
                        <input
                          type="number"
                          min={0}
                          max={120}
                          aria-label="默认精剪保留 前秒数"
                          value={activeDraft.default_export_pre_sec}
                          onChange={(e) =>
                            updateDraft((prev) => ({
                              ...prev,
                              default_export_pre_sec: clampInt(
                                e.target.value,
                                0,
                                120,
                                prev.default_export_pre_sec,
                              ),
                            }))
                          }
                          className="w-20 rounded-md border border-white/10 bg-[#0F1116] px-2 py-1.5 text-center text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none"
                        />
                        <span className="text-slate-400">s</span>
                      </label>
                      <label className="flex items-center gap-1.5 text-xs text-slate-300">
                        <span>后</span>
                        <input
                          type="number"
                          min={0}
                          max={120}
                          aria-label="默认精剪保留 后秒数"
                          value={activeDraft.default_export_post_sec}
                          onChange={(e) =>
                            updateDraft((prev) => ({
                              ...prev,
                              default_export_post_sec: clampInt(
                                e.target.value,
                                0,
                                120,
                                prev.default_export_post_sec,
                              ),
                            }))
                          }
                          className="w-20 rounded-md border border-white/10 bg-[#0F1116] px-2 py-1.5 text-center text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none"
                        />
                        <span className="text-slate-400">s</span>
                      </label>
                    </div>
                  </div>
                </div>
              </section>
            </>
          )}

          {/* Tab 3: 录制与热键 */}
          {activeTab === 'recording' && (
            <>
              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                <h3 className="text-sm font-semibold text-white">OBS 录制与捕获设置</h3>

                <ToggleRow
                  id="cfg-auto-record"
                  label="自动检测 PUBG 启停录屏"
                  description="检测到 TslGame.exe 启动后自动开录，对局结束自动粗剪并衔接下一局"
                  checked={activeDraft.auto_record_on_pubg}
                  onChange={(checked) =>
                    updateDraft((prev) => ({ ...prev, auto_record_on_pubg: checked }))
                  }
                />

                <div className="space-y-2">
                  <div className="text-xs font-medium text-slate-300">捕获模式</div>
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                    {(
                      [
                        {
                          value: 'game' as CaptureMode,
                          title: '游戏窗口',
                          desc: '锁定 PUBG 游戏渲染窗口，零拷贝且 Alt-Tab 切出防桌面隐私泄密，推荐全屏与无边框玩家首选',
                        },
                        {
                          value: 'game_fullscreen' as CaptureMode,
                          title: '全屏游戏',
                          desc: '捕获任意全屏独占游戏画面，适配全屏独占渲染模式',
                        },
                        {
                          value: 'window_wgc' as CaptureMode,
                          title: '窗口捕获 (WGC 无注入)',
                          desc: '通过 Windows Graphics Capture 零注入捕获窗口；推荐无边框窗口/窗口化玩家使用；独占全屏请优先使用「游戏窗口」或「全屏游戏」',
                        },
                        {
                          value: 'display' as CaptureMode,
                          title: '显示器捕获',
                          desc: '捕获主显示器全屏画面，双显卡下经 WGC 跨卡可用，作为兜底模式',
                        },
                      ] as const
                    ).map((opt) => {
                      const selected = activeDraft.capture_mode === opt.value;
                      const descId = `cfg-capture-mode-desc-${opt.value}`;
                      return (
                        <button
                          key={opt.value}
                          type="button"
                          aria-label={opt.title}
                          aria-describedby={descId}
                          aria-pressed={selected}
                          onClick={() =>
                            updateDraft((prev) => ({ ...prev, capture_mode: opt.value }))
                          }
                          className={`text-left rounded-lg border p-3 transition-colors ${
                            selected
                              ? 'border-[#F5A623] bg-[#F5A623]/10'
                              : 'border-white/8 bg-[#14171F]/70 hover:border-white/20'
                          }`}
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span
                              className={`text-sm font-medium ${
                                selected ? 'text-[#F5A623]' : 'text-slate-100'
                              }`}
                            >
                              {opt.title}
                            </span>
                            {selected && <Check className="h-4 w-4 text-[#F5A623] shrink-0" />}
                          </div>
                          <p
                            id={descId}
                            className="text-xs text-slate-400 mt-1 leading-relaxed"
                          >
                            {opt.desc}
                          </p>
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="space-y-2">
                  <div className="text-xs font-medium text-slate-300">录制分辨率</div>
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                    {(
                      [
                        {
                          value: 'native_cap_1080p' as RecordResolution,
                          title: '1080p60 (推荐)',
                          desc: '按主显示器比例最高 1080p60，占用极低且兼顾网吧硬盘空间',
                        },
                        {
                          value: 'native' as RecordResolution,
                          title: '原生最高 1440p60',
                          desc: '按主显示器原生分辨率录制（封顶 2560×1440 60fps）',
                        },
                      ] as const
                    ).map((opt) => {
                      const selected = activeDraft.record_resolution === opt.value;
                      return (
                        <button
                          key={opt.value}
                          type="button"
                          aria-pressed={selected}
                          onClick={() =>
                            updateDraft((prev) => ({ ...prev, record_resolution: opt.value }))
                          }
                          className={`text-left rounded-lg border p-3 transition-colors ${
                            selected
                              ? 'border-[#F5A623] bg-[#F5A623]/10'
                              : 'border-white/8 bg-[#14171F]/70 hover:border-white/20'
                          }`}
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span
                              className={`text-sm font-medium ${
                                selected ? 'text-[#F5A623]' : 'text-slate-100'
                              }`}
                            >
                              {opt.title}
                            </span>
                            {selected && <Check className="h-4 w-4 text-[#F5A623] shrink-0" />}
                          </div>
                          <p className="text-xs text-slate-400 mt-1 leading-relaxed">{opt.desc}</p>
                        </button>
                      );
                    })}
                  </div>
                </div>
              </section>

              <section
                data-testid="settings-gpu-card"
                className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-3.5"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Cpu className="h-4 w-4 text-[#F5A623] shrink-0" />
                    <div>
                      <div className="flex flex-wrap items-center gap-2">
                        <h3 className="text-sm font-semibold text-white">显卡与编码器状态</h3>
                        {gpuDiagnostics && (
                          <span
                            className={`rounded-full border px-2 py-0.5 text-[10px] font-medium ${
                              gpuDiagnostics.is_hybrid_laptop
                                ? 'border-[#F5A623]/30 bg-[#F5A623]/12 text-[#F5A623]'
                                : 'border-white/10 bg-white/6 text-slate-300'
                            }`}
                          >
                            {gpuDiagnostics.is_hybrid_laptop
                              ? '双显卡笔记本 (Optimus)'
                              : '标准显卡环境'}
                          </span>
                        )}
                      </div>
                      <p className="text-xs text-slate-400 mt-0.5">
                        基于 DXGI 适配器枚举与 OBS 30.2.3 原生探测，自动选择零 3D 竞争硬件编码器
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void handleRefreshGpuDiagnostics()}
                    disabled={refreshingGpuDiagnostics || updatingGpuPreference}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors shrink-0 disabled:opacity-50"
                  >
                    <RefreshCw
                      className={`h-3.5 w-3.5 ${refreshingGpuDiagnostics ? 'animate-spin' : ''}`}
                    />
                    <span>{refreshingGpuDiagnostics ? '检测中...' : '刷新检测'}</span>
                  </button>
                </div>

                {gpuDiagnostics ? (
                  <div className="space-y-3">
                    <div className="rounded-lg border border-white/8 bg-[#14171F]/70 p-3 space-y-2">
                      <div className="text-[11px] font-medium text-slate-400">
                        检测到的 DXGI 显卡
                      </div>
                      {gpuDiagnostics.adapters.length > 0 ? (
                        <div className="space-y-1.5">
                          {gpuDiagnostics.adapters.map((adapter) => {
                            const vramText = formatVramLabel(adapter.dedicated_vram_mb);
                            return (
                              <div
                                key={`${adapter.index}-${adapter.luid_hex}-${adapter.name}`}
                                className="flex flex-wrap items-center justify-between gap-2 text-xs"
                              >
                                <div className="flex items-center gap-2 min-w-0">
                                  <span
                                    className={`rounded px-1.5 py-0.5 text-[10px] font-medium shrink-0 ${
                                      adapter.is_discrete
                                        ? 'bg-emerald-500/15 text-emerald-300 border border-emerald-500/25'
                                        : 'bg-white/8 text-slate-300 border border-white/10'
                                    }`}
                                  >
                                    {adapter.is_discrete ? '独显' : '核显'}
                                  </span>
                                  <span className="text-slate-100 font-medium truncate">
                                    {adapter.name}
                                  </span>
                                </div>
                                {vramText && (
                                  <span className="text-[11px] font-mono tabular-nums text-slate-400 shrink-0">
                                    {vramText}
                                  </span>
                                )}
                              </div>
                            );
                          })}
                        </div>
                      ) : (
                        <p className="text-xs text-slate-500">未检测到 DXGI 硬件适配器</p>
                      )}
                    </div>

                    <div className="grid grid-cols-1 md:grid-cols-2 gap-2.5">
                      <div className="rounded-lg border border-white/8 bg-[#14171F]/70 px-3 py-2.5 space-y-1">
                        <div className="text-[11px] text-slate-400">当前 OBS 30.2.3 编码器</div>
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-xs font-medium text-slate-100">
                            {getEncoderFriendlyLabel(gpuDiagnostics.selected_encoder_id)}
                          </span>
                          <code className="rounded bg-[#0F1116] border border-white/10 px-1.5 py-0.5 text-[11px] font-mono text-[#F5A623]">
                            {gpuDiagnostics.selected_encoder_id}
                          </code>
                        </div>
                      </div>

                      <div className="rounded-lg border border-white/8 bg-[#14171F]/70 px-3 py-2.5 space-y-1">
                        <div className="text-[11px] text-slate-400">OBS 实际渲染显卡 (D3D11)</div>
                        <div className="text-xs font-medium text-slate-100 truncate">
                          {gpuDiagnostics.obs_actual_d3d11_adapter ||
                            (gpuDiagnostics.is_managed_portable_obs
                              ? '待托管便携 OBS 连接后读取'
                              : '外置 OBS / 未检测')}
                        </div>
                        {gpuDiagnostics.is_hybrid_laptop && (
                          <div className="text-[11px] text-slate-400">
                            系统偏好：{getGpuPreferenceLabel(gpuDiagnostics.obs_gpu_preference)}
                          </div>
                        )}
                      </div>
                    </div>

                    {gpuDiagnostics.warning_message && (
                      <div
                        role="status"
                        data-testid="settings-gpu-warning"
                        className="flex items-start gap-2 rounded-lg border border-[#F5A623]/35 bg-[#F5A623]/10 px-3 py-2.5 text-xs text-amber-200 leading-relaxed"
                      >
                        <AlertTriangle className="h-4 w-4 text-[#F5A623] shrink-0 mt-0.5" />
                        <span>{gpuDiagnostics.warning_message}</span>
                      </div>
                    )}

                    {gpuDiagnostics.restart_pending && (
                      <div
                        data-testid="settings-gpu-restart-pending"
                        className="flex items-center gap-2 rounded-lg border border-sky-500/30 bg-sky-500/10 px-3 py-2 text-xs text-sky-200"
                      >
                        <Loader2 className="h-3.5 w-3.5 animate-spin text-sky-400 shrink-0" />
                        <span>
                          正在等待便携 OBS 重启并重新检测 D3D11 渲染显卡，生效后将自动刷新
                        </span>
                      </div>
                    )}

                    {gpuDiagnostics.is_hybrid_laptop &&
                      gpuDiagnostics.is_managed_portable_obs && (
                        <div className="rounded-lg border border-white/8 bg-[#14171F]/70 p-3 space-y-2.5">
                          <div className="flex flex-wrap items-center gap-2">
                            <button
                              type="button"
                              disabled={updatingGpuPreference}
                              onClick={() => void handleSetObsGpuPreference('high_performance')}
                              className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] hover:bg-[#f6b13c] px-3.5 py-1.5 text-xs font-semibold text-[#0F1116] shadow-sm transition-colors disabled:opacity-50"
                            >
                              {updatingGpuPreference && (
                                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                              )}
                              <span>锁定便携 OBS 使用高性能独显</span>
                            </button>
                            <button
                              type="button"
                              disabled={updatingGpuPreference}
                              onClick={() => void handleSetObsGpuPreference('remove')}
                              className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-red-500/40 hover:text-red-300 transition-colors disabled:opacity-50"
                            >
                              <span>移除显卡偏好</span>
                            </button>
                          </div>
                          <p className="text-[11px] text-slate-400 leading-relaxed">
                            {
                              '仅写入当前用户 HKCU\\...\\UserGpuPreferences 指向当前 obs64.exe 路径，网吧/U 盘换机可随时一键移除，不会静默写入'
                            }
                          </p>
                        </div>
                      )}
                  </div>
                ) : (
                  <div className="rounded-lg border border-white/8 bg-[#14171F]/70 px-3.5 py-3 text-xs text-slate-400">
                    尚未获取到显卡与编码器探测信息，可点击右上角「刷新检测」重新探测。
                  </div>
                )}
              </section>

              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <Volume2 className="h-4 w-4 text-[#F5A623]" />
                    <div>
                      <h3 className="text-sm font-semibold text-white">音频设备与多音轨</h3>
                      <p className="text-xs text-slate-400 mt-0.5">
                        独立指定虚拟声卡与麦克风，录制多音轨便于导出时按需剔除麦声或开黑语音
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void handleRefreshAudioDevices()}
                    disabled={refreshingAudioDevices}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors shrink-0 disabled:opacity-50"
                  >
                    <RefreshCw
                      className={`h-3.5 w-3.5 ${refreshingAudioDevices ? 'animate-spin' : ''}`}
                    />
                    <span>{refreshingAudioDevices ? '刷新中...' : '刷新设备'}</span>
                  </button>
                </div>

                <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                  <div className="space-y-1.5">
                    <label
                      htmlFor="cfg-desktop-audio-device"
                      className="block text-xs font-medium text-slate-300"
                    >
                      电脑音频设备
                    </label>
                    <select
                      id="cfg-desktop-audio-device"
                      value={activeDraft.desktop_audio_device_id || 'default'}
                      onChange={(e) =>
                        updateDraft((prev) => ({
                          ...prev,
                          desktop_audio_device_id: e.target.value,
                        }))
                      }
                      className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none"
                    >
                      {desktopAudioOptions.map((dev) => (
                        <option key={dev.id} value={dev.id}>
                          {dev.name}
                        </option>
                      ))}
                    </select>
                  </div>

                  <div className="space-y-1.5">
                    <label
                      htmlFor="cfg-mic-audio-device"
                      className="block text-xs font-medium text-slate-300"
                    >
                      麦克风设备
                    </label>
                    <select
                      id="cfg-mic-audio-device"
                      value={activeDraft.mic_audio_device_id || 'default'}
                      onChange={(e) =>
                        updateDraft((prev) => ({
                          ...prev,
                          mic_audio_device_id: e.target.value,
                        }))
                      }
                      className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none"
                    >
                      {micAudioOptions.map((dev) => (
                        <option key={dev.id} value={dev.id}>
                          {dev.name}
                        </option>
                      ))}
                    </select>
                  </div>
                </div>

                {!obsConnected && (
                  <p className="text-[11px] text-slate-500">
                    当前 OBS 未连接，连接 OBS 后将自动枚举本机物理/虚拟声卡并支持即时切换生效
                  </p>
                )}

                <ToggleRow
                  id="cfg-record-mic"
                  label="录制麦克风"
                  description="同时写入 Track 1 全混音、Track 2 纯电脑音频与 Track 3 纯麦克风，导出时可随时选择剔除麦克风"
                  checked={activeDraft.record_mic}
                  onChange={(checked) =>
                    updateDraft((prev) => ({ ...prev, record_mic: checked }))
                  }
                />

                <ToggleRow
                  id="cfg-capture-pubg-audio-track"
                  label="录制纯 PUBG 游戏音轨 (Track 4)"
                  description="仅建议 Win11 24H2+ 开启，可彻底剔除 KOOK/YY 开黑语音"
                  checked={activeDraft.capture_pubg_audio_track}
                  onChange={(checked) =>
                    updateDraft((prev) => ({
                      ...prev,
                      capture_pubg_audio_track: checked,
                    }))
                  }
                />

                <div className="space-y-1.5">
                  <label
                    htmlFor="cfg-default-export-audio-mode"
                    className="block text-xs font-medium text-slate-300"
                  >
                    默认导出音轨模式
                  </label>
                  <select
                    id="cfg-default-export-audio-mode"
                    value={activeDraft.default_export_audio_mode}
                    onChange={(e) =>
                      updateDraft((prev) => ({
                        ...prev,
                        default_export_audio_mode: e.target.value as ExportAudioMode,
                      }))
                    }
                    className="w-full sm:w-72 rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none"
                  >
                    {EXPORT_AUDIO_MODES.map((opt) => (
                      <option key={opt.value} value={opt.value}>
                        {opt.label}
                      </option>
                    ))}
                  </select>
                  <p className="text-[11px] text-slate-500">
                    单局导出与合集导出默认遵循此模式，导出前仍可临时切换（老版本单音轨素材将自动回退全混音）
                  </p>
                </div>
              </section>

              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-3">
                <h3 className="text-sm font-semibold text-white">后台驻留与 PUBG 回放自检</h3>

                <ToggleRow
                  id="cfg-close-to-tray"
                  label="点击关闭按钮最小化到系统托盘"
                  description="开启后点击窗口右上角 × 将隐藏到托盘继续录屏、粗剪与上传；可在托盘右键菜单选择「退出」"
                  checked={activeDraft.close_to_tray}
                  onChange={(checked) =>
                    updateDraft((prev) => ({ ...prev, close_to_tray: checked }))
                  }
                />

                <div className="rounded-lg border border-white/8 bg-[#14171F]/70 p-3.5 space-y-3">
                  <div className="flex flex-wrap items-center justify-between gap-3">
                    <label
                      htmlFor="cfg-auto-enable-pubg-replay"
                      className="flex items-center justify-between gap-4 flex-1 min-w-[240px] cursor-pointer"
                    >
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-sm font-medium text-slate-100">
                            启动时自动检查并开启 PUBG 回放 (Demo) 录制
                          </span>
                          <span
                            data-testid="pubg-replay-status-badge"
                            className={`rounded-full border px-2 py-0.5 text-[11px] font-medium ${replayStatusMeta.className}`}
                          >
                            {replayStatusMeta.label}
                          </span>
                        </div>
                        <div className="text-xs text-slate-400 mt-0.5 leading-relaxed">
                          仅在游戏未运行时外科手术式修改 bUseClientReplay=True，完整保留原画质、键位与只读属性
                        </div>
                      </div>
                      <div className="relative inline-flex items-center shrink-0">
                        <input
                          id="cfg-auto-enable-pubg-replay"
                          type="checkbox"
                          checked={activeDraft.auto_enable_pubg_replay}
                          onChange={(e) =>
                            updateDraft((prev) => ({
                              ...prev,
                              auto_enable_pubg_replay: e.target.checked,
                            }))
                          }
                          className="peer sr-only"
                        />
                        <span className="h-5 w-9 rounded-full bg-white/15 transition-colors peer-checked:bg-[#F5A623] peer-focus-visible:ring-2 peer-focus-visible:ring-[#F5A623]/70" />
                        <span className="pointer-events-none absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform peer-checked:translate-x-4" />
                      </div>
                    </label>

                    <button
                      type="button"
                      onClick={() => void handleCheckReplay()}
                      disabled={checkingReplay}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors shrink-0 disabled:opacity-50"
                    >
                      <RefreshCw
                        className={`h-3.5 w-3.5 ${checkingReplay ? 'animate-spin' : ''}`}
                      />
                      <span>{checkingReplay ? '检查中...' : '立即检查/开启'}</span>
                    </button>
                  </div>

                  {pubgReplayCheck?.message && (
                    <p className="text-xs text-slate-400 leading-relaxed border-t border-white/6 pt-2">
                      {pubgReplayCheck.message}
                    </p>
                  )}
                </div>
              </section>

              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                <h3 className="text-sm font-semibold text-white flex items-center gap-2">
                  <Keyboard className="h-4 w-4 text-[#F5A623]" />
                  热键与保护参数
                </h3>

                <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                  <div className="space-y-1.5">
                    <label
                      htmlFor="cfg-manual-hotkey"
                      className="block text-xs font-medium text-slate-300"
                    >
                      手动标记热键
                    </label>
                    <input
                      id="cfg-manual-hotkey"
                      type="text"
                      value={activeDraft.manual_hotkey}
                      placeholder="F8"
                      onChange={(e) =>
                        updateDraft((prev) => ({ ...prev, manual_hotkey: e.target.value }))
                      }
                      className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm font-mono text-slate-100 focus:border-[#F5A623] focus:outline-none"
                    />
                    <p className="text-[11px] text-slate-500">
                      默认 F8，可在训练场、街机或任意喜剧时刻手动打点
                    </p>
                  </div>

                  <div className="space-y-1.5">
                    <label
                      htmlFor="cfg-max-segment-min"
                      className="block text-xs font-medium text-slate-300"
                    >
                      单段最长缓存保护 (分钟)
                    </label>
                    <input
                      id="cfg-max-segment-min"
                      type="number"
                      min={5}
                      max={240}
                      value={activeDraft.max_cache_segment_min}
                      onChange={(e) =>
                        updateDraft((prev) => ({
                          ...prev,
                          max_cache_segment_min: clampInt(
                            e.target.value,
                            5,
                            240,
                            prev.max_cache_segment_min,
                          ),
                        }))
                      }
                      className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm tabular-nums text-slate-100 focus:border-[#F5A623] focus:outline-none"
                    />
                    <p className="text-[11px] text-slate-500">
                      默认 45 分钟，防止长时间挂大厅或未开回放撑爆磁盘
                    </p>
                  </div>
                </div>

                <div className="space-y-1.5">
                  <label
                    htmlFor="cfg-nickname-override"
                    className="block text-xs font-medium text-slate-300"
                  >
                    玩家昵称兜底（可选）
                  </label>
                  <input
                    id="cfg-nickname-override"
                    type="text"
                    value={activeDraft.player_nickname_override ?? ''}
                    placeholder="留空自动从 PUBG 回放读取本人昵称"
                    onChange={(e) =>
                      updateDraft((prev) => ({
                        ...prev,
                        player_nickname_override:
                          e.target.value.trim() === '' ? null : e.target.value,
                      }))
                    }
                    className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none"
                  />
                  <p className="text-[11px] text-slate-500">
                    仅当游戏版本更新导致回放中 RecordUserNickName 为空时用于兜底匹配
                  </p>
                </div>
              </section>
            </>
          )}

          {/* Tab 4: 自定义水印 */}
          {activeTab === 'watermark' && (
            <div className="grid grid-cols-1 lg:grid-cols-[1fr_300px] gap-4 items-start">
              {/* Left: Watermark Controls */}
              <div className="space-y-4">
                <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                  <ToggleRow
                    id="cfg-watermark-enabled"
                    label="启用水印"
                    description="开启后将在预览播放器实时叠加，并在合成导出 MP4 时由 FFmpeg 烧录进视频"
                    checked={wm.enabled}
                    onChange={(checked) => updateWatermark({ enabled: checked })}
                  />

                  {/* Mode Switch */}
                  <div className="space-y-2">
                    <div className="text-xs font-medium text-slate-300">水印模式</div>
                    <div className="grid grid-cols-2 gap-2">
                      {(
                        [
                          { value: 'text' as WatermarkMode, label: '文字水印', icon: Type },
                          { value: 'image' as WatermarkMode, label: '图片水印', icon: ImageIcon },
                        ] as const
                      ).map((m) => {
                        const Icon = m.icon;
                        const active = wm.mode === m.value;
                        return (
                          <button
                            key={m.value}
                            type="button"
                            aria-pressed={active}
                            onClick={() => updateWatermark({ mode: m.value })}
                            className={`flex items-center justify-center gap-2 rounded-lg border py-2 text-sm font-medium transition-colors ${
                              active
                                ? 'border-[#F5A623] bg-[#F5A623]/15 text-[#F5A623]'
                                : 'border-white/10 bg-[#14171F] text-slate-300 hover:border-white/20'
                            }`}
                          >
                            <Icon className="h-4 w-4" />
                            <span>{m.label}</span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  {/* Mode-specific fields */}
                  {wm.mode === 'text' ? (
                    <div className="space-y-3 pt-1">
                      <div className="space-y-1">
                        <label
                          htmlFor="wm-text-input"
                          className="block text-xs font-medium text-slate-300"
                        >
                          水印文字
                        </label>
                        <input
                          id="wm-text-input"
                          type="text"
                          value={wm.text}
                          placeholder="例如：PUBGAutoRec / 下饭集锦"
                          onChange={(e) => updateWatermark({ text: e.target.value })}
                          className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none"
                        />
                      </div>

                      <div className="grid grid-cols-2 gap-3">
                        <div className="space-y-1">
                          <label
                            htmlFor="wm-font-size"
                            className="block text-xs font-medium text-slate-300"
                          >
                            字号
                          </label>
                          <input
                            id="wm-font-size"
                            type="number"
                            min={10}
                            max={120}
                            value={wm.font_size}
                            onChange={(e) =>
                              updateWatermark({
                                font_size: clampInt(e.target.value, 10, 120, wm.font_size),
                              })
                            }
                            className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm tabular-nums text-slate-100 focus:border-[#F5A623] focus:outline-none"
                          />
                        </div>

                        <div className="space-y-1">
                          <label
                            htmlFor="wm-color-hex"
                            className="block text-xs font-medium text-slate-300"
                          >
                            文字颜色
                          </label>
                          <div className="flex items-center gap-2">
                            <input
                              type="color"
                              aria-label="选择文字颜色"
                              value={normalizeHexColor(wm.color)}
                              onChange={(e) =>
                                updateWatermark({ color: e.target.value.toUpperCase() })
                              }
                              className="h-9 w-10 shrink-0 cursor-pointer rounded-md border border-white/10 bg-[#0F1116] p-1"
                            />
                            <input
                              id="wm-color-hex"
                              type="text"
                              value={wm.color}
                              placeholder="#FFFFFF"
                              onChange={(e) => updateWatermark({ color: e.target.value })}
                              className="flex-1 min-w-0 rounded-lg border border-white/10 bg-[#0F1116] px-2.5 py-2 text-sm font-mono text-slate-100 focus:border-[#F5A623] focus:outline-none"
                            />
                          </div>
                        </div>
                      </div>

                      <div className="space-y-1">
                        <label
                          htmlFor="wm-font-path"
                          className="block text-xs font-medium text-slate-300"
                        >
                          自定义字体路径（可选）
                        </label>
                        <input
                          id="wm-font-path"
                          type="text"
                          value={wm.font_path ?? ''}
                          placeholder="留空自动使用系统微软雅黑 / 黑体"
                          onChange={(e) =>
                            updateWatermark({
                              font_path: e.target.value.trim() === '' ? null : e.target.value,
                            })
                          }
                          className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm font-mono text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none"
                        />
                      </div>
                    </div>
                  ) : (
                    <div className="space-y-3 pt-1">
                      <div className="space-y-1">
                        <label
                          htmlFor="wm-image-path"
                          className="block text-xs font-medium text-slate-300"
                        >
                          水印图片路径
                        </label>
                        <div className="flex items-center gap-2">
                          <input
                            id="wm-image-path"
                            type="text"
                            value={wm.image_path ?? ''}
                            placeholder="支持 PNG / WebP / JPG 透明角标"
                            onChange={(e) => {
                              setPickedLocalImage(null);
                              updateWatermark({
                                image_path:
                                  e.target.value.trim() === '' ? null : e.target.value,
                              });
                            }}
                            className="flex-1 rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm font-mono text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none"
                          />
                          <button
                            type="button"
                            disabled={copyingImage}
                            onClick={handlePickWatermarkImage}
                            className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3 py-2 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors shrink-0 disabled:opacity-50"
                          >
                            <ImageIcon className="h-3.5 w-3.5" />
                            {copyingImage ? '复制中...' : '选择图片'}
                          </button>
                        </div>
                      </div>

                      <label
                        htmlFor="wm-copy-portable"
                        className="flex items-center gap-2 text-xs text-slate-300 cursor-pointer select-none"
                      >
                        <input
                          id="wm-copy-portable"
                          type="checkbox"
                          checked={copyToPortable}
                          onChange={(e) => setCopyToPortable(e.target.checked)}
                          className="h-3.5 w-3.5 rounded border-white/20 bg-[#0F1116] accent-[#F5A623]"
                        />
                        <span>复制到便携目录 ./assets/（推荐，换网吧机器不丢失）</span>
                      </label>

                      <div className="space-y-1.5">
                        <div className="flex items-center justify-between">
                          <label
                            htmlFor="wm-scale-slider"
                            className="text-xs font-medium text-slate-300"
                          >
                            宽度缩放 %
                          </label>
                          <span className="text-xs font-mono tabular-nums text-[#F5A623]">
                            {wm.scale_percent}%
                          </span>
                        </div>
                        <div className="flex items-center gap-3">
                          <input
                            id="wm-scale-slider"
                            type="range"
                            min={5}
                            max={40}
                            step={1}
                            value={wm.scale_percent}
                            onChange={(e) =>
                              updateWatermark({
                                scale_percent: clampInt(e.target.value, 5, 40, wm.scale_percent),
                              })
                            }
                            className="flex-1 accent-[#F5A623]"
                          />
                          <input
                            type="number"
                            min={5}
                            max={40}
                            aria-label="宽度缩放百分比数值"
                            value={wm.scale_percent}
                            onChange={(e) =>
                              updateWatermark({
                                scale_percent: clampInt(e.target.value, 5, 40, wm.scale_percent),
                              })
                            }
                            className="w-16 rounded-md border border-white/10 bg-[#0F1116] px-2 py-1 text-center text-xs tabular-nums text-slate-100 focus:border-[#F5A623] focus:outline-none"
                          />
                        </div>
                      </div>
                    </div>
                  )}
                </section>

                {/* Shared Position / Margins / Opacity */}
                <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-4">
                    <div className="space-y-2">
                      <div className="text-xs font-medium text-slate-300">水印位置</div>
                      <div className="grid grid-cols-2 gap-2">
                        {WATERMARK_POSITIONS.map((pos) => {
                          const selected = wm.position === pos.value;
                          return (
                            <button
                              key={pos.value}
                              type="button"
                              aria-pressed={selected}
                              onClick={() => updateWatermark({ position: pos.value })}
                              className={`rounded-lg border py-2 text-xs font-medium transition-colors ${
                                selected
                                  ? 'border-[#F5A623] bg-[#F5A623]/15 text-[#F5A623]'
                                  : 'border-white/10 bg-[#14171F] text-slate-300 hover:border-white/20'
                              }`}
                            >
                              {pos.label}
                            </button>
                          );
                        })}
                      </div>
                    </div>

                    <div className="space-y-2">
                      <div className="text-xs font-medium text-slate-300">边缘间距 (px)</div>
                      <div className="grid grid-cols-2 gap-2">
                        <div className="space-y-1">
                          <label
                            htmlFor="wm-margin-x"
                            className="block text-[11px] text-slate-400"
                          >
                            横向边距
                          </label>
                          <input
                            id="wm-margin-x"
                            type="number"
                            min={0}
                            max={400}
                            value={wm.margin_x}
                            onChange={(e) =>
                              updateWatermark({
                                margin_x: clampInt(e.target.value, 0, 400, wm.margin_x),
                              })
                            }
                            className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-2.5 py-1.5 text-sm tabular-nums text-slate-100 focus:border-[#F5A623] focus:outline-none"
                          />
                        </div>
                        <div className="space-y-1">
                          <label
                            htmlFor="wm-margin-y"
                            className="block text-[11px] text-slate-400"
                          >
                            纵向边距
                          </label>
                          <input
                            id="wm-margin-y"
                            type="number"
                            min={0}
                            max={400}
                            value={wm.margin_y}
                            onChange={(e) =>
                              updateWatermark({
                                margin_y: clampInt(e.target.value, 0, 400, wm.margin_y),
                              })
                            }
                            className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-2.5 py-1.5 text-sm tabular-nums text-slate-100 focus:border-[#F5A623] focus:outline-none"
                          />
                        </div>
                      </div>
                    </div>
                  </div>

                  <div className="space-y-1.5">
                    <div className="flex items-center justify-between">
                      <label
                        htmlFor="wm-opacity-slider"
                        className="text-xs font-medium text-slate-300"
                      >
                        透明度
                      </label>
                      <span className="text-xs font-mono tabular-nums text-[#F5A623]">
                        {opacityPercent}%
                      </span>
                    </div>
                    <input
                      id="wm-opacity-slider"
                      type="range"
                      min={0}
                      max={100}
                      step={1}
                      value={opacityPercent}
                      onChange={(e) => {
                        const pct = clampInt(e.target.value, 0, 100, opacityPercent);
                        updateWatermark({ opacity: Math.round(pct) / 100 });
                      }}
                      className="w-full accent-[#F5A623]"
                    />
                  </div>
                </section>
              </div>

              {/* Right: Live Mini 16:9 Preview Card */}
              <aside className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-3 lg:sticky lg:top-0">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-semibold text-white">16:9 实时预览</span>
                  <span
                    className={`rounded-full px-2 py-0.5 text-[10px] font-medium ${
                      wm.enabled
                        ? 'bg-[#22C55E]/15 text-[#22C55E]'
                        : 'bg-white/8 text-slate-400'
                    }`}
                  >
                    {wm.enabled ? '已开启' : '未启用'}
                  </span>
                </div>

                <div
                  data-testid="watermark-preview"
                  className="relative aspect-video w-full overflow-hidden rounded-lg border border-white/10 bg-gradient-to-br from-[#0B0E15] via-[#131823] to-[#090A0E]"
                >
                  {/* Subtle tactical HUD reference graphics */}
                  <div className="pointer-events-none absolute inset-0 opacity-20">
                    <div className="absolute top-2 inset-x-10 h-px bg-gradient-to-r from-transparent via-slate-400 to-transparent" />
                    <div className="absolute bottom-2.5 right-2.5 h-10 w-10 rounded border border-slate-500/40 bg-slate-800/30" />
                    <div className="absolute inset-0 flex items-center justify-center">
                      <div className="h-4 w-4 rounded-full border border-slate-500/40" />
                    </div>
                  </div>

                  {!wm.enabled ? (
                    <div className="absolute inset-0 flex items-center justify-center bg-black/35">
                      <span className="rounded-md bg-[#0F1116]/85 border border-white/10 px-2.5 py-1 text-[11px] text-slate-400">
                        水印未启用
                      </span>
                    </div>
                  ) : wm.mode === 'text' ? (
                    <div
                      className="pointer-events-none absolute max-w-[85%] truncate font-semibold select-none"
                      style={{
                        ...previewPositionStyle,
                        color: wm.color || '#FFFFFF',
                        opacity: wm.opacity,
                        fontSize: `${Math.max(10, Math.round(wm.font_size * 0.45))}px`,
                        textShadow: '0 1px 2px rgba(0, 0, 0, 0.75)',
                      }}
                    >
                      {wm.text || 'PUBGAutoRec'}
                    </div>
                  ) : previewImageUrl ? (
                    <img
                      src={previewImageUrl}
                      alt="水印预览"
                      className="pointer-events-none absolute object-contain select-none"
                      style={{
                        ...previewPositionStyle,
                        width: `${wm.scale_percent}%`,
                        opacity: wm.opacity,
                      }}
                    />
                  ) : (
                    <div
                      className="pointer-events-none absolute rounded border border-dashed border-[#F5A623]/60 bg-[#F5A623]/10 px-2 py-1 text-center text-[10px] text-[#F5A623]"
                      style={{
                        ...previewPositionStyle,
                        width: `${Math.max(22, wm.scale_percent)}%`,
                        opacity: Math.max(0.35, wm.opacity),
                      }}
                    >
                      图片水印
                    </div>
                  )}
                </div>

                <div className="text-[11px] text-slate-400 leading-relaxed space-y-1">
                  <div>
                    位置：
                    <span className="text-slate-200">
                      {WATERMARK_POSITIONS.find((p) => p.value === wm.position)?.label ?? '右下'}
                    </span>
                    {' · '}边距：
                    <span className="font-mono tabular-nums text-slate-200">
                      {wm.margin_x}×{wm.margin_y}px
                    </span>
                  </div>
                  <div>
                    不透明度：
                    <span className="font-mono tabular-nums text-slate-200">{opacityPercent}%</span>
                  </div>
                </div>
              </aside>
            </div>
          )}

          {/* Tab 5: 上传插件 */}
          {activeTab === 'plugins' && (
            <div className="space-y-4">
              {/* Top Action Bar */}
              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 flex flex-wrap items-center justify-between gap-3">
                <div className="min-w-0">
                  <h3 className="text-sm font-semibold text-white">外置上传插件</h3>
                  <p className="text-xs text-slate-400 mt-0.5 font-mono truncate">
                    插件目录：{paths?.plugins_dir ?? './plugins'}
                  </p>
                </div>
                <div className="flex items-center gap-2 shrink-0">
                  <button
                    type="button"
                    onClick={() => void handleRefreshPlugins()}
                    disabled={refreshingPlugins}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors disabled:opacity-50"
                  >
                    <RefreshCw
                      className={`h-3.5 w-3.5 ${refreshingPlugins ? 'animate-spin' : ''}`}
                    />
                    <span>{refreshingPlugins ? '刷新中...' : '刷新插件列表'}</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => void openFolder('plugins')}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors"
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    <span>打开 ./plugins/ 目录</span>
                  </button>
                </div>
              </section>

              {/* Invalid Manifest Warnings */}
              {pluginWarnings.length > 0 && (
                <section
                  role="status"
                  className="rounded-lg border border-[#F5A623]/30 bg-[#F5A623]/10 p-3.5 space-y-1.5"
                >
                  <div className="flex items-center gap-2 text-xs font-semibold text-[#F5A623]">
                    <AlertTriangle className="h-4 w-4 shrink-0" />
                    <span>发现 {pluginWarnings.length} 条插件清单告警</span>
                  </div>
                  <ul className="list-disc pl-5 space-y-1 text-xs text-amber-200/90">
                    {pluginWarnings.map((warning, idx) => (
                      <li key={`${idx}-${warning}`} className="break-all">
                        {warning}
                      </li>
                    ))}
                  </ul>
                </section>
              )}

              {/* Discovered Plugins or Empty State */}
              {plugins.length === 0 ? (
                <section className="rounded-lg bg-[#181B23] border border-white/8 p-6 text-center space-y-3">
                  <div className="mx-auto h-10 w-10 rounded-xl bg-[#F5A623]/12 border border-[#F5A623]/25 flex items-center justify-center text-[#F5A623]">
                    <Puzzle className="h-5 w-5" />
                  </div>
                  <div className="space-y-1.5 max-w-xl mx-auto">
                    <h4 className="text-sm font-semibold text-white">尚未检测到上传插件</h4>
                    <p className="text-xs text-slate-400 leading-relaxed">
                      PUBGAutoRec 本体保持零登录、纯离线。如需一键上传至 115 网盘、B 站、WebDAV /
                      OpenList 或使用抖音发布助手，请下载官方插件包{' '}
                      <code className="rounded bg-[#0F1116] px-1.5 py-0.5 font-mono text-[11px] text-[#F5A623]">
                        {`PUBGAutoRec-plugins-${displayVersion}-win-x64.zip`}
                      </code>{' '}
                      并解压合并至程序根目录{' '}
                      <code className="rounded bg-[#0F1116] px-1.5 py-0.5 font-mono text-[11px] text-slate-200">
                        ./plugins/
                      </code>{' '}
                      ，随后点击上方「刷新插件列表」。也可参考{' '}
                      <code className="rounded bg-[#0F1116] px-1.5 py-0.5 font-mono text-[11px] text-slate-200">
                        docs/PLUGIN_PROTOCOL.md
                      </code>{' '}
                      开发自定义插件。
                    </p>
                  </div>
                </section>
              ) : (
                <div className="space-y-3">
                  {plugins.map((plugin) => {
                    const category = getPluginCategoryMeta(plugin.category);
                    const auth = pluginAuth[plugin.id];
                    const isNoAuth = plugin.auth.mode === 'none';
                    const isLoggedIn = !isNoAuth && Boolean(auth?.logged_in);
                    const isExpanded = expandedPluginId === plugin.id;
                    const isLoggingIn = loggingInPluginId === plugin.id;
                    const isLoggingOut = loggingOutPluginId === plugin.id;
                    const activeQrForPlugin =
                      activeQr !== null && activeQr.plugin_id === plugin.id
                        ? activeQr
                        : null;
                    const qrPreviewForPlugin =
                      qrPreview !== null && qrPreview.pluginId === plugin.id
                        ? qrPreview
                        : null;
                    const showQrPanel =
                      isExpanded &&
                      (activeQrForPlugin !== null || qrPreviewForPlugin !== null);
                    const isQrAction =
                      plugin.auth.mode === 'qr' ||
                      (plugin.auth.mode === 'qr_or_cookie' &&
                        !hasFilledCookieField(plugin.auth.login_fields, loginValues));

                    return (
                      <article
                        key={plugin.id}
                        data-testid={`plugin-card-${plugin.id}`}
                        className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-3"
                      >
                        <div className="flex flex-wrap items-start justify-between gap-3">
                          <div className="min-w-0 flex-1 space-y-1">
                            <div className="flex flex-wrap items-center gap-2">
                              <h4 className="text-sm font-semibold text-white">{plugin.name}</h4>
                              <span className="rounded bg-white/6 px-1.5 py-0.5 text-[11px] font-mono text-slate-300">
                                v{plugin.version}
                              </span>
                              <span
                                className={`rounded-full border px-2 py-0.5 text-[11px] font-medium ${category.className}`}
                              >
                                {category.label}
                              </span>
                            </div>
                            <p className="text-xs text-slate-400 leading-relaxed">
                              {plugin.description}
                            </p>
                          </div>

                          <div className="flex flex-wrap items-center gap-2.5 shrink-0">
                            <div className="inline-flex items-center gap-1.5 rounded-full border border-white/8 bg-[#14171F] px-2.5 py-1 text-xs">
                              <span
                                className={`h-2 w-2 rounded-full ${
                                  isNoAuth || isLoggedIn ? 'bg-[#22C55E]' : 'bg-slate-500'
                                }`}
                              />
                              <span
                                className={
                                  isNoAuth || isLoggedIn ? 'text-slate-100' : 'text-slate-400'
                                }
                              >
                                {isNoAuth
                                  ? '免登录'
                                  : isLoggedIn
                                    ? auth?.account_name || '已绑定'
                                    : '未绑定'}
                              </span>
                            </div>

                            {!isNoAuth && (
                              <div className="flex items-center gap-1.5">
                                <button
                                  type="button"
                                  disabled={isLoggingOut}
                                  onClick={() => handleToggleLoginDrawer(plugin)}
                                  className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition-colors disabled:opacity-50 ${
                                    isExpanded
                                      ? 'border-[#F5A623] bg-[#F5A623]/15 text-[#F5A623]'
                                      : 'border-white/12 bg-[#14171F] text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623]'
                                  }`}
                                >
                                  <LogIn className="h-3.5 w-3.5" />
                                  <span>{isLoggedIn ? '重登' : '绑定账号'}</span>
                                </button>
                                {isLoggedIn && (
                                  <button
                                    type="button"
                                    disabled={isLoggingIn || isLoggingOut}
                                    onClick={() => void handleLogoutPlugin(plugin.id)}
                                    className="inline-flex items-center gap-1 rounded-lg border border-white/10 bg-[#14171F] px-2.5 py-1.5 text-xs font-medium text-slate-300 hover:border-red-500/40 hover:text-red-300 transition-colors disabled:opacity-50"
                                  >
                                    <LogOut className="h-3.5 w-3.5" />
                                    <span>{isLoggingOut ? '解绑中...' : '解绑'}</span>
                                  </button>
                                )}
                              </div>
                            )}
                          </div>
                        </div>

                        {/* Inline Login Drawer */}
                        {!isNoAuth && isExpanded && (
                          <div
                            data-testid={`plugin-login-drawer-${plugin.id}`}
                            className="rounded-lg border border-white/10 bg-[#14171F] p-3.5 space-y-3"
                          >
                            {plugin.auth.login_fields.length > 0 && (
                              <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
                                {plugin.auth.login_fields.map((field) => (
                                  <PluginLoginFieldInput
                                    key={field.key}
                                    pluginId={plugin.id}
                                    field={field}
                                    value={loginValues[field.key]}
                                    disabled={isLoggingIn}
                                    onChange={(nextVal) =>
                                      setLoginValues((prev) => ({
                                        ...prev,
                                        [field.key]: nextVal,
                                      }))
                                    }
                                  />
                                ))}
                              </div>
                            )}

                            {showQrPanel && (
                              <div className="flex flex-col sm:flex-row items-center gap-4 rounded-lg border border-white/8 bg-[#0F1116] p-3.5">
                                {qrPreviewForPlugin ? (
                                  <img
                                    src={qrPreviewForPlugin.dataUrl}
                                    alt="登录二维码"
                                    className="h-40 w-40 rounded-lg bg-white p-1.5 shrink-0"
                                  />
                                ) : (
                                  <div className="h-40 w-40 rounded-lg border border-white/10 bg-[#14171F] flex flex-col items-center justify-center gap-2 text-xs text-slate-400 shrink-0">
                                    <Loader2 className="h-5 w-5 animate-spin text-[#F5A623]" />
                                    <span>生成二维码...</span>
                                  </div>
                                )}
                                <div className="space-y-1.5 text-center sm:text-left">
                                  <div className="inline-flex items-center gap-1.5 text-xs font-medium text-[#F5A623]">
                                    <QrCode className="h-3.5 w-3.5" />
                                    <span>
                                      {activeQrForPlugin?.hint ||
                                        `请使用 ${plugin.name} 扫描二维码`}
                                    </span>
                                  </div>
                                  <p className="text-xs text-slate-300">
                                    {getQrStatusText(
                                      activeQrForPlugin?.status ?? null,
                                      activeQrForPlugin?.message ?? null,
                                    )}
                                  </p>
                                  {activeQrForPlugin?.expires_in_sec != null && (
                                    <p className="text-[11px] text-slate-500">
                                      有效期约 {activeQrForPlugin.expires_in_sec} 秒
                                    </p>
                                  )}
                                </div>
                              </div>
                            )}

                            {loginError && (
                              <div
                                role="alert"
                                className="flex items-center gap-1.5 text-xs text-red-400"
                              >
                                <AlertCircle className="h-3.5 w-3.5 shrink-0" />
                                <span>{loginError}</span>
                              </div>
                            )}

                            <div className="flex items-center justify-end gap-2 pt-1">
                              <button
                                type="button"
                                onClick={() => void handleCancelLoginDrawer(plugin.id)}
                                className="rounded-lg border border-white/10 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-slate-300 hover:text-white hover:border-white/20 transition-colors"
                              >
                                取消
                              </button>
                              <button
                                type="button"
                                disabled={isLoggingIn}
                                onClick={() => void handleSubmitPluginLogin(plugin)}
                                className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] hover:bg-[#f6b13c] px-3.5 py-1.5 text-xs font-semibold text-[#0F1116] transition-colors disabled:opacity-50"
                              >
                                {isLoggingIn ? (
                                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                                ) : isQrAction ? (
                                  <QrCode className="h-3.5 w-3.5" />
                                ) : (
                                  <LogIn className="h-3.5 w-3.5" />
                                )}
                                <span>
                                  {isLoggingIn
                                    ? isQrAction
                                      ? '等待扫码中...'
                                      : '绑定中...'
                                    : isQrAction
                                      ? '扫码绑定'
                                      : '确认绑定'}
                                </span>
                              </button>
                            </div>
                          </div>
                        )}
                      </article>
                    );
                  })}
                </div>
              )}

              {/* Prominent Netcafe Safety Section */}
              <section className="rounded-lg bg-[#181B23] border border-[#F5A623]/25 p-4 space-y-3">
                <div className="flex items-center gap-2">
                  <ShieldAlert className="h-4 w-4 text-[#F5A623] shrink-0" />
                  <h3 className="text-sm font-semibold text-white">网吧安全隔离（下机即焚）</h3>
                </div>
                <ToggleRow
                  id="cfg-ephemeral-auth-on-exit"
                  label="退出软件时自动清空所有插件登录凭证（下机即焚）"
                  description="网吧公用机推荐开启：开启后，插件登录凭证仅保存在系统临时目录，永不写入 U 盘或 ./plugins/ 目录，关闭软件时自动清空；服务器地址、目录等非敏感配置仍会保留。"
                  checked={activeDraft.plugins.ephemeral_auth_on_exit}
                  onChange={(checked) =>
                    updateDraft((prev) => ({
                      ...prev,
                      plugins: {
                        ...prev.plugins,
                        ephemeral_auth_on_exit: checked,
                      },
                    }))
                  }
                />
              </section>
            </div>
          )}

          {/* Tab 6: 关于 */}
          {activeTab === 'about' && (
            <div className="space-y-4">
              {/* App Header Card */}
              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 flex flex-wrap items-center justify-between gap-4">
                <div className="flex items-center gap-3.5 min-w-0">
                  <div className="h-12 w-12 rounded-xl bg-[#F5A623]/15 border border-[#F5A623]/35 flex items-center justify-center text-xl font-bold text-[#F5A623] shrink-0">
                    P
                  </div>
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <h3 className="text-base font-semibold text-white">PUBGAutoRec</h3>
                      <span className="rounded-md border border-[#F5A623]/30 bg-[#F5A623]/12 px-2 py-0.5 text-xs font-mono text-[#F5A623]">
                        {displayVersion} ({semver})
                      </span>
                    </div>
                    <p className="text-xs text-slate-400 mt-1">
                      Windows 便携式 PUBG 自动录屏、多音轨粗剪、精剪合集与外置上传工作台
                    </p>
                  </div>
                </div>

                <button
                  type="button"
                  onClick={() => void ipc.openExternalUrl(GITHUB_REPO_URL)}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3 py-2 text-xs font-mono text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors shrink-0"
                >
                  <ExternalLink className="h-3.5 w-3.5 shrink-0" />
                  <span>{GITHUB_REPO_URL}</span>
                </button>
              </section>

              {/* Update Source & Preferences */}
              <section className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-4">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div className="flex items-center gap-2">
                    <Globe className="h-4 w-4 text-[#F5A623]" />
                    <div>
                      <h3 className="text-sm font-semibold text-white">在线更新与加速镜像</h3>
                      <p className="text-xs text-slate-400 mt-0.5">
                        仅下载约 6–8 MB 独立主程序并严格校验 SHA-256，保留全部配置、插件与素材
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => void handleCheckForUpdates()}
                    disabled={isCheckingUpdates || updateDownloading || preparingUpdateDownload}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-[#F5A623]/45 bg-[#F5A623]/12 px-3.5 py-1.5 text-xs font-semibold text-[#F5A623] hover:bg-[#F5A623]/20 transition-colors shrink-0 disabled:opacity-50"
                  >
                    <RefreshCw
                      className={`h-3.5 w-3.5 ${isCheckingUpdates ? 'animate-spin' : ''}`}
                    />
                    <span>{isCheckingUpdates ? '检查中...' : '检查更新'}</span>
                  </button>
                </div>

                {/* Source Selector */}
                <div className="space-y-2">
                  <div className="text-xs font-medium text-slate-300">更新源</div>
                  <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                    {(
                      [
                        {
                          value: 'github' as UpdateSource,
                          title: 'GitHub 官方',
                          desc: '直连 GitHub Releases 拉取版本清单与独立主程序',
                        },
                        {
                          value: 'mirror' as UpdateSource,
                          title: '国内加速镜像',
                          desc: '通过 HTTPS 加速镜像代理拉取 latest.json 与新版本 .exe',
                        },
                      ] as const
                    ).map((opt) => {
                      const selected = updaterDraft.source === opt.value;
                      return (
                        <button
                          key={opt.value}
                          type="button"
                          aria-pressed={selected}
                          onClick={() => updateUpdater({ source: opt.value })}
                          className={`text-left rounded-lg border p-3 transition-colors ${
                            selected
                              ? 'border-[#F5A623] bg-[#F5A623]/10'
                              : 'border-white/8 bg-[#14171F]/70 hover:border-white/20'
                          }`}
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span
                              className={`text-sm font-medium ${
                                selected ? 'text-[#F5A623]' : 'text-slate-100'
                              }`}
                            >
                              {opt.title}
                            </span>
                            {selected && <Check className="h-4 w-4 text-[#F5A623] shrink-0" />}
                          </div>
                          <p className="text-xs text-slate-400 mt-1 leading-relaxed">{opt.desc}</p>
                        </button>
                      );
                    })}
                  </div>
                </div>

                {/* Mirror Preset & Custom HTTPS URL */}
                {updaterDraft.source === 'mirror' && (
                  <div className="grid grid-cols-1 md:grid-cols-2 gap-4 rounded-lg border border-white/8 bg-[#14171F]/70 p-3.5">
                    <div className="space-y-1.5">
                      <label
                        htmlFor="cfg-updater-mirror-preset"
                        className="block text-xs font-medium text-slate-300"
                      >
                        镜像预设
                      </label>
                      <select
                        id="cfg-updater-mirror-preset"
                        value={updaterDraft.mirror_preset}
                        onChange={(e) =>
                          updateUpdater({ mirror_preset: e.target.value as MirrorPreset })
                        }
                        className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm text-slate-100 focus:border-[#F5A623] focus:outline-none"
                      >
                        {MIRROR_PRESETS.map((preset) => (
                          <option key={preset.value} value={preset.value}>
                            {preset.label}
                          </option>
                        ))}
                      </select>
                    </div>

                    {updaterDraft.mirror_preset === 'custom' && (
                      <div className="space-y-1.5">
                        <label
                          htmlFor="cfg-updater-custom-mirror"
                          className="block text-xs font-medium text-slate-300"
                        >
                          自定义 HTTPS 镜像前缀
                        </label>
                        <input
                          id="cfg-updater-custom-mirror"
                          type="url"
                          value={updaterDraft.custom_mirror_url}
                          placeholder="https://mirror.example.com/"
                          onChange={(e) =>
                            updateUpdater({ custom_mirror_url: e.target.value })
                          }
                          className="w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-sm font-mono text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none"
                        />
                        {updaterDraft.custom_mirror_url.trim().length > 0 &&
                          validateCustomMirrorUrl(updaterDraft.custom_mirror_url) && (
                            <p className="text-[11px] text-amber-400">
                              {validateCustomMirrorUrl(updaterDraft.custom_mirror_url)}
                            </p>
                          )}
                      </div>
                    )}
                  </div>
                )}

                <ToggleRow
                  id="cfg-updater-auto-check"
                  label="启动时静默检查更新"
                  description="启动时后台静默检测新版本并在侧栏亮起红点；网吧离线或超时时静默忽略，绝不弹窗打扰"
                  checked={updaterDraft.auto_check_on_startup}
                  onChange={(checked) => updateUpdater({ auto_check_on_startup: checked })}
                />

                <ToggleRow
                  id="cfg-updater-include-prerelease"
                  label="接收测试版 (alpha/beta)"
                  description="开启后同时检测预发布测试版，关闭后仅检查稳定正式版"
                  checked={updaterDraft.include_prerelease}
                  onChange={(checked) => updateUpdater({ include_prerelease: checked })}
                />
              </section>

              {/* Update Result Card */}
              {hasUpdateAvailable && availableUpdate ? (
                <section
                  data-testid="about-update-card"
                  className="rounded-lg bg-[#181B23] border border-[#F5A623]/35 p-4 space-y-3.5"
                >
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="space-y-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="h-2.5 w-2.5 rounded-full bg-[#EF4444]" />
                        <h4 className="text-sm font-semibold text-white">
                          发现新版本{' '}
                          <span className="font-mono text-[#F5A623]">
                            {availableUpdate.latest_tag || availableUpdate.latest_version}
                          </span>
                          {availableUpdate.latest_tag &&
                            availableUpdate.latest_version &&
                            availableUpdate.latest_tag !== availableUpdate.latest_version && (
                              <span className="ml-1.5 text-xs font-mono text-slate-400">
                                ({availableUpdate.latest_version})
                              </span>
                            )}
                        </h4>
                        {availableUpdate.prerelease && (
                          <span className="rounded-full border border-[#F5A623]/30 bg-[#F5A623]/12 px-2 py-0.5 text-[10px] font-medium text-[#F5A623]">
                            测试版
                          </span>
                        )}
                      </div>
                      <div className="flex flex-wrap items-center gap-3 text-xs text-slate-400">
                        <span>发布时间：{formatPublishedAt(availableUpdate.published_at)}</span>
                        <span>安装包大小：{formatBytesMb(availableUpdate.size_bytes)}</span>
                        {availableUpdate.source_used && (
                          <span>来源：{availableUpdate.source_used}</span>
                        )}
                      </div>
                    </div>
                  </div>

                  {/* Changelog Notes */}
                  <div className="rounded-lg border border-white/8 bg-[#0F1116] p-3 max-h-44 overflow-y-auto">
                    <div className="text-[11px] font-medium text-slate-400 mb-1.5">更新说明</div>
                    <p className="text-xs text-slate-200 whitespace-pre-wrap leading-relaxed">
                      {availableUpdate.notes?.trim() || '暂无更新说明'}
                    </p>
                  </div>

                  {/* Live Download Progress */}
                  {(updateDownloading ||
                    (updateProgress &&
                      updateProgress.stage !== 'cancelled' &&
                      updateProgress.percent > 0)) && (
                    <div
                      data-testid="about-update-progress"
                      className="rounded-lg border border-[#F5A623]/25 bg-[#14171F] p-3 space-y-2"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
                        <span className="text-slate-200 font-medium">
                          {getUpdateStageLabel(updateProgress?.stage)}
                        </span>
                        <span className="font-mono tabular-nums text-[#F5A623]">
                          {Math.round(
                            Math.min(100, Math.max(0, updateProgress?.percent ?? 0)),
                          )}
                          %
                          {updateProgress && updateProgress.total_bytes > 0
                            ? ` (${formatBytesMb(updateProgress.downloaded_bytes)} / ${formatBytesMb(updateProgress.total_bytes)})`
                            : updateProgress && updateProgress.downloaded_bytes > 0
                              ? ` (${formatBytesMb(updateProgress.downloaded_bytes)})`
                              : ''}
                        </span>
                      </div>
                      <div className="h-2 w-full rounded-full bg-white/10 overflow-hidden">
                        <div
                          className="h-full rounded-full bg-[#F5A623] transition-all duration-150"
                          style={{
                            width: `${Math.min(100, Math.max(0, updateProgress?.percent ?? 0))}%`,
                          }}
                        />
                      </div>
                      {updateDownloading && (
                        <div className="flex justify-end">
                          <button
                            type="button"
                            onClick={() => void cancelUpdateDownload()}
                            className="rounded-lg border border-white/12 bg-[#181B23] px-3 py-1 text-xs font-medium text-slate-300 hover:border-red-500/40 hover:text-red-300 transition-colors"
                          >
                            取消下载
                          </button>
                        </div>
                      )}
                    </div>
                  )}

                  {/* Update Actions */}
                  <div className="flex flex-wrap items-center gap-2.5 pt-1">
                    {availableUpdate.can_auto_apply ? (
                      <button
                        type="button"
                        disabled={updateDownloading || preparingUpdateDownload}
                        onClick={() => void handleStartUpdateDownload()}
                        className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] hover:bg-[#f6b13c] px-4 py-2 text-xs font-semibold text-[#0F1116] shadow-sm transition-colors disabled:opacity-50"
                      >
                        {updateDownloading || preparingUpdateDownload ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <Download className="h-3.5 w-3.5" />
                        )}
                        <span>一键更新并重启</span>
                      </button>
                    ) : (
                      <span className="text-xs text-slate-400">
                        该版本暂不支持自动校验更新，请通过浏览器前往 Release 页手动下载
                      </span>
                    )}

                    <button
                      type="button"
                      disabled={!availableUpdate.release_url}
                      onClick={() => void ipc.openExternalUrl(availableUpdate.release_url)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3.5 py-2 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors disabled:opacity-50"
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                      <span>浏览器打开 Release 页</span>
                    </button>
                  </div>
                </section>
              ) : (
                availableUpdate !== null &&
                !availableUpdate.has_update && (
                  <section
                    data-testid="about-up-to-date"
                    className="rounded-lg bg-[#181B23] border border-[#22C55E]/25 px-4 py-3 flex items-center justify-between gap-3"
                  >
                    <div className="flex items-center gap-2 text-xs text-[#22C55E] font-medium">
                      <CheckCircle2 className="h-4 w-4 shrink-0" />
                      <span>当前已是最新版本（{displayVersion}）</span>
                    </div>
                    {availableUpdate?.source_used && (
                      <span className="text-[11px] text-slate-400">
                        来源：{availableUpdate.source_used}
                      </span>
                    )}
                  </section>
                )
              )}

              {/* Runtime Logs & Diagnostic ZIP Card */}
              <section
                data-testid="settings-diagnostic-card"
                className="rounded-lg bg-[#181B23] border border-white/8 p-4 space-y-3.5"
              >
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <FileArchive className="h-4 w-4 text-[#F5A623] shrink-0" />
                    <div>
                      <h3 className="text-sm font-semibold text-white">运行日志与诊断包</h3>
                      <p className="text-xs text-slate-400 mt-0.5">
                        一键打包脱敏运行日志、会话台账与 AI 排错指引，快速定位黑屏、掉帧或粗剪异常
                      </p>
                    </div>
                  </div>
                  {diagAnomalyCount > 0 && (
                    <span
                      data-testid="settings-diagnostic-anomaly-badge"
                      className="inline-flex items-center gap-1 rounded-full border border-[#F5A623]/35 bg-[#F5A623]/15 px-2.5 py-0.5 text-[11px] font-medium text-[#F5A623] shrink-0"
                    >
                      <AlertTriangle className="h-3 w-3 shrink-0" />
                      <span>检测到 {diagAnomalyCount} 项异常</span>
                    </span>
                  )}
                </div>

                {/* 1-line Session Summary */}
                <div className="rounded-lg border border-white/8 bg-[#14171F]/70 px-3.5 py-2.5 space-y-2">
                  <p className="text-xs text-slate-200 tabular-nums leading-relaxed">
                    {`本次会话：已录制 ${diagSegmentCount} 段（${formatMMSS(diagTotalRecordedSec)}）· 粗剪 ${diagRoughCutMatches} 局 / ${diagRoughCutClips} 片段 · 导出 ${diagExportCount} 次`}
                  </p>
                  {diagAnomalies.length > 0 && (
                    <ul className="space-y-1 border-t border-white/6 pt-2">
                      {diagAnomalies.map((item, idx) => (
                        <li
                          key={`${item.code}-${idx}`}
                          className="flex items-start gap-1.5 text-[11px] text-amber-200/90"
                        >
                          <span className="font-mono text-[#F5A623] shrink-0">[{item.code}]</span>
                          <span>{item.message}</span>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>

                {/* Include Portable OBS Logs Checkbox */}
                <label
                  htmlFor="diag-include-obs-logs"
                  className="flex flex-wrap items-center gap-2 text-xs text-slate-200 cursor-pointer select-none"
                >
                  <input
                    id="diag-include-obs-logs"
                    type="checkbox"
                    checked={includeObsLogs}
                    disabled={isExportingDiag}
                    onChange={(e) => setIncludeObsLogs(e.target.checked)}
                    className="h-3.5 w-3.5 rounded border-white/20 bg-[#0F1116] accent-[#F5A623] disabled:opacity-50"
                  />
                  <span>附带便携 OBS 日志（自动脱敏，推荐开启）</span>
                  {diagnosticSummary && !diagnosticSummary.obs_logs_available && (
                    <span className="text-[11px] text-slate-500">
                      （当前未检测到便携 OBS 日志）
                    </span>
                  )}
                </label>

                {/* Immediate Export Actions (independent of Save) */}
                <div className="flex flex-wrap items-center gap-2.5">
                  <button
                    type="button"
                    disabled={isExportingDiag}
                    onClick={() => void handleExportDiagnosticZipWithDialog()}
                    className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] hover:bg-[#f6b13c] px-3.5 py-2 text-xs font-semibold text-[#0F1116] shadow-sm transition-colors disabled:opacity-50"
                  >
                    {isExportingDiag ? (
                      <Loader2 className="h-3.5 w-3.5 animate-spin" />
                    ) : (
                      <FileArchive className="h-3.5 w-3.5" />
                    )}
                    <span>导出诊断包 (.zip)</span>
                  </button>

                  <button
                    type="button"
                    disabled={isExportingDiag}
                    onClick={() => void handleQuickExportDiagnosticZip()}
                    className="inline-flex items-center gap-1.5 rounded-lg border border-white/12 bg-[#14171F] px-3.5 py-2 text-xs font-medium text-slate-200 hover:border-[#F5A623]/50 hover:text-[#F5A623] transition-colors disabled:opacity-50"
                  >
                    <FolderOpen className="h-3.5 w-3.5" />
                    <span>快速导出到 logs 并打开</span>
                  </button>
                </div>

                {/* Verbatim Privacy Note (Spec §5.4E) */}
                <p className="text-[11px] text-slate-400 leading-relaxed">
                  诊断包内置 agent.md 指引与脱敏日志，可直接拖给 AI 或开发者定位问题（已自动抹除密码、Cookie 与系统用户名）
                </p>
              </section>
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="shrink-0 flex flex-wrap items-center justify-between gap-3 px-5 py-3.5 border-t border-white/8 bg-[#10131A]">
          <div className="flex items-center gap-3 min-w-0">
            <span className="rounded-md border border-white/8 bg-[#181B23] px-2.5 py-1 text-xs font-mono text-slate-400">
              PUBGAutoRec {displayVersion} ({semver})
            </span>
            {errorMsg && (
              <span
                role="alert"
                className="inline-flex items-center gap-1.5 text-xs text-red-400 truncate"
              >
                <AlertCircle className="h-3.5 w-3.5 shrink-0" />
                <span>{errorMsg}</span>
              </span>
            )}
          </div>

          <div className="flex items-center gap-2.5 ml-auto">
            <button
              type="button"
              onClick={onClose}
              disabled={saving}
              className="rounded-lg border border-white/10 bg-[#181B23] px-4 py-2 text-sm font-medium text-slate-300 hover:text-white hover:border-white/20 transition-colors disabled:opacity-50"
            >
              取消
            </button>
            <button
              type="button"
              onClick={handleSave}
              disabled={saving}
              className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] hover:bg-[#f6b13c] px-4 py-2 text-sm font-semibold text-[#0F1116] shadow-sm transition-colors disabled:opacity-50"
            >
              <Save className="h-4 w-4" />
              <span>{saving ? '保存中...' : '保存设置'}</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}

export default SettingsModal;
