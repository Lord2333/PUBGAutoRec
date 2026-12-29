import { useEffect, useState } from 'react';
import { AlertCircle, CheckCircle2, Upload } from 'lucide-react';
import { formatMatchClock } from '@/lib/timelineMath';
import { useAppStore } from '@/store/useAppStore';
import type { ObsConnectionState, UploadJobState } from '@/types/ipc';

function formatStorageCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return '0MB';
  }
  const mb = bytes / (1024 * 1024);
  if (mb < 1024) {
    if (mb < 1) {
      return `${mb.toFixed(1)}MB`;
    }
    return `${Math.round(mb)}MB`;
  }
  const gb = mb / 1024;
  return `${gb >= 10 ? gb.toFixed(1) : gb.toFixed(2)}GB`;
}

function getObsPillMeta(obsState: ObsConnectionState): {
  label: string;
  pillClass: string;
  textClass: string;
  dotClass: string;
  pulseHalo: boolean;
  title: string;
} {
  switch (obsState.state) {
    case 'recording':
      return {
        label: 'OBS 录制中',
        pillClass:
          'bg-[#EF4444]/12 hover:bg-[#EF4444]/18 border-[#EF4444]/35 text-red-300',
        textClass: 'text-red-400',
        dotClass: 'bg-[#EF4444]',
        pulseHalo: true,
        title: 'OBS 正在录制 — 点击手动停止录制',
      };
    case 'idle':
      return {
        label: 'OBS 待命',
        pillClass:
          'bg-[#1B202A] hover:bg-[#222836] border-white/[0.08] hover:border-[#22C55E]/35',
        textClass: 'text-[#4ADE80]',
        dotClass: 'bg-[#22C55E] shadow-[0_0_6px_rgba(34,197,94,0.7)]',
        pulseHalo: false,
        title: 'OBS 已就绪待命 — 点击手动开始录制',
      };
    case 'connecting':
      return {
        label: 'OBS 连接中',
        pillClass:
          'bg-[#F5A623]/10 hover:bg-[#F5A623]/15 border-[#F5A623]/30',
        textClass: 'text-[#F5A623]',
        dotClass: 'bg-[#F5A623] animate-pulse',
        pulseHalo: false,
        title: '正在连接便携 OBS WebSocket...',
      };
    case 'disconnected':
    default:
      return {
        label: 'OBS 未连接',
        pillClass:
          'bg-[#1B1F29] hover:bg-[#232836] border-white/[0.08]',
        textClass: 'text-slate-400',
        dotClass: 'bg-slate-500',
        pulseHalo: false,
        title: 'OBS 未连接 — 点击尝试启动/重连',
      };
  }
}

function getUploadPillMeta(
  uploadJobs: Record<string, UploadJobState> | undefined,
): {
  kind: 'running' | 'completed' | 'error';
  label: string;
  pillClass: string;
  title: string;
} | null {
  const jobs = Object.values(uploadJobs ?? {});
  if (jobs.length === 0) {
    return null;
  }

  const runningJobs = jobs.filter((job) => job.status === 'running');
  if (runningJobs.length > 0) {
    const totalPercent = runningJobs.reduce(
      (sum, job) => sum + (Number.isFinite(job.percent) ? job.percent : 0),
      0,
    );
    const avgPercent = Math.min(
      100,
      Math.max(0, Math.round(totalPercent / runningJobs.length)),
    );
    const label =
      runningJobs.length > 1
        ? `上传中 (${runningJobs.length}) ${avgPercent}%`
        : `上传中 ${avgPercent}%`;

    return {
      kind: 'running',
      label,
      pillClass:
        'bg-[#F5A623]/12 hover:bg-[#F5A623]/20 border-[#F5A623]/35 text-[#F5A623]',
      title:
        runningJobs.length > 1
          ? `${runningJobs.length} 个视频正在后台上传 (${avgPercent}%) — 点击查看进度或取消`
          : `正在后台上传 ${runningJobs[0].file_name} (${avgPercent}%) — 点击查看进度或取消`,
    };
  }

  const unreadFinished = jobs.filter(
    (job) => job.unread && (job.status === 'completed' || job.status === 'error'),
  );
  if (unreadFinished.length === 0) {
    return null;
  }

  if (unreadFinished.some((job) => job.status === 'error')) {
    return {
      kind: 'error',
      label: '上传失败',
      pillClass:
        'bg-[#EF4444]/12 hover:bg-[#EF4444]/20 border-[#EF4444]/35 text-red-400',
      title: '有后台上传任务失败 — 点击查看详情',
    };
  }

  return {
    kind: 'completed',
    label: '上传完成',
    pillClass:
      'bg-[#22C55E]/12 hover:bg-[#22C55E]/20 border-[#22C55E]/35 text-[#4ADE80]',
    title: '视频上传已完成 — 点击查看结果或复制链接',
  };
}

export function TopBar() {
  const appDisplayVersion = useAppStore((s) => s.appDisplayVersion);
  const config = useAppStore((s) => s.config);
  const pubgRunning = useAppStore((s) => s.pubgRunning);
  const storageStats = useAppStore((s) => s.storageStats);
  const obsState = useAppStore((s) => s.obsState);
  const uploadJobs = useAppStore((s) => s.uploadJobs);
  const refreshPubgStatus = useAppStore((s) => s.refreshPubgStatus);
  const toggleManualRecording = useAppStore((s) => s.toggleManualRecording);
  const openUploadModal = useAppStore((s) => s.openUploadModal);

  const [checkingPubg, setCheckingPubg] = useState(false);
  const [elapsedSec, setElapsedSec] = useState(0);

  const isRecording = obsState.state === 'recording';
  const recordingStartedAt = isRecording ? obsState.started_at_utc_ms : null;

  useEffect(() => {
    if (!recordingStartedAt || recordingStartedAt <= 0) {
      setElapsedSec(0);
      return;
    }

    const updateElapsed = () => {
      const diff = Math.max(0, Math.floor((Date.now() - recordingStartedAt) / 1000));
      setElapsedSec(diff);
    };

    updateElapsed();
    const timer = window.setInterval(updateElapsed, 1000);
    return () => window.clearInterval(timer);
  }, [recordingStartedAt]);

  const hotkey = config?.manual_hotkey?.trim() || 'F8';
  const obsMeta = getObsPillMeta(obsState);
  const uploadPill = getUploadPillMeta(uploadJobs);

  const handleRefreshPubgStatus = async () => {
    if (checkingPubg) return;
    setCheckingPubg(true);
    try {
      await Promise.resolve(refreshPubgStatus());
    } finally {
      setCheckingPubg(false);
    }
  };

  const cacheLabel = formatStorageCompact(storageStats.cache_bytes);
  const clipsLabel = formatStorageCompact(storageStats.clips_bytes);
  const exportsLabel = formatStorageCompact(storageStats.exports_bytes);

  return (
    <header className="h-[44px] shrink-0 bg-[#14171F] border-b border-white/[0.08] px-3.5 flex items-center justify-between gap-4 select-none">
      {/* Left: Brand monogram + name + version */}
      <div className="flex items-center gap-2.5 min-w-0">
        <div className="flex items-center gap-2 shrink-0">
          <svg
            width="20"
            height="20"
            viewBox="0 0 24 24"
            fill="none"
            aria-hidden="true"
            className="shrink-0"
          >
            <path
              d="M5 3.5H14.2C17.95 3.5 20.5 5.85 20.5 9.35C20.5 12.85 17.95 15.2 14.2 15.2H9.6V20.5H5V3.5ZM9.6 7.3V11.4H13.65C15.1 11.4 16 10.6 16 9.35C16 8.1 15.1 7.3 13.65 7.3H9.6Z"
              fill="#F5A623"
            />
          </svg>
          <span className="text-[14px] font-bold tracking-tight text-slate-100 leading-none">
            PUBGAutoRec
          </span>
        </div>

        <span
          title={`版本 ${appDisplayVersion}`}
          className="px-1.5 py-0.5 rounded text-[10px] font-mono font-medium tracking-wide bg-white/[0.05] text-slate-400 border border-white/[0.08] leading-none shrink-0"
        >
          {appDisplayVersion}
        </span>
      </div>

      {/* Right: Background upload pill + Storage telemetry + PUBG status pill + OBS status pill */}
      <div className="flex items-center gap-3 shrink-0">
        {uploadPill && (
          <button
            type="button"
            onClick={() => void openUploadModal(null)}
            title={uploadPill.title}
            aria-label={uploadPill.label}
            data-testid="topbar-upload-pill"
            className={[
              'inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md border text-[12px] font-medium whitespace-nowrap transition-colors cursor-pointer shrink-0',
              uploadPill.pillClass,
            ].join(' ')}
          >
            {uploadPill.kind === 'running' && (
              <Upload className="w-3.5 h-3.5 shrink-0 animate-pulse" aria-hidden="true" />
            )}
            {uploadPill.kind === 'completed' && (
              <CheckCircle2 className="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
            )}
            {uploadPill.kind === 'error' && (
              <AlertCircle className="w-3.5 h-3.5 shrink-0" aria-hidden="true" />
            )}
            <span className="leading-none tabular-nums">{uploadPill.label}</span>
          </button>
        )}

        <div
          data-testid="topbar-storage-stats"
          title={`缓存目录: ${cacheLabel} · 素材目录: ${clipsLabel} · 已导出目录: ${exportsLabel}`}
          className="flex items-center gap-1.5 text-[12px] text-slate-400 tabular-nums whitespace-nowrap"
        >
          <span>
            缓存 <span className="text-slate-300">{cacheLabel}</span>
          </span>
          <span className="text-slate-600" aria-hidden="true">
            ·
          </span>
          <span>
            素材 <span className="text-slate-300">{clipsLabel}</span>
          </span>
        </div>

        <button
          type="button"
          data-testid="topbar-pubg-status"
          onClick={() => void handleRefreshPubgStatus()}
          disabled={checkingPubg}
          title={`自动监测 TslGame.exe · 局中按 ${hotkey} 可随时手动标记`}
          aria-label={pubgRunning ? 'PUBG 运行中' : 'PUBG 未运行'}
          className={[
            'inline-flex items-center gap-2 px-2.5 py-1 rounded-md border text-[12px] font-medium whitespace-nowrap transition-colors cursor-pointer shrink-0 disabled:opacity-70',
            pubgRunning
              ? 'bg-[#22C55E]/10 hover:bg-[#22C55E]/16 border-[#22C55E]/35 text-[#4ADE80]'
              : 'bg-[#1B1F29] hover:bg-[#232836] border-white/[0.08] text-slate-400 hover:text-slate-200',
          ].join(' ')}
        >
          <span
            aria-hidden="true"
            className={[
              'inline-flex rounded-full h-2 w-2 shrink-0',
              pubgRunning
                ? 'bg-[#22C55E] shadow-[0_0_6px_rgba(34,197,94,0.75)]'
                : 'bg-slate-500',
            ].join(' ')}
          />
          <span className="leading-none">
            {pubgRunning ? 'PUBG 运行中' : 'PUBG 未运行'}
          </span>
        </button>

        <button
          type="button"
          data-testid="topbar-obs-status"
          onClick={() => void toggleManualRecording()}
          title={obsMeta.title}
          aria-label={obsMeta.label}
          className={[
            'inline-flex items-center gap-2 px-2.5 py-1 rounded-md border text-[12px] font-medium whitespace-nowrap transition-colors cursor-pointer shrink-0',
            obsMeta.pillClass,
          ].join(' ')}
        >
          <span className="relative flex h-2 w-2 shrink-0" aria-hidden="true">
            {obsMeta.pulseHalo && (
              <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-[#EF4444] opacity-75" />
            )}
            <span className={`relative inline-flex rounded-full h-2 w-2 ${obsMeta.dotClass}`} />
          </span>
          <span className={`leading-none ${obsMeta.textClass}`}>{obsMeta.label}</span>
          {isRecording && recordingStartedAt !== null && recordingStartedAt > 0 && (
            <span className="text-[11px] font-mono text-red-300/90 tabular-nums leading-none">
              {formatMatchClock(elapsedSec)}
            </span>
          )}
        </button>
      </div>
    </header>
  );
}

export default TopBar;
