import { useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  FolderOpen,
  Loader2,
  RotateCw,
  Scissors,
  X,
} from 'lucide-react';
import { useAppStore } from '@/store/useAppStore';
import type { RoughCutJobRecord, RoughCutPhase } from '@/types/ipc';

function getPhaseLabel(job: RoughCutJobRecord): string {
  switch (job.phase) {
    case 'queued':
      return '排队中';
    case 'waiting_file':
      return '等待原片落盘';
    case 'parsing':
      return '解析回放';
    case 'cutting':
      return `正在粗剪 ${job.completed_clips}/${job.total_clips} 段`;
    case 'completed':
      return `粗剪完成 (${job.completed_clips} 段)`;
    case 'failed':
      return '粗剪失败';
    default:
      return '粗剪处理中';
  }
}

function getPhaseStyle(phase: RoughCutPhase): {
  cardBorder: string;
  badgeClass: string;
} {
  switch (phase) {
    case 'cutting':
      return {
        cardBorder: 'border-[#F5A623]/35',
        badgeClass: 'bg-[#F5A623]/15 text-[#F5A623] border-[#F5A623]/35',
      };
    case 'waiting_file':
    case 'parsing':
      return {
        cardBorder: 'border-[#F5A623]/25',
        badgeClass: 'bg-[#F5A623]/10 text-[#F5A623] border-[#F5A623]/25',
      };
    case 'completed':
      return {
        cardBorder: 'border-[#10B981]/30',
        badgeClass: 'bg-[#10B981]/12 text-[#10B981] border-[#10B981]/30',
      };
    case 'failed':
      return {
        cardBorder: 'border-[#EF4444]/35',
        badgeClass: 'bg-[#EF4444]/12 text-red-300 border-[#EF4444]/30',
      };
    case 'queued':
    default:
      return {
        cardBorder: 'border-white/10',
        badgeClass: 'bg-white/[0.06] text-slate-300 border-white/10',
      };
  }
}

function getCuttingPercent(job: RoughCutJobRecord): number {
  if (!Number.isFinite(job.total_clips) || job.total_clips <= 0) {
    return 0;
  }
  const completed = Number.isFinite(job.completed_clips) ? Math.max(0, job.completed_clips) : 0;
  return Math.min(100, Math.max(0, Math.round((completed / job.total_clips) * 100)));
}

function PhaseIcon({ phase }: { phase: RoughCutPhase }) {
  switch (phase) {
    case 'queued':
      return <Clock className="h-3.5 w-3.5 shrink-0 text-slate-400" aria-hidden="true" />;
    case 'waiting_file':
    case 'parsing':
    case 'cutting':
      return (
        <Loader2
          className="h-3.5 w-3.5 shrink-0 animate-spin text-[#F5A623]"
          aria-hidden="true"
        />
      );
    case 'completed':
      return <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-[#10B981]" aria-hidden="true" />;
    case 'failed':
      return <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-[#EF4444]" aria-hidden="true" />;
    default:
      return <Scissors className="h-3.5 w-3.5 shrink-0 text-slate-400" aria-hidden="true" />;
  }
}

function isActivePhase(phase: RoughCutPhase): boolean {
  return (
    phase === 'queued' ||
    phase === 'waiting_file' ||
    phase === 'parsing' ||
    phase === 'cutting'
  );
}

export function RoughCutQueuePanel() {
  const roughCutJobs = useAppStore((s) => s.roughCutJobs);
  const retryRoughCut = useAppStore((s) => s.retryRoughCut);
  const dismissRoughCutJob = useAppStore((s) => s.dismissRoughCutJob);
  const openFolder = useAppStore((s) => s.openFolder);

  const [busyJobIds, setBusyJobIds] = useState<Record<string, 'retry' | 'dismiss'>>({});

  if (!roughCutJobs || roughCutJobs.length === 0) {
    return null;
  }

  const activeCount = roughCutJobs.filter((j) => isActivePhase(j.phase)).length;
  const failedCount = roughCutJobs.filter((j) => j.phase === 'failed').length;

  const handleRetry = async (jobId: string) => {
    if (busyJobIds[jobId]) return;
    setBusyJobIds((prev) => ({ ...prev, [jobId]: 'retry' }));
    try {
      await retryRoughCut(jobId);
    } finally {
      setBusyJobIds((prev) => {
        if (!(jobId in prev)) return prev;
        const next = { ...prev };
        delete next[jobId];
        return next;
      });
    }
  };

  const handleDismiss = async (jobId: string) => {
    if (busyJobIds[jobId]) return;
    setBusyJobIds((prev) => ({ ...prev, [jobId]: 'dismiss' }));
    try {
      await dismissRoughCutJob(jobId);
    } finally {
      setBusyJobIds((prev) => {
        if (!(jobId in prev)) return prev;
        const next = { ...prev };
        delete next[jobId];
        return next;
      });
    }
  };

  return (
    <section
      aria-label="粗剪进度与队列"
      data-testid="rough-cut-queue-panel"
      className="shrink-0 border-b border-white/[0.08] bg-[#14171F] px-4 py-2.5 text-slate-100"
    >
      {/* Compact panel header */}
      <div className="mb-2 flex items-center justify-between gap-3">
        <div className="flex items-center gap-2 min-w-0">
          <Scissors className="h-3.5 w-3.5 shrink-0 text-[#F5A623]" aria-hidden="true" />
          <span className="text-[11px] font-semibold tracking-wide text-slate-200">
            粗剪队列
          </span>
          <span className="rounded-full border border-white/8 bg-[#181B23] px-1.5 py-0.5 text-[10px] font-mono tabular-nums text-slate-400">
            {roughCutJobs.length}
          </span>
          {activeCount > 0 && (
            <span className="rounded border border-[#F5A623]/30 bg-[#F5A623]/12 px-1.5 py-0.5 text-[10px] font-medium tabular-nums text-[#F5A623]">
              进行中 {activeCount}
            </span>
          )}
          {failedCount > 0 && (
            <span className="rounded border border-[#EF4444]/30 bg-[#EF4444]/12 px-1.5 py-0.5 text-[10px] font-medium tabular-nums text-red-300">
              失败 {failedCount}
            </span>
          )}
        </div>
      </div>

      {/* Job cards */}
      <div className="space-y-1.5 max-h-[216px] overflow-y-auto pr-0.5">
        {roughCutJobs.map((job) => {
          const style = getPhaseStyle(job.phase);
          const phaseLabel = getPhaseLabel(job);
          const cuttingPercent = job.phase === 'cutting' ? getCuttingPercent(job) : 0;
          const busyState = busyJobIds[job.job_id];
          const mapName = job.map_name?.trim() || '';
          const label = job.label?.trim() || '';
          const showLabel = label.length > 0 && label !== mapName;
          const fallbackTitle = !mapName && !label ? job.job_id : '';
          const trimmedMessage = job.message?.trim() || '';

          return (
            <div
              key={job.job_id}
              data-testid={`rough-cut-job-${job.job_id}`}
              data-phase={job.phase}
              className={`rounded-lg border bg-[#181B23] px-3 py-2 space-y-1.5 transition-colors ${style.cardBorder}`}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                {/* Left: phase icon + phase badge + map/label + mini progress bar */}
                <div className="flex flex-wrap items-center gap-2 min-w-0 flex-1">
                  <PhaseIcon phase={job.phase} />

                  <span
                    className={`inline-flex items-center rounded border px-1.5 py-0.5 text-[11px] font-medium leading-none tabular-nums shrink-0 ${style.badgeClass}`}
                  >
                    {phaseLabel}
                  </span>

                  {mapName && (
                    <span className="rounded border border-white/10 bg-[#0F1116] px-1.5 py-0.5 text-[11px] font-medium text-slate-200 shrink-0">
                      {mapName}
                    </span>
                  )}

                  {showLabel && (
                    <span
                      className="text-xs font-medium text-slate-200 truncate"
                      title={label}
                    >
                      {label}
                    </span>
                  )}

                  {fallbackTitle && (
                    <span className="text-xs font-mono text-slate-300 truncate">
                      {fallbackTitle}
                    </span>
                  )}

                  {job.phase === 'cutting' && (
                    <div className="flex items-center gap-2 shrink-0">
                      <div
                        className="h-1.5 w-24 sm:w-32 overflow-hidden rounded-full border border-white/5 bg-[#0F1116]"
                        role="progressbar"
                        aria-label="粗剪进度"
                        aria-valuenow={cuttingPercent}
                        aria-valuemin={0}
                        aria-valuemax={100}
                      >
                        <div
                          className="h-full rounded-full bg-gradient-to-r from-[#D98B14] via-[#F5A623] to-[#FFC154] transition-all duration-200 ease-out"
                          style={{ width: `${cuttingPercent}%` }}
                        />
                      </div>
                      <span className="text-[11px] font-mono tabular-nums text-[#F5A623]">
                        {cuttingPercent}%
                      </span>
                    </div>
                  )}
                </div>

                {/* Right: actions for failed / completed jobs */}
                {(job.phase === 'failed' || job.phase === 'completed') && (
                  <div className="flex items-center gap-1.5 shrink-0">
                    {job.phase === 'failed' && (
                      <>
                        <button
                          type="button"
                          disabled={Boolean(busyState)}
                          onClick={() => void handleRetry(job.job_id)}
                          className="inline-flex items-center gap-1 rounded-md border border-[#F5A623]/40 bg-[#F5A623]/12 px-2 py-1 text-[11px] font-medium text-[#F5A623] hover:bg-[#F5A623] hover:text-[#0F1116] disabled:opacity-50 transition-colors cursor-pointer"
                        >
                          <RotateCw
                            className={`h-3 w-3 ${busyState === 'retry' ? 'animate-spin' : ''}`}
                            aria-hidden="true"
                          />
                          重试粗剪
                        </button>
                        <button
                          type="button"
                          onClick={() => void openFolder('cache')}
                          className="inline-flex items-center gap-1 rounded-md border border-white/10 bg-[#14171F] px-2 py-1 text-[11px] font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] transition-colors cursor-pointer"
                        >
                          <FolderOpen className="h-3 w-3 text-[#F5A623]" aria-hidden="true" />
                          打开缓存目录
                        </button>
                      </>
                    )}

                    <button
                      type="button"
                      disabled={Boolean(busyState)}
                      onClick={() => void handleDismiss(job.job_id)}
                      title="清除此条记录"
                      className="inline-flex items-center gap-1 rounded-md border border-white/10 bg-[#14171F] px-2 py-1 text-[11px] font-medium text-slate-400 hover:border-white/20 hover:text-slate-200 disabled:opacity-50 transition-colors cursor-pointer"
                    >
                      <X className="h-3 w-3" aria-hidden="true" />
                      清除
                    </button>
                  </div>
                )}
              </div>

              {/* Message / Failure reason (always readable, never truncated) */}
              {trimmedMessage &&
                (job.phase === 'failed' ? (
                  <div
                    role="alert"
                    className="rounded-md border border-[#EF4444]/25 bg-[#EF4444]/10 px-2.5 py-1.5 text-xs leading-relaxed text-red-200 break-words select-text"
                  >
                    {trimmedMessage}
                  </div>
                ) : (
                  <p className="text-[11px] leading-relaxed text-slate-400 break-words select-text">
                    {trimmedMessage}
                  </p>
                ))}
            </div>
          );
        })}
      </div>
    </section>
  );
}

export default RoughCutQueuePanel;
