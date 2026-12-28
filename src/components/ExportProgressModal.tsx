import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  Ban,
  CheckCircle2,
  FolderOpen,
  FolderSearch,
  Loader2,
  Upload,
  X,
} from 'lucide-react';
import { formatMatchClock } from '@/lib/timelineMath';
import { useAppStore } from '@/store/useAppStore';

function getFileNameFromPath(fullPath: string): string {
  if (!fullPath) return 'export.mp4';
  const normalized = fullPath.replace(/\\/g, '/');
  const idx = normalized.lastIndexOf('/');
  return idx >= 0 ? normalized.slice(idx + 1) : normalized;
}

export function ExportProgressModal() {
  const exportJob = useAppStore((s) => s.exportJob);
  const cancelExport = useAppStore((s) => s.cancelExport);
  const dismissExportModal = useAppStore((s) => s.dismissExportModal);
  const openFolder = useAppStore((s) => s.openFolder);
  const openUploadModal = useAppStore((s) => s.openUploadModal);

  const [cancelling, setCancelling] = useState(false);

  useEffect(() => {
    setCancelling(false);
  }, [exportJob?.job_id, exportJob?.status]);

  useEffect(() => {
    if (!exportJob || exportJob.status === 'running') return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        dismissExportModal();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [exportJob, dismissExportModal]);

  if (!exportJob) {
    return null;
  }

  const clampedPercent = Math.min(
    100,
    Math.max(0, Number.isFinite(exportJob.percent) ? exportJob.percent : 0)
  );
  const outTimeSec = Math.max(0, Number.isFinite(exportJob.out_time_sec) ? exportJob.out_time_sec : 0);
  const totalSec = Math.max(0, Number.isFinite(exportJob.total_sec) ? exportJob.total_sec : 0);
  const fileName = getFileNameFromPath(exportJob.output_path);

  const isRunning = exportJob.status === 'running';
  const isCompleted = exportJob.status === 'completed';
  const isCancelled = exportJob.status === 'cancelled';
  const isError = exportJob.status === 'error';

  const handleCancel = async () => {
    if (cancelling) return;
    setCancelling(true);
    try {
      await cancelExport();
    } catch {
      setCancelling(false);
    }
  };

  const handleOneClickUpload = () => {
    const outputPath = exportJob.output_path;
    dismissExportModal();
    void openUploadModal(outputPath);
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="export-progress-modal-title"
      data-testid="export-progress-modal"
    >
      <div className="w-full max-w-lg rounded-xl border border-white/10 bg-[#14171F] shadow-2xl overflow-hidden text-slate-100">
        {/* Header */}
        <div className="flex items-center justify-between border-b border-white/8 px-5 py-4">
          <div className="flex items-center gap-2.5 min-w-0">
            {isRunning && (
              <Loader2
                className="h-5 w-5 shrink-0 animate-spin text-[#F5A623]"
                aria-hidden="true"
              />
            )}
            {isCompleted && (
              <CheckCircle2
                className="h-5 w-5 shrink-0 text-[#22C55E]"
                aria-hidden="true"
              />
            )}
            {isCancelled && (
              <Ban className="h-5 w-5 shrink-0 text-slate-400" aria-hidden="true" />
            )}
            {isError && (
              <AlertTriangle
                className="h-5 w-5 shrink-0 text-[#EF4444]"
                aria-hidden="true"
              />
            )}
            <h2
              id="export-progress-modal-title"
              className="text-sm font-semibold tracking-wide text-slate-100 truncate"
            >
              {isRunning && '正在合成导出 MP4'}
              {isCompleted && '导出完成'}
              {isCancelled && '导出已取消'}
              {isError && '导出失败'}
            </h2>
          </div>

          {!isRunning && (
            <button
              type="button"
              onClick={dismissExportModal}
              aria-label="关闭弹窗"
              className="rounded-md p-1 text-slate-400 hover:bg-white/5 hover:text-slate-200 transition-colors cursor-pointer"
            >
              <X className="h-4 w-4" aria-hidden="true" />
            </button>
          )}
        </div>

        {/* Body */}
        <div className="px-5 py-4 space-y-4">
          {/* Output file info */}
          <div className="rounded-lg border border-white/8 bg-[#181B23] px-3.5 py-2.5 space-y-1">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11px] uppercase tracking-wider text-slate-400">
                输出文件
              </span>
              {exportJob.label && (
                <span className="rounded bg-[#F5A623]/15 px-1.5 py-0.5 text-[10px] font-medium text-[#F5A623]">
                  {exportJob.label}
                </span>
              )}
            </div>
            <p
              className="text-xs font-medium text-slate-100 truncate select-text"
              title={exportJob.output_path || fileName}
            >
              {fileName}
            </p>
            {isCompleted && exportJob.output_path && (
              <p className="text-[11px] font-mono text-slate-400 break-all select-text pt-0.5">
                {exportJob.output_path}
              </p>
            )}
          </div>

          {/* Running progress bar & tabular readout */}
          {isRunning && (
            <div className="space-y-2.5">
              <div className="flex items-baseline justify-between text-xs">
                <span className="text-slate-400 tabular-nums">
                  {formatMatchClock(outTimeSec)} / {formatMatchClock(totalSec)}
                  <span className="ml-2 text-[11px] text-slate-500">
                    ({outTimeSec.toFixed(1)}s / {totalSec.toFixed(1)}s)
                  </span>
                </span>
                <span className="font-semibold text-[#F5A623] tabular-nums">
                  {Math.round(clampedPercent)}%
                </span>
              </div>

              <div
                className="h-2.5 w-full overflow-hidden rounded-full bg-[#090A0E] border border-white/5"
                role="progressbar"
                aria-label="导出进度"
                aria-valuenow={Math.round(clampedPercent)}
                aria-valuemin={0}
                aria-valuemax={100}
              >
                <div
                  className="h-full rounded-full bg-gradient-to-r from-[#D98B14] via-[#F5A623] to-[#FFC154] transition-all duration-200 ease-out animate-pulse"
                  style={{ width: `${clampedPercent}%` }}
                />
              </div>

              <p className="text-[11px] text-slate-400">
                正在通过 FFmpeg 精确裁剪并合成视频，请勿关闭程序…
              </p>
            </div>
          )}

          {/* Completed state banner */}
          {isCompleted && (
            <div className="space-y-2">
              <div className="h-2 w-full overflow-hidden rounded-full bg-[#090A0E]">
                <div className="h-full w-full rounded-full bg-[#22C55E]" />
              </div>
              <p className="text-xs text-emerald-300/90">
                视频已成功合成并保存至导出目录，可直接定位文件、打开目录或一键上传。
              </p>
            </div>
          )}

          {/* Cancelled state message */}
          {isCancelled && (
            <div className="rounded-lg border border-white/8 bg-[#0F1116] px-3.5 py-3 text-xs text-slate-300">
              本次导出任务已取消，未完成的临时文件已自动清理。
            </div>
          )}

          {/* Error state message */}
          {isError && (
            <div
              className="rounded-lg border border-red-500/25 bg-red-500/10 px-3.5 py-3 text-xs text-red-200 break-words select-text"
              role="alert"
            >
              {exportJob.error || 'FFmpeg 合成过程中出现未知错误，请检查素材文件是否完整及磁盘空间是否充足。'}
            </div>
          )}
        </div>

        {/* Footer actions */}
        <div className="flex flex-wrap items-center justify-end gap-2 border-t border-white/8 bg-[#0F1116]/60 px-5 py-3.5">
          {isRunning && (
            <button
              type="button"
              disabled={cancelling}
              onClick={() => void handleCancel()}
              className="inline-flex items-center gap-1.5 rounded-lg border border-red-500/35 bg-red-500/10 px-3.5 py-1.5 text-xs font-medium text-red-300 hover:bg-red-500/20 disabled:opacity-50 transition-colors cursor-pointer"
            >
              <Ban className="h-3.5 w-3.5" aria-hidden="true" />
              {cancelling ? '正在取消...' : '取消导出'}
            </button>
          )}

          {isCompleted && (
            <>
              {exportJob.output_path && (
                <button
                  type="button"
                  onClick={() => void openFolder('reveal_file', exportJob.output_path)}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] transition-colors cursor-pointer"
                >
                  <FolderSearch className="h-3.5 w-3.5 text-[#F5A623]" aria-hidden="true" />
                  在文件夹中显示
                </button>
              )}
              <button
                type="button"
                onClick={() => void openFolder('exports')}
                className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] transition-colors cursor-pointer"
              >
                <FolderOpen className="h-3.5 w-3.5 text-emerald-400" aria-hidden="true" />
                打开导出文件夹
              </button>
              <button
                type="button"
                onClick={handleOneClickUpload}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] px-3.5 py-1.5 text-xs font-semibold text-[#0F1116] hover:bg-[#FFB63D] shadow-[0_0_16px_rgba(245,166,35,0.2)] transition-colors cursor-pointer"
              >
                <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                一键上传
              </button>
              <button
                type="button"
                onClick={dismissExportModal}
                className="inline-flex items-center gap-1.5 rounded-lg border border-white/15 bg-[#1E222D] px-3.5 py-1.5 text-xs font-medium text-slate-100 hover:border-white/25 hover:bg-[#262B38] transition-colors cursor-pointer"
              >
                完成
              </button>
            </>
          )}

          {(isCancelled || isError) && (
            <button
              type="button"
              onClick={dismissExportModal}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-4 py-1.5 text-xs font-medium text-slate-200 hover:bg-[#1E222D] transition-colors cursor-pointer"
            >
              关闭
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

export default ExportProgressModal;
