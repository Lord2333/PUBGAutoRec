import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import QRCode from 'qrcode';
import {
  AlertTriangle,
  Ban,
  CheckCircle2,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  FolderOpen,
  KeyRound,
  Loader2,
  LogOut,
  Plug,
  QrCode,
  RefreshCw,
  ShieldCheck,
  Trash2,
  Upload,
  UploadCloud,
  X,
} from 'lucide-react';
import { ipc, renderUploadTemplate } from '@/lib/ipc';
import { useAppStore } from '@/store/useAppStore';
import type {
  ExportMetaRecord,
  FieldSchema,
  PluginAuthResult,
  PluginCategory,
  PluginManifest,
  PluginQrEvent,
  UploadJobState,
  UploadRequest,
} from '@/types/ipc';

function getFileNameFromPath(fullPath: string): string {
  if (!fullPath) return 'export.mp4';
  const normalized = fullPath.replace(/\\/g, '/');
  const idx = normalized.lastIndexOf('/');
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

function getCategoryMeta(category: PluginCategory): {
  label: string;
  badgeClass: string;
} {
  switch (category) {
    case 'cloud_drive':
      return {
        label: '网盘',
        badgeClass: 'bg-sky-500/15 text-sky-300 border-sky-400/25',
      };
    case 'social':
      return {
        label: '视频平台',
        badgeClass: 'bg-[#F5A623]/15 text-[#F5A623] border-[#F5A623]/30',
      };
    case 'assistant':
    default:
      return {
        label: '发布助手',
        badgeClass: 'bg-emerald-500/15 text-emerald-300 border-emerald-400/25',
      };
  }
}

function getStageLabel(stage: string): string {
  switch (stage) {
    case 'hashing':
      return '计算秒传校验';
    case 'uploading':
      return '正在上传';
    case 'finalizing':
      return '提交稿件';
    case 'preparing':
      return '准备上传';
    default:
      return stage || '正在上传';
  }
}

function formatSpeedMbps(speedBps: number): string {
  if (!Number.isFinite(speedBps) || speedBps <= 0) {
    return '0.0 MB/s';
  }
  const mbps = speedBps / (1024 * 1024);
  if (mbps >= 10) {
    return `${mbps.toFixed(1)} MB/s`;
  }
  return `${mbps.toFixed(2)} MB/s`;
}

function formatBytesCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function getQrStatusMeta(
  status: string | null,
  message: string | null,
): { badge: string; detail: string; badgeClass: string } {
  switch (status) {
    case 'scanned':
      return {
        badge: '已扫码',
        detail: message || '已扫码，请在手机端确认登录',
        badgeClass: 'bg-sky-500/15 text-sky-300 border-sky-400/30',
      };
    case 'confirmed':
      return {
        badge: '已确认',
        detail: message || '登录已确认，正在保存凭证…',
        badgeClass: 'bg-[#22C55E]/15 text-[#4ADE80] border-[#22C55E]/35',
      };
    case 'expired':
      return {
        badge: '已过期',
        detail: message || '二维码已过期，请重新点击扫码绑定',
        badgeClass: 'bg-[#EF4444]/15 text-red-300 border-[#EF4444]/35',
      };
    case 'cancelled':
      return {
        badge: '已取消',
        detail: message || '已取消本次扫码',
        badgeClass: 'bg-white/8 text-slate-300 border-white/15',
      };
    case 'waiting':
    default:
      return {
        badge: '等待扫码',
        detail: message || '等待扫码，请使用对应 App 扫描上方二维码',
        badgeClass: 'bg-[#F5A623]/15 text-[#F5A623] border-[#F5A623]/30',
      };
  }
}

function getErrorCodeHint(errorCode: string | null): string | null {
  switch (errorCode) {
    case 'auth_required':
      return '登录凭证已失效，请重新绑定账号后再试';
    case 'rate_limited':
      return '触发平台限流限制，请稍等片刻后重试';
    case 'risk_control':
      return '触发平台风控校验，请尝试切换提交方式或稍后重试';
    case 'network':
      return '网络连接异常，请检查网络环境';
    case 'invalid_input':
      return '提交参数无效，请检查表单内容';
    case 'cancelled':
      return '上传任务已取消';
    default:
      return null;
  }
}

function getInitialFieldValue(
  field: FieldSchema,
  meta: ExportMetaRecord | null,
  fileName: string,
): unknown {
  if (field.default_template) {
    const rendered = renderUploadTemplate(field.default_template, meta, fileName);
    if (rendered.length > 0) {
      return rendered;
    }
  }
  if (field.default !== undefined && field.default !== null) {
    if (field.type === 'tags' && Array.isArray(field.default)) {
      return field.default.map((item) => String(item)).join(',');
    }
    if (field.type === 'checkbox') {
      return Boolean(field.default);
    }
    if (field.type === 'number') {
      const num = typeof field.default === 'number' ? field.default : Number(field.default);
      return Number.isFinite(num) ? num : '';
    }
    return String(field.default);
  }
  switch (field.type) {
    case 'checkbox':
      return false;
    case 'select':
      return field.options?.[0]?.value ?? '';
    case 'number':
      return '';
    default:
      return '';
  }
}

function parseTagsList(raw: unknown): string[] {
  if (Array.isArray(raw)) {
    return raw.map((item) => String(item).trim()).filter(Boolean);
  }
  return String(raw ?? '')
    .split(/[,，]/)
    .map((item) => item.trim())
    .filter(Boolean);
}

function serializeFieldValues(
  fields: FieldSchema[],
  values: Record<string, unknown>,
): Record<string, unknown> {
  const result: Record<string, unknown> = {};
  for (const field of fields) {
    const raw = values[field.key];
    switch (field.type) {
      case 'checkbox':
        result[field.key] = Boolean(raw);
        break;
      case 'number': {
        const trimmed = raw === null || raw === undefined ? '' : String(raw).trim();
        if (trimmed === '') {
          result[field.key] = null;
        } else {
          const parsed = Number(trimmed);
          result[field.key] = Number.isFinite(parsed) ? parsed : null;
        }
        break;
      }
      case 'password':
      case 'textarea':
        result[field.key] = raw === null || raw === undefined ? '' : String(raw);
        break;
      case 'tags':
        result[field.key] = parseTagsList(raw).join(',');
        break;
      default:
        result[field.key] = raw === null || raw === undefined ? '' : String(raw).trim();
        break;
    }
  }
  return result;
}

function validateRequiredFields(
  fields: FieldSchema[],
  values: Record<string, unknown>,
): string[] {
  const missing: string[] = [];
  for (const field of fields) {
    if (!field.required) continue;
    const raw = values[field.key];
    if (field.type === 'checkbox') {
      if (!raw) missing.push(field.label);
    } else if (field.type === 'number') {
      const trimmed = raw === null || raw === undefined ? '' : String(raw).trim();
      if (trimmed.length === 0 || !Number.isFinite(Number(trimmed))) {
        missing.push(field.label);
      }
    } else if (field.type === 'tags') {
      if (parseTagsList(raw).length === 0) {
        missing.push(field.label);
      }
    } else if (String(raw ?? '').trim().length === 0) {
      missing.push(field.label);
    }
  }
  return missing;
}

function hasCookieOverrideFilled(
  fields: FieldSchema[],
  values: Record<string, unknown>,
): boolean {
  for (const field of fields) {
    if (field.type === 'password' || field.key.toLowerCase().includes('cookie')) {
      const val = values[field.key];
      if (typeof val === 'string' && val.trim().length > 0) {
        return true;
      }
    }
  }
  return false;
}

function SchemaField({
  idPrefix,
  field,
  value,
  disabled,
  onChange,
}: {
  idPrefix: string;
  field: FieldSchema;
  value: unknown;
  disabled?: boolean;
  onChange: (nextValue: unknown) => void;
}) {
  const [showSecret, setShowSecret] = useState(false);
  const inputId = `${idPrefix}-${field.key}`;

  if (field.type === 'checkbox') {
    return (
      <label
        htmlFor={inputId}
        className="flex items-center justify-between gap-4 rounded-lg border border-white/8 bg-[#14171F]/70 px-3.5 py-2.5 cursor-pointer hover:border-white/15 transition-colors"
      >
        <div className="min-w-0">
          <span className="text-xs font-medium text-slate-200">
            {field.label}
            {field.required && <span className="ml-1 text-[#EF4444]">*</span>}
          </span>
        </div>
        <div className="relative inline-flex items-center shrink-0">
          <input
            id={inputId}
            type="checkbox"
            checked={Boolean(value)}
            disabled={disabled}
            onChange={(e) => onChange(e.target.checked)}
            className="peer sr-only"
          />
          <span className="h-5 w-9 rounded-full bg-white/15 transition-colors peer-checked:bg-[#F5A623] peer-focus-visible:ring-2 peer-focus-visible:ring-[#F5A623]/70 peer-disabled:opacity-50" />
          <span className="pointer-events-none absolute left-0.5 top-0.5 h-4 w-4 rounded-full bg-white shadow transition-transform peer-checked:translate-x-4" />
        </div>
      </label>
    );
  }

  const baseInputClass =
    'w-full rounded-lg border border-white/10 bg-[#0F1116] px-3 py-2 text-xs text-slate-100 placeholder:text-slate-500 focus:border-[#F5A623] focus:outline-none disabled:opacity-50 transition-colors';

  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <label htmlFor={inputId} className="text-xs font-medium text-slate-300">
          {field.label}
          {field.required && <span className="ml-1 text-[#EF4444]">*</span>}
        </label>
        {field.type === 'tags' && (
          <span className="text-[11px] text-slate-500">使用逗号分隔多个标签</span>
        )}
      </div>

      {field.type === 'text' && (
        <input
          id={inputId}
          type="text"
          value={value === null || value === undefined ? '' : String(value)}
          placeholder={field.placeholder ?? undefined}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className={baseInputClass}
        />
      )}

      {field.type === 'password' && (
        <div className="relative">
          <input
            id={inputId}
            type={showSecret ? 'text' : 'password'}
            value={value === null || value === undefined ? '' : String(value)}
            placeholder={field.placeholder ?? undefined}
            disabled={disabled}
            onChange={(e) => onChange(e.target.value)}
            className={`${baseInputClass} pr-9 font-mono`}
          />
          <button
            type="button"
            tabIndex={-1}
            onClick={() => setShowSecret((prev) => !prev)}
            aria-label={showSecret ? '隐藏内容' : '显示内容'}
            className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-1 text-slate-400 hover:text-slate-200 transition-colors cursor-pointer"
          >
            {showSecret ? (
              <EyeOff className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <Eye className="h-3.5 w-3.5" aria-hidden="true" />
            )}
          </button>
        </div>
      )}

      {field.type === 'textarea' && (
        <textarea
          id={inputId}
          rows={3}
          value={value === null || value === undefined ? '' : String(value)}
          placeholder={field.placeholder ?? undefined}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className={`${baseInputClass} resize-y min-h-[72px]`}
        />
      )}

      {field.type === 'select' && (
        <select
          id={inputId}
          value={value === null || value === undefined ? '' : String(value)}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className={baseInputClass}
        >
          {(field.options ?? []).map((opt) => (
            <option key={opt.value} value={opt.value} className="bg-[#14171F] text-slate-100">
              {opt.label}
            </option>
          ))}
        </select>
      )}

      {field.type === 'number' && (
        <input
          id={inputId}
          type="number"
          value={value === '' || value === null || value === undefined ? '' : String(value)}
          placeholder={field.placeholder ?? undefined}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          className={`${baseInputClass} tabular-nums`}
        />
      )}

      {field.type === 'tags' && (
        <div className="space-y-2">
          <input
            id={inputId}
            type="text"
            value={
              Array.isArray(value)
                ? value.map(String).join(',')
                : value === null || value === undefined
                  ? ''
                  : String(value)
            }
            placeholder={field.placeholder ?? '例如：PUBG,绝地求生,下饭操作'}
            disabled={disabled}
            onChange={(e) => onChange(e.target.value)}
            className={baseInputClass}
          />
          {parseTagsList(value).length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              {parseTagsList(value).map((tag, index) => (
                <span
                  key={`${tag}-${index}`}
                  className="inline-flex items-center gap-1 rounded-md border border-[#F5A623]/25 bg-[#F5A623]/10 px-2 py-0.5 text-[11px] font-medium text-[#F5A623]"
                >
                  <span>#{tag}</span>
                  {!disabled && (
                    <button
                      type="button"
                      aria-label={`移除标签 ${tag}`}
                      onClick={() => {
                        const next = parseTagsList(value).filter((_, i) => i !== index);
                        onChange(next.join(','));
                      }}
                      className="rounded hover:bg-[#F5A623]/20 p-0.5 text-[#F5A623]/80 hover:text-[#F5A623] transition-colors cursor-pointer"
                    >
                      <X className="h-2.5 w-2.5" aria-hidden="true" />
                    </button>
                  )}
                </span>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function UploadJobCard({
  job,
  pluginName,
  cancelling,
  onBackground,
  onCancel,
  onCopyUrl,
  onOpenUrl,
  onDismiss,
}: {
  job: UploadJobState;
  pluginName: string;
  cancelling: boolean;
  onBackground: () => void;
  onCancel: () => void;
  onCopyUrl: (url: string) => void;
  onOpenUrl: (url: string) => void;
  onDismiss: () => void;
}) {
  const clampedPercent = Math.min(
    100,
    Math.max(0, Number.isFinite(job.percent) ? job.percent : 0),
  );
  const isRunning = job.status === 'running';
  const isCompleted = job.status === 'completed';
  const isError = job.status === 'error';
  const isCancelled = job.status === 'cancelled';

  const borderClass = isRunning
    ? 'border-[#F5A623]/30'
    : isCompleted
      ? 'border-[#22C55E]/30'
      : isError
        ? 'border-[#EF4444]/35'
        : 'border-white/8';

  const errorHint = isError ? getErrorCodeHint(job.error_code) : null;

  return (
    <div
      data-testid={`upload-job-${job.job_id}`}
      className={`rounded-xl border bg-[#181B23] p-3.5 space-y-2.5 ${borderClass}`}
    >
      {/* Header row */}
      <div className="flex items-center justify-between gap-2.5">
        <div className="flex items-center gap-2 min-w-0 flex-1">
          {isRunning && (
            <Loader2 className="h-4 w-4 shrink-0 animate-spin text-[#F5A623]" aria-hidden="true" />
          )}
          {isCompleted && (
            <CheckCircle2 className="h-4 w-4 shrink-0 text-[#22C55E]" aria-hidden="true" />
          )}
          {isError && (
            <AlertTriangle className="h-4 w-4 shrink-0 text-[#EF4444]" aria-hidden="true" />
          )}
          {isCancelled && <Ban className="h-4 w-4 shrink-0 text-slate-400" aria-hidden="true" />}

          <span className="shrink-0 rounded bg-white/[0.06] border border-white/10 px-1.5 py-0.5 text-[10px] font-medium text-slate-200">
            {pluginName}
          </span>
          <span
            className="text-xs font-medium text-slate-100 truncate"
            title={job.file_path || job.file_name}
          >
            {job.file_name || getFileNameFromPath(job.file_path)}
          </span>
        </div>

        <div className="flex items-center gap-2 shrink-0 tabular-nums">
          {isRunning && (
            <>
              <span className="text-[11px] font-medium text-slate-300">
                {getStageLabel(job.stage)}
              </span>
              <span className="text-xs font-semibold text-[#F5A623]">
                {Math.round(clampedPercent)}%
              </span>
            </>
          )}
          {isCompleted && (
            <span className="text-[11px] font-medium text-[#22C55E]">上传完成</span>
          )}
          {isError && (
            <span className="text-[11px] font-medium text-[#EF4444]">上传失败</span>
          )}
          {isCancelled && (
            <span className="text-[11px] font-medium text-slate-400">已取消</span>
          )}
        </div>
      </div>

      {/* Running progress */}
      {isRunning && (
        <div className="space-y-2">
          <div
            className="h-2 w-full overflow-hidden rounded-full bg-[#090A0E] border border-white/5"
            role="progressbar"
            aria-label={`${pluginName} 上传进度`}
            aria-valuenow={Math.round(clampedPercent)}
            aria-valuemin={0}
            aria-valuemax={100}
          >
            <div
              className="h-full rounded-full bg-gradient-to-r from-[#D98B14] via-[#F5A623] to-[#FFC154] transition-all duration-200 ease-out"
              style={{ width: `${clampedPercent}%` }}
            />
          </div>

          <div className="flex items-center justify-between gap-2 text-[11px] text-slate-400 tabular-nums">
            <span className="truncate">
              {job.message ||
                (job.total_bytes > 0
                  ? `${formatBytesCompact(job.uploaded_bytes)} / ${formatBytesCompact(job.total_bytes)}`
                  : '正在处理上传请求…')}
            </span>
            <span className="shrink-0 font-mono text-slate-300">
              {formatSpeedMbps(job.speed_bps)}
            </span>
          </div>

          <div className="flex items-center justify-end gap-2 pt-0.5">
            <button
              type="button"
              onClick={onBackground}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/40 hover:text-[#F5A623] transition-colors cursor-pointer"
            >
              后台运行
            </button>
            <button
              type="button"
              disabled={cancelling}
              onClick={onCancel}
              className="inline-flex items-center gap-1.5 rounded-lg border border-[#EF4444]/35 bg-[#EF4444]/10 px-3 py-1.5 text-xs font-medium text-red-300 hover:bg-[#EF4444]/20 disabled:opacity-50 transition-colors cursor-pointer"
            >
              <Ban className="h-3.5 w-3.5" aria-hidden="true" />
              {cancelling ? '正在取消…' : '取消上传'}
            </button>
          </div>
        </div>
      )}

      {/* Completed */}
      {isCompleted && (
        <div className="space-y-2">
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-[#090A0E]">
            <div className="h-full w-full rounded-full bg-[#22C55E]" />
          </div>
          {job.message && (
            <p className="text-xs text-emerald-300/90 leading-relaxed">{job.message}</p>
          )}
          {job.url && (
            <div className="rounded-lg border border-white/8 bg-[#0F1116] px-3 py-2 text-[11px] font-mono text-slate-200 break-all select-text">
              {job.url}
            </div>
          )}
          <div className="flex flex-wrap items-center justify-end gap-2 pt-0.5">
            {job.url && (
              <>
                <button
                  type="button"
                  onClick={() => onCopyUrl(job.url!)}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-[#F5A623]/45 hover:text-[#F5A623] transition-colors cursor-pointer"
                >
                  <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                  复制链接
                </button>
                <button
                  type="button"
                  onClick={() => onOpenUrl(job.url!)}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623]/15 border border-[#F5A623]/35 px-3 py-1.5 text-xs font-medium text-[#F5A623] hover:bg-[#F5A623] hover:text-[#0F1116] transition-colors cursor-pointer"
                >
                  <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
                  打开链接
                </button>
              </>
            )}
            <button
              type="button"
              onClick={onDismiss}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-400 hover:text-slate-200 hover:border-white/20 transition-colors cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              清除记录
            </button>
          </div>
        </div>
      )}

      {/* Error or Cancelled */}
      {(isError || isCancelled) && (
        <div className="space-y-2">
          <div
            role={isError ? 'alert' : undefined}
            className={`rounded-lg px-3 py-2 text-xs break-words select-text ${
              isError
                ? 'border border-[#EF4444]/25 bg-[#EF4444]/10 text-red-200'
                : 'border border-white/8 bg-[#0F1116] text-slate-300'
            }`}
          >
            <p>{job.message || errorHint || (isCancelled ? '上传任务已取消' : '上传失败')}</p>
            {errorHint && job.message && job.message !== errorHint && (
              <p className="mt-1 text-[11px] text-red-300/80">{errorHint}</p>
            )}
          </div>
          <div className="flex items-center justify-end">
            <button
              type="button"
              onClick={onDismiss}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-3 py-1.5 text-xs font-medium text-slate-400 hover:text-slate-200 hover:border-white/20 transition-colors cursor-pointer"
            >
              <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
              清除记录
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

export function UploadModal() {
  const appDisplayVersion = useAppStore((s) => s.appDisplayVersion);
  const plugins = useAppStore((s) => s.plugins);
  const pluginWarnings = useAppStore((s) => s.pluginWarnings);
  const pluginAuth = useAppStore((s) => s.pluginAuth);
  const uploadJobs = useAppStore((s) => s.uploadJobs);
  const uploadModalOpen = useAppStore((s) => s.uploadModalOpen);
  const uploadTargetPath = useAppStore((s) => s.uploadTargetPath);
  const uploadTargetMeta = useAppStore((s) => s.uploadTargetMeta);
  const activeQr = useAppStore((s) => s.activeQr);
  const config = useAppStore((s) => s.config);
  const paths = useAppStore((s) => s.paths);

  const refreshPlugins = useAppStore((s) => s.refreshPlugins);
  const checkPluginAuth = useAppStore((s) => s.checkPluginAuth);
  const loginPlugin = useAppStore((s) => s.loginPlugin);
  const cancelPluginLogin = useAppStore((s) => s.cancelPluginLogin);
  const logoutPlugin = useAppStore((s) => s.logoutPlugin);
  const closeUploadModal = useAppStore((s) => s.closeUploadModal);
  const markUploadsRead = useAppStore((s) => s.markUploadsRead);
  const startUpload = useAppStore((s) => s.startUpload);
  const cancelUpload = useAppStore((s) => s.cancelUpload);
  const dismissUploadJob = useAppStore((s) => s.dismissUploadJob);
  const openFolder = useAppStore((s) => s.openFolder);
  const pushToast = useAppStore((s) => s.pushToast);

  const [selectedPluginId, setSelectedPluginId] = useState<string | null>(null);
  const [loginValues, setLoginValues] = useState<Record<string, unknown>>({});
  const [uploadValues, setUploadValues] = useState<Record<string, unknown>>({});
  const [loginError, setLoginError] = useState<string | null>(null);
  const [uploadError, setUploadError] = useState<string | null>(null);
  const [loggingInPluginId, setLoggingInPluginId] = useState<string | null>(null);
  const [loggingOut, setLoggingOut] = useState(false);
  const [submittingUpload, setSubmittingUpload] = useState(false);
  const [refreshingPlugins, setRefreshingPlugins] = useState(false);
  const [checkingAuthId, setCheckingAuthId] = useState<string | null>(null);
  const [cancellingJobs, setCancellingJobs] = useState<Record<string, boolean>>({});
  const [qrDataUrl, setQrDataUrl] = useState<string | null>(null);
  const [qrError, setQrError] = useState<string | null>(null);

  const checkedAuthIdsRef = useRef<Set<string>>(new Set());
  const dirtyUploadKeysRef = useRef<Set<string>>(new Set());
  const lastUploadContextKeyRef = useRef<string>('');
  const lastQrPluginIdRef = useRef<string | null>(null);
  const loggingInPluginIdRef = useRef<string | null>(null);
  const loginAttemptIdRef = useRef<number>(0);
  const cancelPluginLoginRef = useRef(cancelPluginLogin);
  cancelPluginLoginRef.current = cancelPluginLogin;

  const abortInFlightLogin = useCallback((pluginIdOverride?: string | null) => {
    const inflightId = pluginIdOverride ?? loggingInPluginIdRef.current;
    if (!inflightId) return;
    loginAttemptIdRef.current += 1;
    loggingInPluginIdRef.current = null;
    setLoggingInPluginId(null);
    void Promise.resolve(cancelPluginLoginRef.current(inflightId)).catch(() => {
      // Ignore cancellation errors during modal close, switch, or unmount
    });
  }, []);

  const defaultPluginId = useMemo(() => {
    if (plugins.length === 0) return null;
    const preferred = config?.plugins?.last_plugin_id ?? null;
    if (preferred && plugins.some((p) => p.id === preferred)) {
      return preferred;
    }
    return plugins[0].id;
  }, [plugins, config?.plugins?.last_plugin_id]);

  // Mark uploads read when modal opens, and cancel in-flight login + reset refs when closed
  useEffect(() => {
    if (uploadModalOpen) {
      markUploadsRead();
    } else {
      abortInFlightLogin();
      checkedAuthIdsRef.current.clear();
      dirtyUploadKeysRef.current.clear();
      lastUploadContextKeyRef.current = '';
      setSelectedPluginId(null);
      setLoginError(null);
      setUploadError(null);
      setLoggingOut(false);
      setSubmittingUpload(false);
    }
  }, [uploadModalOpen, markUploadsRead, abortInFlightLogin]);

  // Ensure any in-flight login subprocess is cancelled on unmount
  useEffect(() => {
    return () => {
      abortInFlightLogin();
    };
  }, [abortInFlightLogin]);

  // Escape key closes modal without cancelling background uploads
  useEffect(() => {
    if (!uploadModalOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        closeUploadModal();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [uploadModalOpen, closeUploadModal]);

  // Synchronize selectedPluginId when modal opens or plugin list changes
  useEffect(() => {
    if (!uploadModalOpen) return;
    setSelectedPluginId((prev) => {
      if (prev && plugins.some((p) => p.id === prev)) {
        return prev;
      }
      return defaultPluginId;
    });
  }, [uploadModalOpen, plugins, defaultPluginId]);

  const selectedPlugin: PluginManifest | null = useMemo(() => {
    if (plugins.length === 0) return null;
    if (selectedPluginId) {
      const found = plugins.find((p) => p.id === selectedPluginId);
      if (found) return found;
    }
    if (defaultPluginId) {
      const found = plugins.find((p) => p.id === defaultPluginId);
      if (found) return found;
    }
    return plugins[0] ?? null;
  }, [plugins, selectedPluginId, defaultPluginId]);

  const selectedAuth: PluginAuthResult | undefined = selectedPlugin
    ? pluginAuth[selectedPlugin.id]
    : undefined;

  const targetFileName = useMemo(
    () => (uploadTargetPath ? getFileNameFromPath(uploadTargetPath) : ''),
    [uploadTargetPath],
  );

  // Trigger auth status check when selecting a plugin whose auth status is not yet known
  useEffect(() => {
    if (!uploadModalOpen || !selectedPlugin) return;
    if (selectedPlugin.auth.mode === 'none') return;
    if (pluginAuth[selectedPlugin.id] !== undefined) return;
    if (checkedAuthIdsRef.current.has(selectedPlugin.id)) return;

    checkedAuthIdsRef.current.add(selectedPlugin.id);
    const targetId = selectedPlugin.id;
    let active = true;
    setCheckingAuthId(targetId);

    Promise.resolve(checkPluginAuth(targetId))
      .catch(() => {
        // Store handles error toast / auth state
      })
      .finally(() => {
        if (active) {
          setCheckingAuthId((current) => (current === targetId ? null : current));
        }
      });

    return () => {
      active = false;
    };
  }, [uploadModalOpen, selectedPlugin, pluginAuth, checkPluginAuth]);

  // Initialize login fields whenever modal opens or selected plugin changes
  useEffect(() => {
    if (!uploadModalOpen || !selectedPlugin) return;
    const next: Record<string, unknown> = {};
    for (const field of selectedPlugin.auth.login_fields) {
      next[field.key] = getInitialFieldValue(field, null, '');
    }
    setLoginValues(next);
    setLoginError(null);
  }, [uploadModalOpen, selectedPlugin?.id]);

  // Initialize / hydrate upload fields from default_template + uploadTargetMeta
  useEffect(() => {
    if (!uploadModalOpen || !selectedPlugin || !uploadTargetPath) return;

    const contextKey = `${selectedPlugin.id}::${uploadTargetPath}`;
    if (lastUploadContextKeyRef.current !== contextKey) {
      lastUploadContextKeyRef.current = contextKey;
      dirtyUploadKeysRef.current.clear();
      const next: Record<string, unknown> = {};
      for (const field of selectedPlugin.upload_fields) {
        next[field.key] = getInitialFieldValue(field, uploadTargetMeta, targetFileName);
      }
      setUploadValues(next);
      setUploadError(null);
      return;
    }

    // Async metadata arrival: refresh only untouched template-driven fields
    setUploadValues((prev) => {
      let changed = false;
      const updated = { ...prev };
      for (const field of selectedPlugin.upload_fields) {
        if (!field.default_template) continue;
        if (dirtyUploadKeysRef.current.has(field.key)) continue;
        const hydrated = getInitialFieldValue(field, uploadTargetMeta, targetFileName);
        if (updated[field.key] !== hydrated) {
          updated[field.key] = hydrated;
          changed = true;
        }
      }
      return changed ? updated : prev;
    });
  }, [uploadModalOpen, selectedPlugin, uploadTargetPath, uploadTargetMeta, targetFileName]);

  // Render QR code Data URL when activeQr matches selected plugin
  const activeQrForSelected: PluginQrEvent | null =
    selectedPlugin && activeQr && activeQr.plugin_id === selectedPlugin.id ? activeQr : null;

  useEffect(() => {
    if (!uploadModalOpen || !activeQrForSelected) {
      setQrDataUrl(null);
      setQrError(null);
      lastQrPluginIdRef.current = null;
      return;
    }

    const content = activeQrForSelected.qr_content;
    if (!content) {
      if (lastQrPluginIdRef.current !== activeQrForSelected.plugin_id) {
        setQrDataUrl(null);
      }
      return;
    }

    let cancelled = false;
    lastQrPluginIdRef.current = activeQrForSelected.plugin_id;
    setQrDataUrl(null);
    setQrError(null);

    QRCode.toDataURL(content, { width: 220, margin: 2 })
      .then((url) => {
        if (!cancelled) {
          setQrDataUrl(url);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setQrDataUrl(null);
          setQrError(err instanceof Error ? err.message : '生成二维码失败');
        }
      });

    return () => {
      cancelled = true;
    };
  }, [uploadModalOpen, activeQrForSelected?.plugin_id, activeQrForSelected?.qr_content]);

  const pluginNameById = useMemo(() => {
    const map = new Map<string, string>();
    for (const plugin of plugins) {
      map.set(plugin.id, plugin.name);
    }
    return map;
  }, [plugins]);

  const uploadJobsList = useMemo(
    () => Object.values(uploadJobs).sort((a, b) => b.started_at_ms - a.started_at_ms),
    [uploadJobs],
  );

  const runningJobsCount = useMemo(
    () => uploadJobsList.filter((job) => job.status === 'running').length,
    [uploadJobsList],
  );

  if (!uploadModalOpen) {
    return null;
  }

  const handleRefreshPlugins = async () => {
    if (refreshingPlugins) return;
    setRefreshingPlugins(true);
    try {
      await refreshPlugins();
    } finally {
      setRefreshingPlugins(false);
    }
  };

  const handleLoginSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!selectedPlugin) return;

    const pluginId = selectedPlugin.id;
    const qrTerminalForSelected = Boolean(
      activeQrForSelected &&
        (activeQrForSelected.status === 'expired' || activeQrForSelected.status === 'cancelled'),
    );
    if (loggingInPluginIdRef.current === pluginId && !qrTerminalForSelected) {
      return;
    }

    const missing = validateRequiredFields(selectedPlugin.auth.login_fields, loginValues);
    if (missing.length > 0) {
      setLoginError(`请填写必填项：${missing.join('、')}`);
      return;
    }

    if (loggingInPluginIdRef.current) {
      abortInFlightLogin(loggingInPluginIdRef.current);
    }

    const attemptId = loginAttemptIdRef.current + 1;
    loginAttemptIdRef.current = attemptId;
    loggingInPluginIdRef.current = pluginId;
    setLoggingInPluginId(pluginId);
    setLoginError(null);

    try {
      const payload = serializeFieldValues(selectedPlugin.auth.login_fields, loginValues);
      await loginPlugin(pluginId, payload);
    } catch (err) {
      if (loginAttemptIdRef.current === attemptId) {
        setLoginError(err instanceof Error ? err.message : '登录绑定失败，请重试');
      }
    } finally {
      if (loginAttemptIdRef.current === attemptId) {
        loggingInPluginIdRef.current = null;
        setLoggingInPluginId(null);
      }
    }
  };

  const handleCancelQr = async (pluginId: string) => {
    if (loggingInPluginIdRef.current === pluginId) {
      loginAttemptIdRef.current += 1;
      loggingInPluginIdRef.current = null;
      setLoggingInPluginId(null);
    }
    setLoginError(null);
    await cancelPluginLogin(pluginId);
  };

  const handleLogout = async (pluginId: string) => {
    if (loggingOut) return;
    setLoggingOut(true);
    setLoginError(null);
    try {
      await logoutPlugin(pluginId);
    } catch (err) {
      setLoginError(err instanceof Error ? err.message : '解绑账号失败');
    } finally {
      setLoggingOut(false);
    }
  };

  const handleUploadSubmit = async (event: FormEvent) => {
    event.preventDefault();
    if (!selectedPlugin || !uploadTargetPath || submittingUpload) return;

    const missing = validateRequiredFields(selectedPlugin.upload_fields, uploadValues);
    if (missing.length > 0) {
      setUploadError(`请填写必填项：${missing.join('、')}`);
      return;
    }

    setUploadError(null);
    setSubmittingUpload(true);
    try {
      const req: UploadRequest = {
        plugin_id: selectedPlugin.id,
        file_path: uploadTargetPath,
        fields: serializeFieldValues(selectedPlugin.upload_fields, uploadValues),
      };
      await startUpload(req);
    } catch (err) {
      setUploadError(err instanceof Error ? err.message : '启动上传任务失败');
    } finally {
      setSubmittingUpload(false);
    }
  };

  const handleCancelUpload = async (jobId: string) => {
    if (cancellingJobs[jobId]) return;
    setCancellingJobs((prev) => ({ ...prev, [jobId]: true }));
    try {
      await cancelUpload(jobId);
    } finally {
      setCancellingJobs((prev) => {
        const next = { ...prev };
        delete next[jobId];
        return next;
      });
    }
  };

  const handleCopyUrl = async (url: string) => {
    try {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
        await navigator.clipboard.writeText(url);
      } else {
        const textarea = document.createElement('textarea');
        textarea.value = url;
        textarea.style.position = 'fixed';
        textarea.style.opacity = '0';
        document.body.appendChild(textarea);
        textarea.select();
        document.execCommand('copy');
        document.body.removeChild(textarea);
      }
      pushToast('success', '链接已复制到剪贴板');
    } catch {
      pushToast('error', '复制链接失败，请手动复制');
    }
  };

  const handleOpenUrl = async (url: string) => {
    try {
      await ipc.openExternalUrl(url);
    } catch (err) {
      pushToast('error', err instanceof Error ? err.message : '打开外部链接失败');
    }
  };

  const isSelectedLoggedIn = Boolean(
    selectedPlugin &&
      (selectedPlugin.auth.mode === 'none' || selectedAuth?.logged_in === true),
  );

  const loginButtonLabel = (() => {
    if (!selectedPlugin) return '绑定账号';
    if (selectedPlugin.auth.mode === 'form') return '绑定账号';
    if (selectedPlugin.auth.mode === 'qr') return '扫码绑定';
    return hasCookieOverrideFilled(selectedPlugin.auth.login_fields, loginValues)
      ? '绑定账号'
      : '扫码绑定';
  })();

  const selectedPluginHasRunningJob = Boolean(
    selectedPlugin &&
      uploadJobsList.some(
        (job) => job.plugin_id === selectedPlugin.id && job.status === 'running',
      ),
  );

  const qrStatusMeta = activeQrForSelected
    ? getQrStatusMeta(activeQrForSelected.status, activeQrForSelected.message)
    : null;

  const isQrFlowActive = Boolean(
    activeQrForSelected &&
      activeQrForSelected.status !== 'expired' &&
      activeQrForSelected.status !== 'cancelled',
  );

  const isSelectedLoggingIn = Boolean(
    selectedPlugin && loggingInPluginId === selectedPlugin.id,
  );

  const isLoginBusyForSelected = Boolean(
    isSelectedLoggingIn && (!activeQrForSelected || isQrFlowActive),
  );

  const showCancelQrButton = Boolean(
    selectedPlugin &&
      (activeQrForSelected ||
        (isSelectedLoggingIn && selectedPlugin.auth.mode !== 'form')),
  );

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget) {
          closeUploadModal();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="upload-modal-title"
        data-testid="upload-modal"
        className="w-full max-w-2xl max-h-[88vh] flex flex-col rounded-xl border border-white/10 bg-[#14171F] shadow-2xl overflow-hidden text-slate-100"
      >
        {/* Header */}
        <div className="flex items-center justify-between gap-3 px-5 py-3.5 border-b border-white/8 bg-[#10131A]">
          <div className="flex items-center gap-3 min-w-0">
            <div className="h-8 w-8 rounded-lg bg-[#F5A623]/15 border border-[#F5A623]/30 flex items-center justify-center text-[#F5A623] shrink-0">
              <UploadCloud className="h-4 w-4" aria-hidden="true" />
            </div>
            <div className="min-w-0">
              <h2
                id="upload-modal-title"
                className="text-sm font-semibold text-white leading-tight truncate"
              >
                {uploadTargetPath ? '上传成片' : '后台上传任务'}
              </h2>
              <p className="text-[11px] text-slate-400 mt-0.5 truncate">
                {uploadTargetPath
                  ? targetFileName
                  : runningJobsCount > 0
                    ? `${runningJobsCount} 个任务正在后台上传，关闭窗口不会中断`
                    : '查看最近上传记录或结果链接'}
              </p>
            </div>
          </div>

          <div className="flex items-center gap-1.5 shrink-0">
            {plugins.length > 0 && (
              <button
                type="button"
                onClick={() => void handleRefreshPlugins()}
                disabled={refreshingPlugins}
                aria-label="刷新已安装插件"
                title="刷新已安装插件"
                className="h-8 w-8 rounded-lg flex items-center justify-center text-slate-400 hover:text-[#F5A623] hover:bg-white/6 transition-colors disabled:opacity-50 cursor-pointer"
              >
                <RefreshCw
                  className={`h-3.5 w-3.5 ${refreshingPlugins ? 'animate-spin text-[#F5A623]' : ''}`}
                  aria-hidden="true"
                />
              </button>
            )}
            <button
              type="button"
              onClick={closeUploadModal}
              aria-label="关闭上传弹窗"
              className="h-8 w-8 rounded-lg flex items-center justify-center text-slate-400 hover:text-white hover:bg-white/8 transition-colors cursor-pointer"
            >
              <X className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        </div>

        {/* Body */}
        <div className="flex-1 overflow-y-auto p-5 space-y-4">
          {/* Active / Recent Background Upload Jobs Strip */}
          {uploadJobsList.length > 0 && (
            <section aria-label="上传任务队列" className="space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-xs font-semibold uppercase tracking-wider text-slate-300">
                  上传任务
                </h3>
                <span className="rounded-full bg-[#181B23] border border-white/8 px-2 py-0.5 text-[11px] text-slate-400 tabular-nums">
                  {runningJobsCount > 0
                    ? `${runningJobsCount} 个进行中 · 共 ${uploadJobsList.length} 条`
                    : `共 ${uploadJobsList.length} 条`}
                </span>
              </div>

              <div className="space-y-2.5">
                {uploadJobsList.map((job) => (
                  <UploadJobCard
                    key={job.job_id}
                    job={job}
                    pluginName={pluginNameById.get(job.plugin_id) ?? job.plugin_id}
                    cancelling={Boolean(cancellingJobs[job.job_id])}
                    onBackground={closeUploadModal}
                    onCancel={() => void handleCancelUpload(job.job_id)}
                    onCopyUrl={(url) => void handleCopyUrl(url)}
                    onOpenUrl={(url) => void handleOpenUrl(url)}
                    onDismiss={() => dismissUploadJob(job.job_id)}
                  />
                ))}
              </div>
            </section>
          )}

          {/* Plugin discovery warnings */}
          {pluginWarnings.length > 0 && (
            <div
              role="status"
              className="rounded-lg border border-[#F5A623]/30 bg-[#F5A623]/10 px-3.5 py-2.5 text-xs text-amber-200 space-y-1"
            >
              <div className="flex items-center gap-1.5 font-medium text-[#F5A623]">
                <AlertTriangle className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                <span>部分插件清单加载跳过</span>
              </div>
              <ul className="list-disc pl-4 space-y-0.5 text-[11px] text-amber-100/85">
                {pluginWarnings.map((warn, idx) => (
                  <li key={`${warn}-${idx}`}>{warn}</li>
                ))}
              </ul>
            </div>
          )}

          {/* Empty plugins guidance state */}
          {plugins.length === 0 && (
            <section
              data-testid="upload-empty-plugins"
              className="rounded-xl border border-dashed border-white/12 bg-[#181B23] p-6 text-center space-y-4"
            >
              <div className="mx-auto flex h-12 w-12 items-center justify-center rounded-2xl bg-[#14171F] border border-[#F5A623]/30 text-[#F5A623]">
                <Plug className="h-6 w-6" aria-hidden="true" />
              </div>

              <div className="space-y-1.5 max-w-lg mx-auto">
                <h3 className="text-sm font-semibold text-white">尚未检测到已安装的上传插件</h3>
                <p className="text-xs text-slate-400 leading-relaxed">
                  PUBGAutoRec 本体保持纯离线与零登录。请下载官方插件包{' '}
                  <code className="rounded bg-[#0F1116] px-1.5 py-0.5 font-mono text-[11px] text-[#F5A623]">
                    {`PUBGAutoRec-plugins-${appDisplayVersion || 'alpha0.4'}-win-x64.zip`}
                  </code>{' '}
                  （含 WebDAV / 115 网盘 / B 站 / 抖音助手）或将社区插件解压放入程序根目录{' '}
                  <code className="rounded bg-[#0F1116] px-1.5 py-0.5 font-mono text-[11px] text-slate-200">
                    ./plugins/
                  </code>{' '}
                  目录后刷新即可使用。
                </p>
                <p className="text-[11px] text-slate-500">
                  开发者可查阅{' '}
                  <code className="rounded bg-[#0F1116] px-1.5 py-0.5 font-mono text-[11px] text-slate-300">
                    docs/PLUGIN_PROTOCOL.md
                  </code>{' '}
                  按开放 JSONL 协议编写任意语言上传插件。
                </p>
              </div>

              {paths?.plugins_dir && (
                <div
                  className="mx-auto max-w-md rounded-lg bg-[#0F1116] border border-white/6 px-3 py-1.5 text-[11px] font-mono text-slate-400 truncate select-text"
                  title={paths.plugins_dir}
                >
                  {paths.plugins_dir}
                </div>
              )}

              <div className="flex flex-wrap items-center justify-center gap-2.5 pt-1">
                <button
                  type="button"
                  onClick={() => void openFolder('plugins')}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] px-4 py-2 text-xs font-semibold text-[#0F1116] hover:bg-[#FFB84D] transition-colors cursor-pointer"
                >
                  <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                  打开插件目录
                </button>
                <button
                  type="button"
                  onClick={() => void handleRefreshPlugins()}
                  disabled={refreshingPlugins}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-4 py-2 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] disabled:opacity-50 transition-colors cursor-pointer"
                >
                  <RefreshCw
                    className={`h-3.5 w-3.5 ${refreshingPlugins ? 'animate-spin text-[#F5A623]' : 'text-slate-400'}`}
                    aria-hidden="true"
                  />
                  刷新插件列表
                </button>
              </div>
            </section>
          )}

          {/* Target File + Plugin Selector + Auth / Dynamic Upload Form */}
          {uploadTargetPath && plugins.length > 0 && selectedPlugin && (
            <div className="space-y-4">
              {/* Target MP4 banner */}
              <div className="rounded-lg border border-white/8 bg-[#181B23] px-3.5 py-2.5 space-y-1.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-[11px] uppercase tracking-wider text-slate-400">
                    待上传成片
                  </span>
                  {uploadTargetMeta && (
                    <div className="flex flex-wrap items-center gap-1.5 tabular-nums">
                      {uploadTargetMeta.map_name && (
                        <span className="rounded bg-[#F5A623]/15 border border-[#F5A623]/25 px-1.5 py-0.5 text-[10px] font-medium text-[#F5A623]">
                          {uploadTargetMeta.map_name}
                        </span>
                      )}
                      {uploadTargetMeta.kills !== null && (
                        <span className="rounded bg-white/[0.06] border border-white/10 px-1.5 py-0.5 text-[10px] font-medium text-slate-200">
                          {uploadTargetMeta.kills} 击杀
                        </span>
                      )}
                      {uploadTargetMeta.rank !== null && (
                        <span className="rounded bg-emerald-500/15 border border-emerald-400/25 px-1.5 py-0.5 text-[10px] font-medium text-emerald-300">
                          #{uploadTargetMeta.rank}
                        </span>
                      )}
                    </div>
                  )}
                </div>
                <p
                  className="text-xs font-medium text-slate-100 truncate select-text"
                  title={uploadTargetPath}
                >
                  {targetFileName}
                </p>
                <p className="text-[11px] font-mono text-slate-500 truncate select-text">
                  {uploadTargetPath}
                </p>
              </div>

              {/* Plugin selector pills */}
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="text-xs font-medium text-slate-300">选择上传插件</span>
                  <span className="text-[11px] text-slate-500">
                    v{selectedPlugin.version} · {selectedPlugin.description}
                  </span>
                </div>
                <div
                  role="group"
                  aria-label="已安装插件列表"
                  className="flex flex-wrap items-center gap-2"
                >
                  {plugins.map((plugin) => {
                    const isSelected = plugin.id === selectedPlugin.id;
                    const authState = pluginAuth[plugin.id];
                    const ready = plugin.auth.mode === 'none' || authState?.logged_in === true;
                    const cat = getCategoryMeta(plugin.category);

                    return (
                      <button
                        key={plugin.id}
                        type="button"
                        aria-pressed={isSelected}
                        onClick={() => {
                          if (
                            loggingInPluginIdRef.current &&
                            loggingInPluginIdRef.current !== plugin.id
                          ) {
                            abortInFlightLogin(loggingInPluginIdRef.current);
                          }
                          setSelectedPluginId(plugin.id);
                          setLoginError(null);
                          setUploadError(null);
                        }}
                        className={`inline-flex items-center gap-2 rounded-lg border px-3 py-2 text-xs font-medium transition-colors cursor-pointer ${
                          isSelected
                            ? 'border-[#F5A623]/65 bg-[#F5A623]/12 text-white shadow-[0_0_16px_rgba(245,166,35,0.12)]'
                            : 'border-white/8 bg-[#181B23] text-slate-300 hover:border-white/18 hover:text-white'
                        }`}
                      >
                        <span
                          aria-label={ready ? '已就绪' : '未登录'}
                          className={`h-2 w-2 rounded-full shrink-0 ${
                            ready
                              ? 'bg-[#22C55E] shadow-[0_0_6px_rgba(34,197,94,0.7)]'
                              : 'bg-slate-500'
                          }`}
                        />
                        <span>{plugin.name}</span>
                        <span
                          className={`rounded border px-1.5 py-0.5 text-[10px] leading-none ${cat.badgeClass}`}
                        >
                          {cat.label}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Auth Section (when login required & not logged in) */}
              {!isSelectedLoggedIn ? (
                <section
                  aria-label="插件账号绑定"
                  className="rounded-xl border border-white/8 bg-[#181B23] p-4 space-y-4"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      {selectedPlugin.auth.mode === 'form' ? (
                        <KeyRound className="h-4 w-4 text-[#F5A623]" aria-hidden="true" />
                      ) : (
                        <QrCode className="h-4 w-4 text-[#F5A623]" aria-hidden="true" />
                      )}
                      <h3 className="text-sm font-semibold text-white">
                        绑定 {selectedPlugin.name} 账号
                      </h3>
                    </div>

                    {checkingAuthId === selectedPlugin.id ? (
                      <span className="inline-flex items-center gap-1.5 text-[11px] text-slate-400">
                        <Loader2 className="h-3 w-3 animate-spin text-[#F5A623]" aria-hidden="true" />
                        检测登录状态…
                      </span>
                    ) : (
                      <span className="rounded-full bg-white/[0.05] border border-white/10 px-2 py-0.5 text-[11px] text-slate-400">
                        未绑定
                      </span>
                    )}
                  </div>

                  <form onSubmit={(e) => void handleLoginSubmit(e)} className="space-y-3.5">
                    {selectedPlugin.auth.login_fields.length > 0 && (
                      <div className="space-y-3">
                        {selectedPlugin.auth.login_fields.map((field) => (
                          <SchemaField
                            key={field.key}
                            idPrefix={`upload-login-${selectedPlugin.id}`}
                            field={field}
                            value={loginValues[field.key]}
                            disabled={isLoginBusyForSelected}
                            onChange={(nextVal) => {
                              setLoginValues((prev) => ({ ...prev, [field.key]: nextVal }));
                              if (loginError) setLoginError(null);
                            }}
                          />
                        ))}
                      </div>
                    )}

                    {loginError && (
                      <div
                        role="alert"
                        className="rounded-lg border border-[#EF4444]/30 bg-[#EF4444]/10 px-3 py-2 text-xs text-red-200"
                      >
                        {loginError}
                      </div>
                    )}

                    {!loginError && selectedAuth && !selectedAuth.logged_in && selectedAuth.message && (
                      <p className="text-[11px] text-slate-400">{selectedAuth.message}</p>
                    )}

                    <div className="flex flex-wrap items-center gap-2.5">
                      <button
                        type="submit"
                        disabled={isLoginBusyForSelected}
                        className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] px-4 py-2 text-xs font-semibold text-[#0F1116] hover:bg-[#FFB84D] disabled:opacity-55 transition-colors cursor-pointer"
                      >
                        {isLoginBusyForSelected ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                        ) : selectedPlugin.auth.mode === 'form' ? (
                          <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
                        ) : (
                          <QrCode className="h-3.5 w-3.5" aria-hidden="true" />
                        )}
                        {loginButtonLabel}
                      </button>

                      {showCancelQrButton && (
                        <button
                          type="button"
                          onClick={() => void handleCancelQr(selectedPlugin.id)}
                          className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-3.5 py-2 text-xs font-medium text-slate-200 hover:border-[#EF4444]/40 hover:text-red-300 transition-colors cursor-pointer"
                        >
                          取消扫码
                        </button>
                      )}
                    </div>
                  </form>

                  {/* Live QR Panel */}
                  {activeQrForSelected && qrStatusMeta && (
                    <div
                      data-testid="upload-qr-panel"
                      className="rounded-xl border border-[#F5A623]/25 bg-[#0F1116] p-4 flex flex-col items-center text-center gap-3"
                    >
                      {qrDataUrl ? (
                        <img
                          alt="登录二维码"
                          src={qrDataUrl}
                          className="h-[220px] w-[220px] rounded-lg bg-white p-2 shadow-lg"
                        />
                      ) : qrError ? (
                        <div className="flex h-[220px] w-[220px] flex-col items-center justify-center rounded-lg border border-[#EF4444]/30 bg-[#14171F] p-4 text-xs text-red-300">
                          <AlertTriangle className="h-6 w-6 mb-2" aria-hidden="true" />
                          <span>{qrError}</span>
                        </div>
                      ) : (
                        <div className="flex h-[220px] w-[220px] flex-col items-center justify-center rounded-lg border border-white/8 bg-[#14171F] text-xs text-slate-400 gap-2">
                          <Loader2 className="h-6 w-6 animate-spin text-[#F5A623]" aria-hidden="true" />
                          <span>正在生成二维码…</span>
                        </div>
                      )}

                      {activeQrForSelected.hint && (
                        <p className="text-xs font-medium text-slate-100">
                          {activeQrForSelected.hint}
                        </p>
                      )}

                      <div className="flex flex-wrap items-center justify-center gap-2">
                        <span
                          className={`rounded-full border px-2.5 py-0.5 text-[11px] font-medium ${qrStatusMeta.badgeClass}`}
                        >
                          {qrStatusMeta.badge}
                        </span>
                        <span className="text-xs text-slate-300">{qrStatusMeta.detail}</span>
                      </div>

                      {activeQrForSelected.expires_in_sec !== null &&
                        activeQrForSelected.expires_in_sec > 0 && (
                          <p className="text-[11px] text-slate-500 tabular-nums">
                            二维码有效期约 {activeQrForSelected.expires_in_sec} 秒
                          </p>
                        )}
                    </div>
                  )}
                </section>
              ) : (
                /* Dynamic Upload Form (logged in or auth.mode === 'none') */
                <section
                  aria-label="上传参数表单"
                  className="rounded-xl border border-white/8 bg-[#181B23] p-4 space-y-4"
                >
                  {/* Bound Account Header */}
                  <div className="flex items-center justify-between gap-3 rounded-lg border border-white/8 bg-[#14171F]/80 px-3.5 py-2.5">
                    <div className="flex items-center gap-2 min-w-0">
                      <span className="h-2 w-2 rounded-full bg-[#22C55E] shadow-[0_0_6px_rgba(34,197,94,0.7)] shrink-0" />
                      {selectedPlugin.auth.mode === 'none' ? (
                        <span className="text-xs text-slate-200 truncate">
                          {selectedAuth?.account_name || '免登录本地助手 · 可直接使用'}
                        </span>
                      ) : (
                        <span className="text-xs text-slate-200 truncate">
                          已绑定账号：
                          <strong className="font-semibold text-white">
                            {selectedAuth?.account_name || '已登录'}
                          </strong>
                        </span>
                      )}
                    </div>

                    {selectedPlugin.auth.mode !== 'none' && (
                      <button
                        type="button"
                        disabled={loggingOut}
                        onClick={() => void handleLogout(selectedPlugin.id)}
                        className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-2.5 py-1 text-[11px] font-medium text-slate-300 hover:border-[#EF4444]/40 hover:text-red-300 disabled:opacity-50 transition-colors shrink-0 cursor-pointer"
                      >
                        <LogOut className="h-3 w-3" aria-hidden="true" />
                        切换/解绑
                      </button>
                    )}
                  </div>

                  {/* Dynamic Schema Form */}
                  <form onSubmit={(e) => void handleUploadSubmit(e)} className="space-y-3.5">
                    {selectedPlugin.upload_fields.map((field) => (
                      <SchemaField
                        key={field.key}
                        idPrefix={`upload-field-${selectedPlugin.id}`}
                        field={field}
                        value={uploadValues[field.key]}
                        disabled={submittingUpload}
                        onChange={(nextVal) => {
                          dirtyUploadKeysRef.current.add(field.key);
                          setUploadValues((prev) => ({ ...prev, [field.key]: nextVal }));
                          if (uploadError) setUploadError(null);
                        }}
                      />
                    ))}

                    {uploadError && (
                      <div
                        role="alert"
                        className="rounded-lg border border-[#EF4444]/30 bg-[#EF4444]/10 px-3 py-2 text-xs text-red-200"
                      >
                        {uploadError}
                      </div>
                    )}

                    {selectedPluginHasRunningJob && (
                      <p className="text-[11px] text-[#F5A623]/90">
                        该插件当前有任务正在上传，新提交的任务将在同插件队列中顺次执行。
                      </p>
                    )}

                    <div className="flex items-center justify-end gap-2 pt-1">
                      <button
                        type="submit"
                        disabled={submittingUpload}
                        className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] px-4 py-2 text-xs font-semibold text-[#0F1116] hover:bg-[#FFB84D] disabled:opacity-55 shadow-[0_0_16px_rgba(245,166,35,0.18)] transition-colors cursor-pointer"
                      >
                        {submittingUpload ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                        ) : (
                          <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                        )}
                        {submittingUpload ? '正在启动上传…' : '开始上传'}
                      </button>
                    </div>
                  </form>
                </section>
              )}
            </div>
          )}

          {/* Opened from TopBar with no target file and no jobs left */}
          {!uploadTargetPath && uploadJobsList.length === 0 && plugins.length > 0 && (
            <div className="rounded-xl border border-white/8 bg-[#181B23] p-6 text-center space-y-2">
              <p className="text-sm font-medium text-slate-200">当前没有正在进行的上传任务</p>
              <p className="text-xs text-slate-400">
                可在导出完成弹窗点击「一键上传」，或在「文件夹」页的已导出成片列表中点击「上传」发起新任务。
              </p>
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between gap-3 border-t border-white/8 bg-[#0F1116]/60 px-5 py-3">
          <div className="flex items-center gap-1.5 text-[11px] text-slate-400 min-w-0">
            {config?.plugins?.ephemeral_auth_on_exit ? (
              <>
                <ShieldCheck className="h-3.5 w-3.5 text-[#22C55E] shrink-0" aria-hidden="true" />
                <span className="text-emerald-300/90 truncate">
                  已开启下机即焚：登录凭证仅存系统临时目录，退出自动清空
                </span>
              </>
            ) : (
              <span className="truncate">上传任务将在后台持续运行，关闭此窗口不会中断上传</span>
            )}
          </div>
          <button
            type="button"
            onClick={closeUploadModal}
            className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3.5 py-1.5 text-xs font-medium text-slate-200 hover:bg-[#1E222D] transition-colors shrink-0 cursor-pointer"
          >
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}

export default UploadModal;
