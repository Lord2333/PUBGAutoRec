import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  CheckCircle2,
  Crosshair,
  Film,
  Info,
  Loader2,
  Pin,
  Radio,
  Settings,
  Sparkles,
  X,
} from 'lucide-react';
import { ClipActionBar } from '@/components/ClipActionBar';
import { ExportProgressModal } from '@/components/ExportProgressModal';
import { FoldersView } from '@/components/FoldersView';
import { LeftRail } from '@/components/LeftRail';
import { MatchStrip } from '@/components/MatchStrip';
import { MontageView } from '@/components/MontageView';
import { PubgReplayAlertModal } from '@/components/PubgReplayAlertModal';
import { RoughCutQueuePanel } from '@/components/RoughCutQueuePanel';
import { SettingsModal } from '@/components/SettingsModal';
import { SparseTimeline } from '@/components/SparseTimeline';
import { TopBar } from '@/components/TopBar';
import { UploadModal } from '@/components/UploadModal';
import { VideoStage } from '@/components/VideoStage';
import { ipc } from '@/lib/ipc';
import { findNextPlayableClip } from '@/lib/timelineMath';
import { useAppStore } from '@/store/useAppStore';
import type { ToastItem } from '@/types/ipc';

function getToastStyle(level: ToastItem['level']) {
  switch (level) {
    case 'success':
      return {
        border: 'border-[#22C55E]/35',
        accent: 'bg-[#22C55E]',
        icon: <CheckCircle2 className="w-4 h-4 text-[#22C55E] shrink-0" aria-hidden="true" />,
      };
    case 'warning':
      return {
        border: 'border-[#F5A623]/40',
        accent: 'bg-[#F5A623]',
        icon: <AlertTriangle className="w-4 h-4 text-[#F5A623] shrink-0" aria-hidden="true" />,
      };
    case 'error':
      return {
        border: 'border-[#EF4444]/45',
        accent: 'bg-[#EF4444]',
        icon: <AlertCircle className="w-4 h-4 text-[#EF4444] shrink-0" aria-hidden="true" />,
      };
    case 'info':
    default:
      return {
        border: 'border-sky-400/30',
        accent: 'bg-sky-400',
        icon: <Info className="w-4 h-4 text-sky-400 shrink-0" aria-hidden="true" />,
      };
  }
}

export function App() {
  const initialized = useAppStore((s) => s.initialized);
  const loading = useAppStore((s) => s.loading);
  const activeNav = useAppStore((s) => s.activeNav);
  const config = useAppStore((s) => s.config);
  const paths = useAppStore((s) => s.paths);
  const matches = useAppStore((s) => s.matches);
  const activeMatchFolder = useAppStore((s) => s.activeMatchFolder);
  const activeClipId = useAppStore((s) => s.activeClipId);
  const eventFilter = useAppStore((s) => s.eventFilter);
  const isPlaying = useAppStore((s) => s.isPlaying);
  const playheadMatchSec = useAppStore((s) => s.playheadMatchSec);
  const volume = useAppStore((s) => s.volume);
  const muted = useAppStore((s) => s.muted);
  const timelineZoom = useAppStore((s) => s.timelineZoom);
  const obsState = useAppStore((s) => s.obsState);
  const settingsOpen = useAppStore((s) => s.settingsOpen);
  const exportJob = useAppStore((s) => s.exportJob);
  const uploadModalOpen = useAppStore((s) => s.uploadModalOpen);
  const pubgReplayCheck = useAppStore((s) => s.pubgReplayCheck);
  const pubgReplayModalOpen = useAppStore((s) => s.pubgReplayModalOpen);
  const closeConfirmOpen = useAppStore((s) => s.closeConfirmOpen);
  const closeConfirmActiveCount = useAppStore((s) => s.closeConfirmActiveCount);
  const closeConfirmPayload = useAppStore((s) => s.closeConfirmPayload);
  const toasts = useAppStore((s) => s.toasts);

  const bootstrap = useAppStore((s) => s.bootstrap);
  const selectClip = useAppStore((s) => s.selectClip);
  const setEventFilter = useAppStore((s) => s.setEventFilter);
  const setIsPlaying = useAppStore((s) => s.setIsPlaying);
  const setPlayheadMatchSec = useAppStore((s) => s.setPlayheadMatchSec);
  const setVolume = useAppStore((s) => s.setVolume);
  const setMuted = useAppStore((s) => s.setMuted);
  const setTimelineZoom = useAppStore((s) => s.setTimelineZoom);
  const toggleClipSelected = useAppStore((s) => s.toggleClipSelected);
  const updateClipTrim = useAppStore((s) => s.updateClipTrim);
  const toggleManualRecording = useAppStore((s) => s.toggleManualRecording);
  const setSettingsOpen = useAppStore((s) => s.setSettingsOpen);
  const checkPubgReplay = useAppStore((s) => s.checkPubgReplay);
  const setCloseConfirmOpen = useAppStore((s) => s.setCloseConfirmOpen);
  const confirmAppExit = useAppStore((s) => s.confirmAppExit);
  const dismissToast = useAppStore((s) => s.dismissToast);

  const [seekRequestSec, setSeekRequestSec] = useState<number | null>(null);
  const [forceExiting, setForceExiting] = useState(false);
  const [recheckingReplay, setRecheckingReplay] = useState(false);
  const toastTimersRef = useRef<Map<string, number>>(new Map());

  const activeMatch = useMemo(
    () => matches.find((m) => m.folder_name === activeMatchFolder) ?? matches[0] ?? null,
    [matches, activeMatchFolder],
  );

  const activeClip = useMemo(() => {
    if (!activeMatch) return null;
    return activeMatch.clips.find((c) => c.id === activeClipId) ?? activeMatch.clips[0] ?? null;
  }, [activeMatch, activeClipId]);

  // Initial bootstrap on mount
  useEffect(() => {
    void bootstrap();
  }, [bootstrap]);

  // Subscribe to Tauri backend real-time events
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    ipc
      .subscribeEvents({
        onObsStatus: (state) => {
          useAppStore.getState().handleObsStateChanged(state);
        },
        onPubgStatus: (evt) => {
          useAppStore.getState().setPubgRunning(evt.running);
        },
        onMatchProcessed: (manifest) => {
          const store = useAppStore.getState();
          store.handleMatchProcessed(manifest);
          store.pushToast(
            'success',
            `新对局粗剪完成：${manifest.map_name}（${manifest.clips.length} 段素材）`,
          );
        },
        onRoughCutStatus: (job) => {
          useAppStore.getState().handleRoughCutStatus(job);
        },
        onManualMark: () => {
          const store = useAppStore.getState();
          const hotkey = store.config?.manual_hotkey?.trim() || 'F8';
          store.pushToast('info', `已记录 ${hotkey} 手动标记，局后将自动保留片段`);
        },
        onExportProgress: (progress) => {
          useAppStore.getState().handleExportProgress(progress);
        },
        onExportFinished: (finished) => {
          useAppStore.getState().handleExportFinished(finished);
        },
        onUploadProgress: (progress) => {
          useAppStore.getState().handleUploadProgress(progress);
        },
        onUploadFinished: (finished) => {
          useAppStore.getState().handleUploadFinished(finished);
        },
        onPluginQr: (qr) => {
          useAppStore.getState().handlePluginQr(qr);
        },
        onUpdateAvailable: (result) => {
          useAppStore.getState().handleUpdateAvailable(result);
        },
        onUpdateProgress: (progress) => {
          useAppStore.getState().handleUpdateProgress(progress);
        },
        onPubgReplayAlert: (result) => {
          useAppStore.getState().handlePubgReplayAlert(result);
        },
        onGpuDiagnosticsUpdated: (diag) => {
          useAppStore.getState().handleGpuDiagnosticsUpdated(diag);
        },
        onCloseConfirmNeeded: (evt) => {
          useAppStore.getState().setCloseConfirmOpen(true, evt);
        },
        onWarning: (message) => {
          useAppStore.getState().pushToast('warning', message);
        },
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch((err) => {
        console.error('Failed to subscribe to backend events:', err);
      });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (!closeConfirmOpen) {
      setForceExiting(false);
    }
  }, [closeConfirmOpen]);

  useEffect(() => {
    if (!closeConfirmOpen || forceExiting) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        setCloseConfirmOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [closeConfirmOpen, forceExiting, setCloseConfirmOpen]);

  // Pause library video playback when switching away from library tab
  useEffect(() => {
    if (activeNav !== 'library') {
      setIsPlaying(false);
    }
  }, [activeNav, setIsPlaying]);

  // Clear pending seek when switching active match
  useEffect(() => {
    setSeekRequestSec(null);
  }, [activeMatchFolder]);

  // Auto-dismiss transient toasts while keeping errors visible until manually dismissed
  useEffect(() => {
    const activeIds = new Set(toasts.map((t) => t.id));
    for (const [id, timerId] of toastTimersRef.current.entries()) {
      if (!activeIds.has(id)) {
        window.clearTimeout(timerId);
        toastTimersRef.current.delete(id);
      }
    }

    for (const toast of toasts) {
      if (toastTimersRef.current.has(toast.id)) continue;
      if (toast.level === 'error') continue;
      const delayMs = toast.level === 'warning' ? 8000 : 4500;
      const timerId = window.setTimeout(() => {
        toastTimersRef.current.delete(toast.id);
        dismissToast(toast.id);
      }, delayMs);
      toastTimersRef.current.set(toast.id, timerId);
    }
  }, [toasts, dismissToast]);

  useEffect(() => {
    return () => {
      for (const timerId of toastTimersRef.current.values()) {
        window.clearTimeout(timerId);
      }
      toastTimersRef.current.clear();
    };
  }, []);

  const handleTogglePlay = useCallback(() => {
    if (!activeClip) return;
    if (!isPlaying) {
      const endMatchSec = activeClip.match_start_sec + activeClip.trim_end_sec;
      if (playheadMatchSec >= endMatchSec - 0.15) {
        const startMatchSec = activeClip.match_start_sec + activeClip.trim_start_sec;
        setPlayheadMatchSec(startMatchSec);
        setSeekRequestSec(activeClip.trim_start_sec);
      }
      setIsPlaying(true);
    } else {
      setIsPlaying(false);
    }
  }, [activeClip, isPlaying, playheadMatchSec, setIsPlaying, setPlayheadMatchSec]);

  // Global Space key shortcut for library play/pause
  useEffect(() => {
    if (
      activeNav !== 'library' ||
      settingsOpen ||
      exportJob !== null ||
      uploadModalOpen ||
      closeConfirmOpen ||
      pubgReplayModalOpen ||
      !activeClip
    ) {
      return;
    }

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.code !== 'Space' && e.key !== ' ') return;
      if (e.metaKey || e.ctrlKey || e.altKey) return;

      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.tagName === 'SELECT' ||
          target.tagName === 'BUTTON' ||
          target.tagName === 'A' ||
          target.getAttribute('role') === 'button' ||
          target.isContentEditable)
      ) {
        return;
      }

      e.preventDefault();
      handleTogglePlay();
    };

    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    activeNav,
    settingsOpen,
    exportJob,
    uploadModalOpen,
    closeConfirmOpen,
    pubgReplayModalOpen,
    activeClip,
    handleTogglePlay,
  ]);

  const handleSelectClip = useCallback(
    (clipId: string, seekMatchSec?: number) => {
      if (!activeMatch) return;
      const targetClip = activeMatch.clips.find((c) => c.id === clipId);
      selectClip(clipId, seekMatchSec);
      if (!targetClip) return;

      if (typeof seekMatchSec === 'number' && Number.isFinite(seekMatchSec)) {
        const localSec = Math.max(
          0,
          Math.min(targetClip.duration_sec, seekMatchSec - targetClip.match_start_sec),
        );
        setPlayheadMatchSec(targetClip.match_start_sec + localSec);
        setSeekRequestSec(localSec);
      } else {
        setPlayheadMatchSec(targetClip.match_start_sec + targetClip.trim_start_sec);
        setSeekRequestSec(targetClip.trim_start_sec);
      }
    },
    [activeMatch, selectClip, setPlayheadMatchSec],
  );

  const handleSeek = useCallback(
    (clipId: string, localSec: number, matchSec: number) => {
      if (!activeMatch) return;
      const targetClip = activeMatch.clips.find((c) => c.id === clipId);
      const clampedLocal = targetClip
        ? Math.max(0, Math.min(targetClip.duration_sec, localSec))
        : Math.max(0, localSec);
      const clampedMatch = targetClip
        ? targetClip.match_start_sec + clampedLocal
        : Math.max(0, matchSec);

      if (clipId !== activeClip?.id) {
        selectClip(clipId, clampedMatch);
      } else {
        setPlayheadMatchSec(clampedMatch);
      }
      setSeekRequestSec(clampedLocal);
    },
    [activeMatch, activeClip?.id, selectClip, setPlayheadMatchSec],
  );

  const handleLocalTimeUpdate = useCallback(
    (localSec: number) => {
      if (!activeClip) return;
      setPlayheadMatchSec(activeClip.match_start_sec + localSec);
      setSeekRequestSec((pending) => {
        if (pending === null) return null;
        return Math.abs(localSec - pending) <= 0.35 ? null : pending;
      });
    },
    [activeClip, setPlayheadMatchSec],
  );

  const handleClipEnded = useCallback(() => {
    if (!activeMatch || !activeClip) {
      setIsPlaying(false);
      return;
    }

    const nextClip = findNextPlayableClip(activeMatch.clips, activeClip.id, eventFilter);
    if (nextClip) {
      const nextMatchSec = nextClip.match_start_sec + nextClip.trim_start_sec;
      selectClip(nextClip.id, nextMatchSec);
      setPlayheadMatchSec(nextMatchSec);
      setSeekRequestSec(nextClip.trim_start_sec);
      setIsPlaying(true);
    } else {
      setIsPlaying(false);
    }
  }, [activeMatch, activeClip, eventFilter, selectClip, setPlayheadMatchSec, setIsPlaying]);

  const handleToggleSelectClip = useCallback(
    (clipId: string) => {
      if (!activeMatch) return;
      void toggleClipSelected(activeMatch.folder_name, clipId);
    },
    [activeMatch, toggleClipSelected],
  );

  const handleTrimChange = useCallback(
    (clipId: string, trimStartSec: number, trimEndSec: number) => {
      if (!activeMatch) return;
      void updateClipTrim(activeMatch.folder_name, clipId, trimStartSec, trimEndSec);

      if (activeClip && clipId === activeClip.id) {
        const currentLocal = playheadMatchSec - activeClip.match_start_sec;
        if (currentLocal < trimStartSec || currentLocal > trimEndSec) {
          const clampedLocal = Math.max(trimStartSec, Math.min(trimEndSec, currentLocal));
          setPlayheadMatchSec(activeClip.match_start_sec + clampedLocal);
          setSeekRequestSec(clampedLocal);
        }
      }
    },
    [activeMatch, activeClip, playheadMatchSec, updateClipTrim, setPlayheadMatchSec],
  );

  const handleResetActiveTrim = useCallback(() => {
    if (!activeMatch || !activeClip) return;
    void updateClipTrim(activeMatch.folder_name, activeClip.id, 0, activeClip.duration_sec);
  }, [activeMatch, activeClip, updateClipTrim]);

  const handleToggleMute = useCallback(() => {
    setMuted(!muted);
  }, [muted, setMuted]);

  const closeReason: 'exit' | 'update' =
    closeConfirmPayload?.reason === 'update' ? 'update' : 'exit';
  const isUpdateConfirm = closeReason === 'update';

  const activeWorkloads = useMemo(() => {
    const items: Array<{ key: string; label: string; detail: string }> = [];
    const payload = closeConfirmPayload;
    const uploadsCount =
      typeof payload?.active_uploads === 'number'
        ? payload.active_uploads
        : !payload?.is_recording &&
            !payload?.active_rough_cuts &&
            !payload?.active_export &&
            closeConfirmActiveCount > 0
          ? closeConfirmActiveCount
          : 0;

    if (uploadsCount > 0) {
      items.push({
        key: 'uploads',
        label: '后台上传',
        detail: `${uploadsCount} 个视频正在上传中（已导出的本地成片不会被删除）`,
      });
    }
    if (payload?.is_recording) {
      items.push({
        key: 'recording',
        label: '正在录屏',
        detail: 'OBS 正在录制，确认后将先优雅停录并保留当前缓存原片',
      });
    }
    if (payload?.active_rough_cuts) {
      items.push({
        key: 'rough_cuts',
        label: '正在粗剪',
        detail: '后台正在执行对局无损粗剪，中断后可在下次启动时一键重试',
      });
    }
    if (payload?.active_export) {
      items.push({
        key: 'export',
        label: '正在合成导出',
        detail: 'FFmpeg 正在导出 MP4 成片，确认后将取消当前导出任务',
      });
    }

    return items;
  }, [closeConfirmPayload, closeConfirmActiveCount]);

  const handleConfirmAppExit = useCallback(async () => {
    if (forceExiting) return;
    setForceExiting(true);
    try {
      await confirmAppExit(closeReason);
    } catch {
      setForceExiting(false);
    }
  }, [forceExiting, confirmAppExit, closeReason]);

  const handleRecheckPubgReplay = useCallback(async () => {
    if (recheckingReplay) return;
    setRecheckingReplay(true);
    try {
      await Promise.resolve(checkPubgReplay(false));
    } finally {
      setRecheckingReplay(false);
    }
  }, [recheckingReplay, checkPubgReplay]);

  const hotkey = config?.manual_hotkey?.trim() || 'F8';
  const isRecording = obsState.state === 'recording';

  return (
    <div className="h-screen w-screen overflow-hidden flex flex-col bg-[#0F1116] text-slate-100 select-none">
      <TopBar />

      <div className="flex-1 min-h-0 flex overflow-hidden">
        <LeftRail />

        <main className="flex-1 min-w-0 flex flex-col overflow-hidden bg-[#0F1116]">
          {pubgReplayCheck?.status === 'disabled_while_running' && (
            <div
              data-testid="pubg-replay-warning-banner"
              role="status"
              className="shrink-0 flex items-center justify-between gap-3 px-4 py-1.5 bg-[#F59E0B]/12 border-b border-[#F59E0B]/30 text-amber-200 text-xs"
            >
              <span className="min-w-0 truncate leading-relaxed">
                ⚠️ 检测到 PUBG 正在运行且回放录制已关闭，请在游戏内开启：
                <strong className="font-semibold text-amber-100">
                  设置 → 游戏玩法 → 功能 → 回放
                </strong>
              </span>
              <button
                type="button"
                disabled={recheckingReplay}
                onClick={() => void handleRecheckPubgReplay()}
                className="shrink-0 inline-flex items-center gap-1 rounded-md border border-[#F59E0B]/45 bg-[#F59E0B]/18 hover:bg-[#F59E0B]/30 px-2.5 py-0.5 text-[11px] font-semibold text-amber-100 transition-colors cursor-pointer disabled:opacity-50"
              >
                {recheckingReplay && (
                  <Loader2 className="w-3 h-3 animate-spin" aria-hidden="true" />
                )}
                重新检查
              </button>
            </div>
          )}

          {activeNav === 'library' && (
            <>
              <RoughCutQueuePanel />

              {!initialized && loading ? (
                <div className="flex-1 flex flex-col items-center justify-center gap-3 text-slate-400">
                  <Loader2 className="w-7 h-7 text-[#F5A623] animate-spin" aria-hidden="true" />
                  <span className="text-xs tracking-wide">正在加载本地素材库...</span>
                </div>
              ) : matches.length === 0 ? (
                <div className="flex-1 min-h-0 flex items-center justify-center p-8 overflow-y-auto">
                  <div className="relative max-w-2xl w-full flex flex-col items-center text-center">
                    <div
                      aria-hidden="true"
                      className="pointer-events-none absolute -top-12 w-72 h-72 rounded-full bg-[#F5A623]/[0.06] blur-3xl"
                    />

                    <div className="relative w-14 h-14 rounded-2xl bg-[#181B23] border border-[#F5A623]/30 shadow-[0_0_24px_rgba(245,166,35,0.12)] flex items-center justify-center mb-5">
                      <Film className="w-7 h-7 text-[#F5A623]" aria-hidden="true" />
                    </div>

                    <h1 className="text-lg font-semibold text-slate-100 tracking-tight mb-2">
                      等待 PUBG 对局自动录屏与粗剪
                    </h1>
                    <p className="text-[13px] text-slate-400 leading-relaxed max-w-lg mb-7">
                      启动绝地求生后，后台便携 OBS 将自动录屏并在每局结束时按击倒、击杀、被击倒与阵亡事件无损粗剪入库，随后自动清理大体积原片，零登录、纯离线运行。
                    </p>

                    <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 w-full mb-7 text-left">
                      <div className="rounded-xl bg-[#181B23] border border-white/[0.08] p-3.5">
                        <div className="flex items-center gap-2 text-[12px] font-semibold text-slate-200 mb-1.5">
                          <Crosshair className="w-3.5 h-3.5 text-[#F5A623]" aria-hidden="true" />
                          <span>自动抓取对局事件</span>
                        </div>
                        <p className="text-[11.5px] text-slate-400 leading-relaxed">
                          请确认 PUBG 游戏设置中已开启「回放录制」，局后自动生成整局稀疏时间轴。
                        </p>
                      </div>

                      <div className="rounded-xl bg-[#181B23] border border-white/[0.08] p-3.5">
                        <div className="flex items-center gap-2 text-[12px] font-semibold text-slate-200 mb-1.5">
                          <Pin className="w-3.5 h-3.5 text-[#F5A623]" aria-hidden="true" />
                          <span>全局 {hotkey} 手动标记</span>
                        </div>
                        <p className="text-[11.5px] text-slate-400 leading-relaxed">
                          街机、训练场或搞笑下饭瞬间可随时按 <kbd className="px-1 py-0.5 rounded bg-white/[0.06] text-slate-200 font-mono text-[10px]">{hotkey}</kbd> 手动打点，绝不漏录。
                        </p>
                      </div>

                      <div className="rounded-xl bg-[#181B23] border border-white/[0.08] p-3.5">
                        <div className="flex items-center gap-2 text-[12px] font-semibold text-slate-200 mb-1.5">
                          <Sparkles className="w-3.5 h-3.5 text-[#F5A623]" aria-hidden="true" />
                          <span>自定义水印与便携配置</span>
                        </div>
                        <p className="text-[11.5px] text-slate-400 leading-relaxed">
                          支持文字或透明 PNG 水印实时预览与硬件加速导出，配置随身携带即插即用。
                        </p>
                      </div>
                    </div>

                    <div className="flex flex-wrap items-center justify-center gap-3">
                      <button
                        type="button"
                        onClick={() => setSettingsOpen(true)}
                        className="inline-flex items-center gap-2 px-4 py-2 rounded-lg bg-[#F5A623] hover:bg-[#FFB84D] text-[#0F1116] text-[13px] font-semibold shadow-[0_0_20px_rgba(245,166,35,0.2)] transition-colors cursor-pointer"
                      >
                        <Settings className="w-4 h-4" aria-hidden="true" />
                        <span>打开设置</span>
                      </button>

                      <button
                        type="button"
                        onClick={() => void toggleManualRecording()}
                        className={[
                          'inline-flex items-center gap-2 px-4 py-2 rounded-lg border text-[13px] font-medium transition-colors cursor-pointer',
                          isRecording
                            ? 'bg-[#EF4444]/15 hover:bg-[#EF4444]/25 border-[#EF4444]/40 text-red-300'
                            : 'bg-[#181B23] hover:bg-[#202430] border-white/[0.1] text-slate-200',
                        ].join(' ')}
                      >
                        <Radio
                          className={`w-4 h-4 ${isRecording ? 'text-[#EF4444] animate-pulse' : 'text-[#22C55E]'}`}
                          aria-hidden="true"
                        />
                        <span>{isRecording ? '停止手动录制' : '手动开始录制'}</span>
                      </button>
                    </div>

                    {paths?.clips_dir && (
                      <p className="mt-5 text-[11px] font-mono text-slate-500 truncate max-w-full">
                        素材库目录：{paths.clips_dir}
                      </p>
                    )}
                  </div>
                </div>
              ) : (
                <>
                  <MatchStrip />

                  {activeMatch && (
                    <div className="flex-1 min-h-0 flex flex-col overflow-hidden">
                      <ClipActionBar />

                      <VideoStage
                        clip={activeClip}
                        matchFolder={activeMatch.folder_name}
                        clipsDir={paths?.clips_dir ?? null}
                        watermark={config?.watermark ?? null}
                        watermarkImagePath={paths?.watermark_image ?? null}
                        isPlaying={isPlaying}
                        volume={volume}
                        muted={muted}
                        seekRequestSec={seekRequestSec}
                        onPlayingChange={setIsPlaying}
                        onLocalTimeUpdate={handleLocalTimeUpdate}
                        onClipEnded={handleClipEnded}
                      />

                      <SparseTimeline
                        match={activeMatch}
                        activeClipId={activeClip?.id ?? null}
                        eventFilter={eventFilter}
                        isPlaying={isPlaying}
                        playheadMatchSec={playheadMatchSec}
                        volume={volume}
                        muted={muted}
                        zoom={timelineZoom}
                        onTogglePlay={handleTogglePlay}
                        onSelectClip={handleSelectClip}
                        onSeek={handleSeek}
                        onToggleSelectClip={handleToggleSelectClip}
                        onTrimChange={handleTrimChange}
                        onResetActiveTrim={handleResetActiveTrim}
                        onFilterChange={setEventFilter}
                        onVolumeChange={setVolume}
                        onToggleMute={handleToggleMute}
                        onZoomChange={setTimelineZoom}
                      />
                    </div>
                  )}
                </>
              )}
            </>
          )}

          {activeNav === 'montage' && (
            <div className="flex-1 min-h-0 flex flex-col overflow-hidden">
              <MontageView />
            </div>
          )}

          {activeNav === 'folders' && (
            <div className="flex-1 min-h-0 flex flex-col overflow-hidden">
              <FoldersView />
            </div>
          )}
        </main>
      </div>

      <SettingsModal isOpen={settingsOpen} onClose={() => setSettingsOpen(false)} />
      <ExportProgressModal />
      <UploadModal />
      <PubgReplayAlertModal />

      {/* Exit / Update confirmation guard modal when any background workload is active */}
      {closeConfirmOpen && (
        <div
          className="fixed inset-0 z-[60] flex items-center justify-center bg-black/75 backdrop-blur-sm p-4"
          role="dialog"
          aria-modal="true"
          aria-labelledby="close-confirm-modal-title"
          data-testid="close-confirm-modal"
        >
          <div className="w-full max-w-md rounded-xl border border-[#F5A623]/25 bg-[#14171F] shadow-2xl overflow-hidden text-slate-100">
            <div className="flex items-center justify-between border-b border-white/8 px-5 py-4">
              <div className="flex items-center gap-2.5 min-w-0">
                <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-[#F5A623]/30 bg-[#F5A623]/12 text-[#F5A623]">
                  <AlertTriangle className="h-4 w-4" aria-hidden="true" />
                </div>
                <h2
                  id="close-confirm-modal-title"
                  className="text-sm font-semibold tracking-wide text-slate-100 truncate"
                >
                  {isUpdateConfirm ? '更新前确认' : '退出确认'}
                </h2>
              </div>

              {!forceExiting && (
                <button
                  type="button"
                  onClick={() => setCloseConfirmOpen(false)}
                  aria-label="关闭确认弹窗"
                  className="rounded-md p-1 text-slate-400 hover:bg-white/5 hover:text-slate-200 transition-colors cursor-pointer"
                >
                  <X className="h-4 w-4" aria-hidden="true" />
                </button>
              )}
            </div>

            <div className="px-5 py-4 space-y-3">
              <p className="text-xs leading-relaxed text-slate-300">
                {isUpdateConfirm
                  ? '新版本已准备就绪，但当前仍有以下任务正在运行。确认停止这些任务并立即更新重启吗？'
                  : '当前仍有以下任务正在运行。确认停止这些任务并退出 PUBGAutoRec 吗？'}
              </p>

              {activeWorkloads.length > 0 ? (
                <ul className="space-y-2">
                  {activeWorkloads.map((item) => (
                    <li
                      key={item.key}
                      className="rounded-lg border border-white/8 bg-[#181B23] px-3 py-2 text-xs"
                    >
                      <div className="flex items-center gap-2 font-semibold text-amber-200">
                        <span
                          aria-hidden="true"
                          className="h-1.5 w-1.5 rounded-full bg-[#F5A623] shrink-0"
                        />
                        <span>{item.label}</span>
                      </div>
                      <p className="mt-1 text-[11px] leading-relaxed text-slate-400">
                        {item.detail}
                      </p>
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-xs text-slate-400">
                  当前仍有后台任务正在运行，确认中断并继续吗？
                </p>
              )}
            </div>

            <div className="flex items-center justify-end gap-2.5 border-t border-white/8 bg-[#0F1116]/60 px-5 py-3.5">
              <button
                type="button"
                disabled={forceExiting}
                onClick={() => setCloseConfirmOpen(false)}
                className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3.5 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] disabled:opacity-50 transition-colors cursor-pointer"
              >
                {isUpdateConfirm ? '稍后更新' : '继续运行'}
              </button>
              <button
                type="button"
                disabled={forceExiting}
                onClick={() => void handleConfirmAppExit()}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[#EF4444]/40 bg-[#EF4444]/15 px-3.5 py-1.5 text-xs font-semibold text-red-300 hover:bg-[#EF4444] hover:text-white disabled:opacity-60 transition-colors cursor-pointer"
              >
                {forceExiting && (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                )}
                {isUpdateConfirm ? '停止任务并更新重启' : '停止任务并退出'}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Dismissible floating toast notifications */}
      {toasts.length > 0 && (
        <div
          aria-live="polite"
          aria-label="系统通知"
          className="fixed top-[54px] right-4 z-50 flex flex-col gap-2 w-[340px] max-w-[calc(100vw-32px)] pointer-events-none"
        >
          {toasts.map((toast) => {
            const style = getToastStyle(toast.level);
            return (
              <div
                key={toast.id}
                role={toast.level === 'error' ? 'alert' : 'status'}
                className={[
                  'pointer-events-auto relative overflow-hidden flex items-start gap-2.5 pl-3.5 pr-2.5 py-2.5 rounded-lg bg-[#181B23]/95 backdrop-blur-md border shadow-[0_12px_32px_rgba(0,0,0,0.55)] text-slate-100',
                  style.border,
                ].join(' ')}
              >
                <span
                  aria-hidden="true"
                  className={`absolute left-0 top-0 bottom-0 w-[3px] ${style.accent}`}
                />
                <div className="pt-0.5">{style.icon}</div>
                <p className="flex-1 min-w-0 text-[12px] leading-relaxed text-slate-200 break-words">
                  {toast.message}
                </p>
                <button
                  type="button"
                  onClick={() => dismissToast(toast.id)}
                  aria-label="关闭通知"
                  className="p-0.5 rounded text-slate-500 hover:text-slate-200 hover:bg-white/[0.06] transition-colors cursor-pointer shrink-0"
                >
                  <X className="w-3.5 h-3.5" aria-hidden="true" />
                </button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export default App;
