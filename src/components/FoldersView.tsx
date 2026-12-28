import { useEffect, useState } from 'react';
import {
  Clapperboard,
  Film,
  FolderOpen,
  FolderSearch,
  HardDrive,
  Play,
  RefreshCw,
  Upload,
  Video,
  X,
} from 'lucide-react';
import { toAssetUrl } from '@/lib/ipc';
import { useAppStore } from '@/store/useAppStore';
import type { ExportedVideoInfo } from '@/types/ipc';

function formatStorageSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatSizeMb(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0.0 MB';
  const mb = bytes / (1024 * 1024);
  if (mb < 10) return `${mb.toFixed(2)} MB`;
  return `${mb.toFixed(1)} MB`;
}

function formatModifiedTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '--';
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '--';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

export function FoldersView() {
  const paths = useAppStore((s) => s.paths);
  const storageStats = useAppStore((s) => s.storageStats);
  const exportedVideos = useAppStore((s) => s.exportedVideos);
  const refreshExportedVideos = useAppStore((s) => s.refreshExportedVideos);
  const refreshStorageStats = useAppStore((s) => s.refreshStorageStats);
  const openFolder = useAppStore((s) => s.openFolder);
  const openUploadModal = useAppStore((s) => s.openUploadModal);

  const [refreshing, setRefreshing] = useState(false);
  const [previewVideo, setPreviewVideo] = useState<ExportedVideoInfo | null>(null);

  useEffect(() => {
    void refreshExportedVideos();
    void refreshStorageStats();
  }, [refreshExportedVideos, refreshStorageStats]);

  useEffect(() => {
    if (!previewVideo) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setPreviewVideo(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [previewVideo]);

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      await Promise.all([refreshExportedVideos(), refreshStorageStats()]);
    } finally {
      setRefreshing(false);
    }
  };

  const quickCards = [
    {
      key: 'clips' as const,
      title: '素材文件夹',
      buttonLabel: '打开素材文件夹',
      description: '存放每局自动粗剪片段与 events.json',
      resolvedPath: paths?.clips_dir ?? './clips',
      sizeBytes: storageStats.clips_bytes,
      icon: Film,
      accentClass: 'text-[#F5A623] bg-[#F5A623]/12 border-[#F5A623]/25',
    },
    {
      key: 'exports' as const,
      title: '导出文件夹',
      buttonLabel: '打开导出文件夹',
      description: '存放合成导出的高光/下饭成片 MP4',
      resolvedPath: paths?.export_dir ?? './exports',
      sizeBytes: storageStats.exports_bytes,
      icon: Clapperboard,
      accentClass: 'text-emerald-400 bg-emerald-500/12 border-emerald-500/25',
    },
    {
      key: 'cache' as const,
      title: '缓存文件夹',
      buttonLabel: '打开缓存文件夹',
      description: 'OBS 局中录制暂存原片（粗剪后自动清理）',
      resolvedPath: paths?.cache_dir ?? './cache',
      sizeBytes: storageStats.cache_bytes,
      icon: HardDrive,
      accentClass: 'text-sky-400 bg-sky-500/12 border-sky-500/25',
    },
  ];

  return (
    <div className="flex flex-1 min-h-0 flex-col overflow-hidden bg-[#0F1116] text-slate-100">
      <div className="flex-1 overflow-y-auto p-5 space-y-6">
        {/* Top Row: Quick-action folder cards */}
        <section aria-label="快捷目录操作" className="space-y-3">
          <div className="flex items-center justify-between">
            <h1 className="text-sm font-semibold tracking-wide text-slate-100">
              本地目录管理
            </h1>
            <span className="text-xs text-slate-400 tabular-nums">
              总占用 {formatStorageSize(storageStats.clips_bytes + storageStats.exports_bytes + storageStats.cache_bytes)}
            </span>
          </div>

          <div className="grid grid-cols-1 md:grid-cols-3 gap-3.5">
            {quickCards.map((card) => {
              const Icon = card.icon;
              return (
                <div
                  key={card.key}
                  className="flex flex-col justify-between rounded-xl border border-white/8 bg-[#181B23] p-4 transition-colors hover:border-white/15"
                >
                  <div className="space-y-3">
                    <div className="flex items-start justify-between gap-3">
                      <div className="flex items-center gap-2.5 min-w-0">
                        <div
                          className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-lg border ${card.accentClass}`}
                        >
                          <Icon className="h-4 w-4" aria-hidden="true" />
                        </div>
                        <div className="min-w-0">
                          <h2 className="text-sm font-semibold text-slate-100 truncate">
                            {card.title}
                          </h2>
                          <p className="text-[11px] text-slate-400 truncate">
                            {card.description}
                          </p>
                        </div>
                      </div>
                      <span className="shrink-0 rounded-md bg-[#0F1116] px-2 py-0.5 text-xs font-medium text-slate-200 tabular-nums border border-white/8">
                        {formatStorageSize(card.sizeBytes)}
                      </span>
                    </div>

                    <div
                      className="rounded-lg bg-[#0F1116]/80 border border-white/5 px-2.5 py-1.5 text-[11px] font-mono text-slate-400 truncate select-text"
                      title={card.resolvedPath}
                    >
                      {card.resolvedPath}
                    </div>
                  </div>

                  <div className="mt-4">
                    <button
                      type="button"
                      onClick={() => void openFolder(card.key)}
                      className="w-full inline-flex items-center justify-center gap-1.5 rounded-lg border border-white/10 bg-[#14171F] px-3 py-2 text-xs font-medium text-slate-100 hover:border-[#F5A623]/50 hover:bg-[#F5A623]/10 hover:text-[#F5A623] transition-colors cursor-pointer"
                    >
                      <FolderOpen className="h-3.5 w-3.5" aria-hidden="true" />
                      {card.buttonLabel}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        </section>

        {/* Bottom Section: Exported MP4 Library */}
        <section aria-label="已导出成片列表" className="space-y-3">
          <div className="flex items-center justify-between gap-3">
            <div className="flex items-center gap-2.5">
              <h2 className="text-sm font-semibold tracking-wide text-slate-100">
                已导出成片 MP4
              </h2>
              <span className="rounded-full bg-[#181B23] border border-white/8 px-2 py-0.5 text-[11px] text-slate-300 tabular-nums">
                {exportedVideos.length} 个文件
              </span>
            </div>

            <button
              type="button"
              onClick={() => void handleRefresh()}
              disabled={refreshing}
              className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] disabled:opacity-60 transition-colors cursor-pointer"
            >
              <RefreshCw
                className={`h-3.5 w-3.5 ${refreshing ? 'animate-spin text-[#F5A623]' : 'text-slate-400'}`}
                aria-hidden="true"
              />
              刷新列表
            </button>
          </div>

          {exportedVideos.length === 0 ? (
            <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-white/10 bg-[#14171F]/70 px-6 py-14 text-center">
              <div className="mb-3 flex h-12 w-12 items-center justify-center rounded-full bg-[#181B23] border border-white/8 text-slate-500">
                <Video className="h-5 w-5" aria-hidden="true" />
              </div>
              <p className="text-sm font-medium text-slate-200">
                暂无已导出的成片视频
              </p>
              <p className="mt-1 max-w-md text-xs text-slate-400">
                在「素材库」或「合集」中勾选片段并点击「合成导出 MP4」，成片会自动归档至导出文件夹并展示在这里。
              </p>
            </div>
          ) : (
            <div className="rounded-xl border border-white/8 bg-[#14171F] divide-y divide-white/6 overflow-hidden">
              {exportedVideos.map((video) => (
                <div
                  key={video.full_path}
                  className="flex flex-wrap sm:flex-nowrap items-center justify-between gap-3 px-4 py-3 hover:bg-white/[0.025] transition-colors"
                >
                  <div className="flex items-center gap-3 min-w-0 flex-1">
                    <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-[#181B23] border border-white/8 text-[#F5A623]">
                      <Video className="h-4 w-4" aria-hidden="true" />
                    </div>
                    <div className="min-w-0 flex-1">
                      <p
                        className="text-xs font-medium text-slate-100 truncate"
                        title={video.full_path}
                      >
                        {video.file_name}
                      </p>
                      <div className="mt-0.5 flex items-center gap-3 text-[11px] text-slate-400 tabular-nums">
                        <span>{formatSizeMb(video.size_bytes)}</span>
                        <span className="text-slate-600">·</span>
                        <span>{formatModifiedTime(video.modified_ms)}</span>
                      </div>
                    </div>
                  </div>

                  <div className="flex items-center gap-2 shrink-0">
                    <button
                      type="button"
                      onClick={() => setPreviewVideo(video)}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623]/15 border border-[#F5A623]/35 px-3 py-1.5 text-xs font-medium text-[#F5A623] hover:bg-[#F5A623] hover:text-[#0F1116] transition-colors cursor-pointer"
                    >
                      <Play className="h-3.5 w-3.5" aria-hidden="true" />
                      预览
                    </button>
                    <button
                      type="button"
                      onClick={() => void openUploadModal(video.full_path)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-[#F5A623]/30 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-[#F5A623] hover:border-[#F5A623]/60 hover:bg-[#F5A623]/15 transition-colors cursor-pointer"
                    >
                      <Upload className="h-3.5 w-3.5" aria-hidden="true" />
                      上传
                    </button>
                    <button
                      type="button"
                      onClick={() => void openFolder('reveal_file', video.full_path)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#222633] transition-colors cursor-pointer"
                    >
                      <FolderSearch className="h-3.5 w-3.5 text-slate-400" aria-hidden="true" />
                      在文件夹中显示
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
        </section>
      </div>

      {/* Inline MP4 Preview Modal */}
      {previewVideo && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 backdrop-blur-sm p-4"
          role="dialog"
          aria-modal="true"
          aria-label={`预览 ${previewVideo.file_name}`}
          onClick={(e) => {
            if (e.target === e.currentTarget) {
              setPreviewVideo(null);
            }
          }}
        >
          <div className="w-full max-w-4xl overflow-hidden rounded-xl border border-white/10 bg-[#14171F] shadow-2xl">
            <div className="flex items-center justify-between gap-3 border-b border-white/8 px-4 py-3">
              <div className="min-w-0">
                <h3 className="text-sm font-semibold text-slate-100 truncate">
                  {previewVideo.file_name}
                </h3>
                <p className="text-[11px] text-slate-400 tabular-nums">
                  {formatSizeMb(previewVideo.size_bytes)} · {formatModifiedTime(previewVideo.modified_ms)}
                </p>
              </div>
              <div className="flex items-center gap-2 shrink-0">
                <button
                  type="button"
                  onClick={() => void openFolder('reveal_file', previewVideo.full_path)}
                  className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-2.5 py-1.5 text-xs font-medium text-slate-200 hover:bg-[#222633] transition-colors cursor-pointer"
                >
                  <FolderSearch className="h-3.5 w-3.5 text-[#F5A623]" aria-hidden="true" />
                  在文件夹中显示
                </button>
                <button
                  type="button"
                  onClick={() => setPreviewVideo(null)}
                  aria-label="关闭预览"
                  className="rounded-lg p-1.5 text-slate-400 hover:bg-white/10 hover:text-slate-100 transition-colors cursor-pointer"
                >
                  <X className="h-4 w-4" aria-hidden="true" />
                </button>
              </div>
            </div>

            <div className="aspect-video w-full bg-black">
              <video
                key={previewVideo.full_path}
                src={toAssetUrl(previewVideo.full_path)}
                controls
                autoPlay
                className="h-full w-full object-contain"
              />
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

export default FoldersView;
