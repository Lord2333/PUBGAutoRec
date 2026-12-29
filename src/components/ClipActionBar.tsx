import { useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent } from 'react';
import { Check, Download, Star, Trash2, Volume2, X } from 'lucide-react';
import { formatClipEventTitle, formatMatchClock } from '@/lib/timelineMath';
import { getSelectedSummary, useAppStore } from '@/store/useAppStore';
import type { ExportAudioMode } from '@/types/ipc';

function clampWindowSec(raw: string, fallback: number): number {
  const parsed = Number.parseFloat(raw);
  if (!Number.isFinite(parsed)) {
    return fallback;
  }
  return Math.max(0, Math.min(120, Math.round(parsed)));
}

export function ClipActionBar() {
  const matches = useAppStore((s) => s.matches);
  const activeMatchFolder = useAppStore((s) => s.activeMatchFolder);
  const activeClipId = useAppStore((s) => s.activeClipId);
  const config = useAppStore((s) => s.config);
  const exportJob = useAppStore((s) => s.exportJob);
  const exportAudioMode = useAppStore((s) => s.exportAudioMode);
  const setExportAudioMode = useAppStore((s) => s.setExportAudioMode);
  const toggleClipFavorite = useAppStore((s) => s.toggleClipFavorite);
  const deleteClip = useAppStore((s) => s.deleteClip);
  const applyRetainWindow = useAppStore((s) => s.applyRetainWindow);
  const startExport = useAppStore((s) => s.startExport);

  const activeMatch = useMemo(
    () => matches.find((m) => m.folder_name === activeMatchFolder) ?? matches[0] ?? null,
    [matches, activeMatchFolder],
  );

  const activeClip = useMemo(() => {
    if (!activeMatch) return null;
    return (
      activeMatch.clips.find((c) => c.id === activeClipId) ??
      activeMatch.clips[0] ??
      null
    );
  }, [activeMatch, activeClipId]);

  const summary = useMemo(() => getSelectedSummary(activeMatch), [activeMatch]);

  const defaultPre = config?.default_export_pre_sec ?? 15;
  const defaultPost = config?.default_export_post_sec ?? 5;

  const [preInput, setPreInput] = useState(String(defaultPre));
  const [postInput, setPostInput] = useState(String(defaultPost));
  const [applyingWindow, setApplyingWindow] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const lastAppliedRef = useRef<{ pre: number; post: number }>({
    pre: defaultPre,
    post: defaultPost,
  });

  useEffect(() => {
    setPreInput(String(defaultPre));
    setPostInput(String(defaultPost));
    lastAppliedRef.current = { pre: defaultPre, post: defaultPost };
  }, [defaultPre, defaultPost, activeMatchFolder]);

  useEffect(() => {
    setConfirmDelete(false);
  }, [activeClip?.id, activeMatchFolder]);

  if (!activeMatch) {
    return null;
  }

  const parsedPre = clampWindowSec(preInput, defaultPre);
  const parsedPost = clampWindowSec(postInput, defaultPost);
  const isWindowDirty =
    parsedPre !== lastAppliedRef.current.pre ||
    parsedPost !== lastAppliedRef.current.post;

  const commitRetainWindow = async (force = false) => {
    const pre = clampWindowSec(preInput, defaultPre);
    const post = clampWindowSec(postInput, defaultPost);
    setPreInput(String(pre));
    setPostInput(String(post));

    if (
      !force &&
      pre === lastAppliedRef.current.pre &&
      post === lastAppliedRef.current.post
    ) {
      return;
    }

    lastAppliedRef.current = { pre, post };
    setApplyingWindow(true);
    try {
      await applyRetainWindow(activeMatch.folder_name, pre, post);
    } finally {
      setApplyingWindow(false);
    }
  };

  const handleRetainKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      void commitRetainWindow(true);
    }
  };

  const handleDeleteConfirm = async () => {
    if (!activeClip) return;
    setConfirmDelete(false);
    await deleteClip(activeMatch.folder_name, activeClip.id);
  };

  const safeAudioMode: ExportAudioMode = exportAudioMode ?? 'all';

  const handleExport = async () => {
    const selectedClips = activeMatch.clips.filter((clip) => clip.selected);
    if (selectedClips.length === 0) return;

    const segments = selectedClips.map((clip) => ({
      match_folder: activeMatch.folder_name,
      clip_id: clip.id,
      trim_start_sec: clip.trim_start_sec,
      trim_end_sec: clip.trim_end_sec,
    }));

    const label = activeMatch.map_name || activeMatch.folder_name;
    await startExport(label, segments, safeAudioMode);
  };

  const isExporting = exportJob?.status === 'running';
  const trimMatchStart = activeClip
    ? activeClip.match_start_sec + activeClip.trim_start_sec
    : 0;
  const trimMatchEnd = activeClip
    ? activeClip.match_start_sec + activeClip.trim_end_sec
    : 0;

  return (
    <div
      data-testid="clip-action-bar"
      className="flex h-12 shrink-0 items-center justify-between gap-4 px-4 bg-[#11131A] border-b border-white/[0.06] select-none"
    >
      {/* Left: Active Clip Title + Favorite + Delete + Retain Window */}
      <div className="flex items-center gap-3 min-w-0">
        {activeClip ? (
          <>
            <h2
              data-testid="active-clip-title"
              className="text-[15px] font-semibold tracking-tight text-slate-100 whitespace-nowrap truncate"
            >
              <span>{formatClipEventTitle(activeClip)}</span>
              <span className="ml-1.5 font-mono tabular-nums text-slate-300 font-medium text-sm">
                ({formatMatchClock(trimMatchStart)} - {formatMatchClock(trimMatchEnd)})
              </span>
            </h2>

            <div className="flex items-center gap-1 shrink-0">
              <button
                type="button"
                aria-label={activeClip.favorite ? '取消收藏片段' : '收藏片段'}
                aria-pressed={activeClip.favorite}
                title={activeClip.favorite ? '取消收藏' : '收藏片段（方便合集筛选）'}
                onClick={() =>
                  void toggleClipFavorite(activeMatch.folder_name, activeClip.id)
                }
                className={`flex h-7 w-7 items-center justify-center rounded-md transition ${
                  activeClip.favorite
                    ? 'text-[#F5A623] bg-[#F5A623]/12 hover:bg-[#F5A623]/20'
                    : 'text-slate-400 hover:bg-white/8 hover:text-[#F5A623]'
                }`}
              >
                <Star
                  className={`w-4 h-4 ${
                    activeClip.favorite ? 'fill-[#F5A623]' : ''
                  }`}
                />
              </button>

              {confirmDelete ? (
                <div className="flex items-center gap-1 rounded-md bg-red-500/15 border border-red-500/35 px-1.5 py-0.5">
                  <button
                    type="button"
                    onClick={() => void handleDeleteConfirm()}
                    aria-label="确认删除片段"
                    className="inline-flex items-center gap-1 text-xs font-medium text-red-300 hover:text-red-200 px-1"
                  >
                    <Check className="w-3.5 h-3.5" />
                    确认删除
                  </button>
                  <button
                    type="button"
                    onClick={() => setConfirmDelete(false)}
                    aria-label="取消删除"
                    className="flex h-5 w-5 items-center justify-center rounded text-slate-400 hover:text-white"
                  >
                    <X className="w-3 h-3" />
                  </button>
                </div>
              ) : (
                <button
                  type="button"
                  aria-label="删除当前片段"
                  title="删除当前片段"
                  onClick={() => setConfirmDelete(true)}
                  className="flex h-7 w-7 items-center justify-center rounded-md text-slate-400 hover:bg-red-500/12 hover:text-red-400 transition"
                >
                  <Trash2 className="w-4 h-4" />
                </button>
              )}
            </div>
          </>
        ) : (
          <span className="text-sm text-slate-400">未选择片段</span>
        )}

        <div className="h-4 w-px bg-white/10 shrink-0" />

        {/* Inline Retain Window Controls */}
        <div className="flex items-center gap-2 shrink-0">
          <span className="text-xs text-slate-400 whitespace-nowrap">合并保留:</span>

          <label className="flex items-center gap-1 rounded-md bg-[#181B23] border border-white/10 focus-within:border-[#F5A623]/70 px-2 py-1 text-xs transition">
            <span className="text-slate-400">前</span>
            <input
              type="number"
              min={0}
              max={120}
              step={1}
              value={preInput}
              aria-label="合并保留前秒数"
              onChange={(e) => setPreInput(e.target.value)}
              onKeyDown={handleRetainKeyDown}
              onBlur={() => void commitRetainWindow(false)}
              className="w-9 bg-transparent text-right font-mono tabular-nums text-slate-100 outline-none [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
            />
            <span className="text-slate-500">s</span>
          </label>

          <label className="flex items-center gap-1 rounded-md bg-[#181B23] border border-white/10 focus-within:border-[#F5A623]/70 px-2 py-1 text-xs transition">
            <span className="text-slate-400">后</span>
            <input
              type="number"
              min={0}
              max={120}
              step={1}
              value={postInput}
              aria-label="合并保留后秒数"
              onChange={(e) => setPostInput(e.target.value)}
              onKeyDown={handleRetainKeyDown}
              onBlur={() => void commitRetainWindow(false)}
              className="w-9 bg-transparent text-right font-mono tabular-nums text-slate-100 outline-none [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
            />
            <span className="text-slate-500">s</span>
          </label>

          {isWindowDirty && (
            <button
              type="button"
              disabled={applyingWindow}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => void commitRetainWindow(true)}
              className="rounded-md bg-white/10 hover:bg-[#F5A623]/20 hover:text-[#F5A623] border border-white/10 px-2 py-1 text-[11px] font-medium text-slate-200 transition"
            >
              应用
            </button>
          )}
        </div>
      </div>

      {/* Right: Selected Summary + Export Audio Track + Amber Export CTA */}
      <div className="flex items-center gap-2.5 shrink-0">
        <span
          data-testid="selected-summary"
          className="text-xs font-mono tabular-nums text-slate-300 whitespace-nowrap"
        >
          已选 <span className="text-slate-100 font-semibold">{summary.count}</span> 段 ·{' '}
          <span className="text-slate-100 font-semibold">
            {formatMatchClock(summary.totalSec)}
          </span>
        </span>

        <div className="relative inline-flex items-center">
          <Volume2
            className="pointer-events-none absolute left-2 h-3.5 w-3.5 text-slate-400"
            aria-hidden="true"
          />
          <select
            aria-label="导出音轨"
            data-testid="clip-export-audio-select"
            value={safeAudioMode}
            disabled={isExporting}
            onChange={(e) => setExportAudioMode(e.target.value as ExportAudioMode)}
            title="选择本次导出的音轨模式"
            className="h-8 rounded-lg border border-white/10 bg-[#181B23] hover:border-white/20 focus:border-[#F5A623]/70 pl-7 pr-2.5 text-xs font-medium text-slate-200 outline-none transition-colors cursor-pointer disabled:opacity-50"
          >
            <option value="all">保留全部声音</option>
            <option value="exclude_mic">剔除麦克风</option>
            <option value="game_only">纯游戏原声</option>
            <option value="mute">静音</option>
          </select>
        </div>

        <button
          type="button"
          disabled={summary.count === 0 || isExporting}
          onClick={() => void handleExport()}
          data-testid="export-match-btn"
          className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] hover:bg-[#FFB84D] active:bg-[#E09215] px-4 py-1.5 text-sm font-semibold text-[#0F1116] shadow-[0_0_20px_rgba(245,166,35,0.22)] transition disabled:opacity-40 disabled:shadow-none"
        >
          <Download className="w-4 h-4 stroke-[2.25]" />
          <span>合成导出 MP4</span>
        </button>
      </div>
    </div>
  );
}
