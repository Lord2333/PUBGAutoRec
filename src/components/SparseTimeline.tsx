import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent, PointerEvent as ReactPointerEvent } from 'react';
import {
  Check,
  Crosshair,
  Minus,
  Pause,
  Pin,
  Play,
  Plus,
  Scissors,
  Skull,
  Target,
  Volume1,
  Volume2,
  VolumeX,
} from 'lucide-react';
import {
  clampTrimDrag,
  clipMatchesFilter,
  computeTicks,
  formatMatchClock,
  formatTickLabel,
  getEventLabel,
  matchTimeToPercent,
} from '@/lib/timelineMath';
import type { ClipEvent, EventFilter, MatchClip, MatchManifest } from '@/types/ipc';

export interface SparseTimelineProps {
  match: MatchManifest;
  activeClipId: string | null;
  eventFilter: EventFilter;
  isPlaying: boolean;
  playheadMatchSec: number;
  volume: number;
  muted: boolean;
  zoom: number;
  onTogglePlay: () => void;
  onSelectClip: (clipId: string, seekMatchSec?: number) => void;
  onSeek: (clipId: string, localSec: number, matchSec: number) => void;
  onToggleSelectClip: (clipId: string) => void;
  onTrimChange: (clipId: string, trimStartSec: number, trimEndSec: number) => void;
  onResetActiveTrim: () => void;
  onFilterChange: (filter: EventFilter) => void;
  onVolumeChange: (v: number) => void;
  onToggleMute: () => void;
  onZoomChange: (zoom: number) => void;
}

interface TrimDragState {
  clipId: string;
  handle: 'start' | 'end';
  trimStartSec: number;
  trimEndSec: number;
}

const FILTER_CHIPS: { value: EventFilter; label: string }[] = [
  { value: 'all', label: '全部' },
  { value: 'knockout', label: '击倒' },
  { value: 'kill', label: '击杀' },
  { value: 'knocked', label: '被击倒' },
  { value: 'death', label: '阵亡' },
  { value: 'manual', label: 'F8' },
];

function KnockedDownIcon({ className }: { className?: string }) {
  return (
    <svg
      viewBox="0 0 20 20"
      fill="none"
      className={className}
      aria-hidden="true"
    >
      <circle cx="14.5" cy="7.5" r="2.1" fill="currentColor" />
      <path
        d="M3.5 14.2L7.5 11.2L11.2 12.2L14.8 14.5M8.2 11.5L10.6 8.6L13.2 10.1"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function EventPinBadge({ event }: { event: ClipEvent }) {
  const title = `${getEventLabel(event.event_type)}${event.self_inflicted ? ' (自伤)' : ''} · ${formatMatchClock(event.match_time_sec)}`;

  switch (event.event_type) {
    case 'knockout':
      return (
        <span
          title={title}
          data-event-type="knockout"
          className="inline-flex items-center justify-center text-emerald-400 drop-shadow-[0_1px_4px_rgba(16,185,129,0.55)]"
        >
          <Crosshair className="w-3.5 h-3.5" />
        </span>
      );
    case 'kill':
      return (
        <span
          title={title}
          data-event-type="kill"
          className="inline-flex items-center justify-center text-cyan-400 drop-shadow-[0_1px_4px_rgba(34,211,238,0.55)]"
        >
          <Target className="w-3.5 h-3.5" />
        </span>
      );
    case 'knocked':
      return (
        <span
          title={title}
          data-event-type="knocked"
          className="inline-flex items-center justify-center text-amber-400 drop-shadow-[0_1px_4px_rgba(245,158,11,0.55)]"
        >
          <KnockedDownIcon className="w-4 h-4" />
        </span>
      );
    case 'death':
      return (
        <span
          title={title}
          data-event-type="death"
          className="inline-flex items-center justify-center text-red-500 drop-shadow-[0_1px_4px_rgba(239,68,68,0.6)]"
        >
          <Skull className="w-3.5 h-3.5" />
        </span>
      );
    case 'manual':
      return (
        <span
          title={title}
          data-event-type="manual"
          className="inline-flex items-center gap-0.5 text-sky-400 drop-shadow-[0_1px_4px_rgba(56,189,248,0.5)]"
        >
          <Pin className="w-3 h-3" />
          <span className="text-[10px] font-semibold tracking-tight leading-none">F8</span>
        </span>
      );
    default:
      return null;
  }
}

export function SparseTimeline({
  match,
  activeClipId,
  eventFilter,
  isPlaying,
  playheadMatchSec,
  volume,
  muted,
  zoom,
  onTogglePlay,
  onSelectClip,
  onSeek,
  onToggleSelectClip,
  onTrimChange,
  onResetActiveTrim,
  onFilterChange,
  onVolumeChange,
  onToggleMute,
  onZoomChange,
}: SparseTimelineProps) {
  const [dragState, setDragState] = useState<TrimDragState | null>(null);
  const clipElemRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const dragCleanupRef = useRef<(() => void) | null>(null);
  const suppressNextClickRef = useRef(false);

  const safeZoom = Number.isFinite(zoom) ? Math.max(1, Math.min(10, zoom)) : 1;
  const ticks = useMemo(
    () => computeTicks(match.match_duration_sec, safeZoom),
    [match.match_duration_sec, safeZoom],
  );
  const playheadPct = matchTimeToPercent(playheadMatchSec, match.match_duration_sec);

  // Clean up any active global pointer listeners on unmount
  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
    };
  }, []);

  const startTrimDrag = useCallback(
    (
      e: ReactPointerEvent<HTMLButtonElement>,
      clip: MatchClip,
      handle: 'start' | 'end',
    ) => {
      e.stopPropagation();
      e.preventDefault();

      const blockEl = clipElemRefs.current[clip.id];
      const rect = blockEl?.getBoundingClientRect();
      const width = rect && rect.width > 0 ? rect.width : 100;
      const left = rect ? rect.left : 0;

      dragCleanupRef.current?.();

      let latestTrim = {
        trim_start_sec: clip.trim_start_sec,
        trim_end_sec: clip.trim_end_sec,
      };

      setDragState({
        clipId: clip.id,
        handle,
        trimStartSec: latestTrim.trim_start_sec,
        trimEndSec: latestTrim.trim_end_sec,
      });

      const handlePointerMove = (moveEvent: PointerEvent) => {
        const ratio = (moveEvent.clientX - left) / width;
        const nextLocalSec = ratio * clip.duration_sec;
        latestTrim = clampTrimDrag(
          {
            ...clip,
            trim_start_sec: latestTrim.trim_start_sec,
            trim_end_sec: latestTrim.trim_end_sec,
          },
          handle,
          nextLocalSec,
          1.0,
        );
        setDragState({
          clipId: clip.id,
          handle,
          trimStartSec: latestTrim.trim_start_sec,
          trimEndSec: latestTrim.trim_end_sec,
        });
      };

      const finishDrag = () => {
        window.removeEventListener('pointermove', handlePointerMove);
        window.removeEventListener('pointerup', finishDrag);
        window.removeEventListener('pointercancel', finishDrag);
        dragCleanupRef.current = null;
        suppressNextClickRef.current = true;
        window.setTimeout(() => {
          suppressNextClickRef.current = false;
        }, 0);
        setDragState(null);
        onTrimChange(clip.id, latestTrim.trim_start_sec, latestTrim.trim_end_sec);
      };

      window.addEventListener('pointermove', handlePointerMove);
      window.addEventListener('pointerup', finishDrag);
      window.addEventListener('pointercancel', finishDrag);
      dragCleanupRef.current = () => {
        window.removeEventListener('pointermove', handlePointerMove);
        window.removeEventListener('pointerup', finishDrag);
        window.removeEventListener('pointercancel', finishDrag);
      };
    },
    [onTrimChange],
  );

  const handleTrimKeyDown = (
    e: KeyboardEvent<HTMLButtonElement>,
    clip: MatchClip,
    handle: 'start' | 'end',
  ) => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') {
      return;
    }
    e.stopPropagation();
    e.preventDefault();
    const delta = e.key === 'ArrowRight' ? 0.5 : -0.5;
    const base = handle === 'start' ? clip.trim_start_sec : clip.trim_end_sec;
    const next = clampTrimDrag(clip, handle, base + delta, 1.0);
    onTrimChange(clip.id, next.trim_start_sec, next.trim_end_sec);
  };

  const handleClipClick = (e: MouseEvent<HTMLDivElement>, clip: MatchClip) => {
    e.stopPropagation();
    if (suppressNextClickRef.current) {
      return;
    }

    const rect = e.currentTarget.getBoundingClientRect();
    const hasLayoutWidth = rect.width > 0;
    const rawLocalSec = hasLayoutWidth
      ? ((e.clientX - rect.left) / rect.width) * clip.duration_sec
      : clip.trim_start_sec;
    const clampedLocalSec = Math.max(
      clip.trim_start_sec,
      Math.min(clip.trim_end_sec, rawLocalSec),
    );
    const matchSec = clip.match_start_sec + clampedLocalSec;

    if (clip.id !== activeClipId) {
      if (hasLayoutWidth) {
        onSelectClip(clip.id, matchSec);
      } else {
        onSelectClip(clip.id);
      }
      return;
    }

    onSeek(clip.id, clampedLocalSec, matchSec);
  };

  const VolumeIcon = muted || volume <= 0 ? VolumeX : volume < 0.5 ? Volume1 : Volume2;

  return (
    <section
      aria-label="整局稀疏时间轴"
      className="shrink-0 bg-[#14171F] border-t border-white/[0.07] select-none"
      data-testid="sparse-timeline"
    >
      {/* Top Controls Bar */}
      <div className="flex h-10 items-center justify-between gap-3 px-4 border-b border-white/[0.05]">
        {/* Left: Play/Pause, Match Clock, Event Filter Chips */}
        <div className="flex items-center gap-3 min-w-0">
          <button
            type="button"
            onClick={onTogglePlay}
            aria-label={isPlaying ? '暂停' : '播放'}
            title={isPlaying ? '暂停 (Space)' : '播放 (Space)'}
            className="flex h-7 w-7 items-center justify-center rounded-md text-slate-200 hover:bg-white/10 hover:text-white transition"
          >
            {isPlaying ? (
              <Pause className="w-4 h-4 fill-current" />
            ) : (
              <Play className="w-4 h-4 fill-current translate-x-[1px]" />
            )}
          </button>

          <div
            className="text-xs font-mono tabular-nums tracking-tight whitespace-nowrap"
            data-testid="timeline-clock"
          >
            <span className="text-slate-100 font-medium">
              {formatMatchClock(playheadMatchSec)}
            </span>
            <span className="text-slate-500">
              {' / '}
              {formatMatchClock(match.match_duration_sec)}
            </span>
          </div>

          <div className="h-3.5 w-px bg-white/10" />

          <div
            role="group"
            aria-label="事件筛选"
            className="flex items-center gap-1 overflow-x-auto"
          >
            {FILTER_CHIPS.map((chip) => {
              const active = eventFilter === chip.value;
              return (
                <button
                  key={chip.value}
                  type="button"
                  aria-pressed={active}
                  data-testid={`filter-chip-${chip.value}`}
                  onClick={() => onFilterChange(chip.value)}
                  className={`px-2 py-0.5 rounded text-[11px] font-medium transition border whitespace-nowrap ${
                    active
                      ? 'bg-[#2A3040] text-white border-[#F5A623]/60 shadow-[0_0_8px_rgba(245,166,35,0.16)]'
                      : 'bg-[#191D27] text-slate-400 border-white/[0.06] hover:text-slate-200 hover:border-white/15'
                  }`}
                >
                  {chip.label}
                </button>
              );
            })}
          </div>
        </div>

        {/* Right: Volume, Reset Trim, Zoom Slider */}
        <div className="flex items-center gap-3 shrink-0">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={onToggleMute}
              aria-label={muted ? '取消静音' : '静音'}
              title={muted ? '取消静音' : '静音'}
              className="flex h-7 w-7 items-center justify-center rounded-md text-slate-300 hover:bg-white/10 hover:text-white transition"
            >
              <VolumeIcon className="w-4 h-4" />
            </button>
            <input
              type="range"
              min={0}
              max={1}
              step={0.05}
              value={muted ? 0 : volume}
              aria-label="音量"
              onChange={(e) => onVolumeChange(Number(e.target.value))}
              className="w-16"
            />
          </div>

          <button
            type="button"
            onClick={onResetActiveTrim}
            disabled={!activeClipId}
            aria-label="重置当前片段裁剪"
            title="重置当前片段裁剪为完整粗剪范围"
            className="flex h-7 w-7 items-center justify-center rounded-md text-slate-300 hover:bg-white/10 hover:text-[#F5A623] transition disabled:opacity-35 disabled:hover:bg-transparent disabled:hover:text-slate-300"
          >
            <Scissors className="w-4 h-4" />
          </button>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => onZoomChange(Math.max(1, Math.round((safeZoom - 1) * 10) / 10))}
              disabled={safeZoom <= 1}
              aria-label="缩小时间轴"
              className="flex h-6 w-6 items-center justify-center rounded text-slate-400 hover:bg-white/10 hover:text-white transition disabled:opacity-35"
            >
              <Minus className="w-3.5 h-3.5" />
            </button>
            <input
              type="range"
              min={1}
              max={10}
              step={0.5}
              value={safeZoom}
              aria-label="时间轴缩放"
              onChange={(e) => onZoomChange(Number(e.target.value))}
              className="w-20"
            />
            <button
              type="button"
              onClick={() => onZoomChange(Math.min(10, Math.round((safeZoom + 1) * 10) / 10))}
              disabled={safeZoom >= 10}
              aria-label="放大时间轴"
              className="flex h-6 w-6 items-center justify-center rounded text-slate-400 hover:bg-white/10 hover:text-white transition disabled:opacity-35"
            >
              <Plus className="w-3.5 h-3.5" />
            </button>
            <span className="w-7 text-right text-[11px] font-mono tabular-nums text-slate-400">
              {safeZoom % 1 === 0 ? `${safeZoom}x` : `${safeZoom.toFixed(1)}x`}
            </span>
          </div>
        </div>
      </div>

      {/* Scrollable Sparse Track & Time Ruler */}
      <div className="overflow-x-auto overflow-y-hidden px-4 pt-2.5 pb-2">
        <div
          className="relative min-w-full"
          style={{ width: `${safeZoom * 100}%` }}
          data-testid="timeline-zoom-canvas"
        >
          {/* Unplayable Blackened Empty Track (NEVER interactive) */}
          <div
            data-testid="empty-track"
            className="relative h-11 w-full rounded-lg bg-[#090A0E] border border-white/[0.06]"
          >
            {match.clips.map((clip) => {
              const isActive = clip.id === activeClipId;
              const isMatched = clipMatchesFilter(clip, eventFilter);

              const leftPct = matchTimeToPercent(
                clip.match_start_sec,
                match.match_duration_sec,
              );
              const rightPct = matchTimeToPercent(
                clip.match_end_sec,
                match.match_duration_sec,
              );
              const widthPct = Math.max(0.5, rightPct - leftPct);

              const effectiveTrimStart =
                dragState && dragState.clipId === clip.id
                  ? dragState.trimStartSec
                  : clip.trim_start_sec;
              const effectiveTrimEnd =
                dragState && dragState.clipId === clip.id
                  ? dragState.trimEndSec
                  : clip.trim_end_sec;

              const trimStartPct =
                clip.duration_sec > 0
                  ? Math.max(0, Math.min(100, (effectiveTrimStart / clip.duration_sec) * 100))
                  : 0;
              const trimEndPct =
                clip.duration_sec > 0
                  ? Math.max(0, Math.min(100, (effectiveTrimEnd / clip.duration_sec) * 100))
                  : 100;

              return (
                <div
                  key={clip.id}
                  ref={(el) => {
                    clipElemRefs.current[clip.id] = el;
                  }}
                  data-testid={`clip-block-${clip.id}`}
                  data-active={isActive ? 'true' : 'false'}
                  data-dimmed={isMatched ? 'false' : 'true'}
                  onClick={(e) => handleClipClick(e, clip)}
                  style={{
                    left: `${leftPct}%`,
                    width: `${widthPct}%`,
                    minWidth: '42px',
                  }}
                  className={`absolute top-0 bottom-0 rounded-md cursor-pointer transition-colors ${
                    isActive
                      ? 'bg-[#262C3D] border border-[#F5A623]/90 shadow-[0_0_14px_rgba(245,166,35,0.28)] z-20'
                      : 'bg-[#202430] border border-white/15 hover:bg-[#272C3B] hover:border-white/25 z-10'
                  } ${!isMatched ? 'opacity-35' : 'opacity-100'}`}
                >
                  {/* Shaded trimmed-out outer rough-cut regions */}
                  {trimStartPct > 0.5 && (
                    <div
                      data-testid={`trim-mask-left-${clip.id}`}
                      className="pointer-events-none absolute top-0 bottom-0 left-0 rounded-l-[5px] bg-black/55"
                      style={{ width: `${trimStartPct}%` }}
                    />
                  )}
                  {trimEndPct < 99.5 && (
                    <div
                      data-testid={`trim-mask-right-${clip.id}`}
                      className="pointer-events-none absolute top-0 bottom-0 right-0 rounded-r-[5px] bg-black/55"
                      style={{ width: `${Math.max(0, 100 - trimEndPct)}%` }}
                    />
                  )}

                  {/* Active clip trimmed-window top & bottom amber highlight bars */}
                  {isActive && (
                    <div
                      className="pointer-events-none absolute top-0 bottom-0 border-y-2 border-[#F5A623]"
                      style={{
                        left: `${trimStartPct}%`,
                        width: `${Math.max(0, trimEndPct - trimStartPct)}%`,
                      }}
                    />
                  )}

                  {/* Clip Export Selection Checkbox */}
                  <label
                    onClick={(e) => e.stopPropagation()}
                    onPointerDown={(e) => e.stopPropagation()}
                    className="absolute top-1.5 left-1.5 z-25 flex h-4 w-4 items-center justify-center cursor-pointer"
                    title={clip.selected ? '取消选中导出' : '选中参与导出'}
                  >
                    <input
                      type="checkbox"
                      data-testid={`clip-checkbox-${clip.id}`}
                      checked={clip.selected}
                      aria-label={`勾选片段 ${clip.id}`}
                      onClick={(e) => e.stopPropagation()}
                      onPointerDown={(e) => e.stopPropagation()}
                      onChange={() => onToggleSelectClip(clip.id)}
                      className="peer sr-only"
                    />
                    <span
                      className={`flex h-3.5 w-3.5 items-center justify-center rounded-[3px] border transition ${
                        clip.selected
                          ? 'bg-[#F5A623] border-[#F5A623] text-[#0F1116]'
                          : 'bg-[#12151E]/90 border-slate-500/70 text-transparent hover:border-slate-300'
                      }`}
                    >
                      <Check className="w-2.5 h-2.5 stroke-[3]" />
                    </span>
                  </label>

                  {/* Event Pins Positioned by offset_in_clip_sec */}
                  <div className="pointer-events-none absolute inset-0 overflow-hidden">
                    {clip.events.map((ev) => {
                      const rawPct =
                        clip.duration_sec > 0
                          ? (ev.offset_in_clip_sec / clip.duration_sec) * 100
                          : 50;
                      const pinPct = Math.max(20, Math.min(86, rawPct));
                      return (
                        <div
                          key={ev.id}
                          style={{ left: `${pinPct}%` }}
                          className="absolute top-1/2 -translate-x-1/2 -translate-y-1/2"
                        >
                          <EventPinBadge event={ev} />
                        </div>
                      );
                    })}
                  </div>

                  {/* Active Clip Amber Pointer-Draggable Trim Handles */}
                  {isActive && (
                    <>
                      <button
                        type="button"
                        data-testid={`trim-handle-start-${clip.id}`}
                        aria-label={`调整 ${clip.id} 起点`}
                        onClick={(e) => e.stopPropagation()}
                        onPointerDown={(e) => startTrimDrag(e, clip, 'start')}
                        onKeyDown={(e) => handleTrimKeyDown(e, clip, 'start')}
                        style={{ left: `${trimStartPct}%` }}
                        className="absolute -top-[2px] -bottom-[2px] -translate-x-1/2 z-30 flex w-2.5 items-center justify-center rounded-[3px] bg-[#F5A623] hover:bg-[#FFB84D] shadow-[0_0_8px_rgba(245,166,35,0.5)] cursor-ew-resize touch-none"
                      >
                        <span className="h-4 w-[2px] rounded-full bg-[#0F1116]/75" />
                      </button>
                      <button
                        type="button"
                        data-testid={`trim-handle-end-${clip.id}`}
                        aria-label={`调整 ${clip.id} 终点`}
                        onClick={(e) => e.stopPropagation()}
                        onPointerDown={(e) => startTrimDrag(e, clip, 'end')}
                        onKeyDown={(e) => handleTrimKeyDown(e, clip, 'end')}
                        style={{ left: `${trimEndPct}%` }}
                        className="absolute -top-[2px] -bottom-[2px] -translate-x-1/2 z-30 flex w-2.5 items-center justify-center rounded-[3px] bg-[#F5A623] hover:bg-[#FFB84D] shadow-[0_0_8px_rgba(245,166,35,0.5)] cursor-ew-resize touch-none"
                      >
                        <span className="h-4 w-[2px] rounded-full bg-[#0F1116]/75" />
                      </button>
                    </>
                  )}
                </div>
              );
            })}

            {/* Crisp White Vertical Playhead Line */}
            <div
              data-testid="playhead-line"
              style={{ left: `${playheadPct}%` }}
              className="pointer-events-none absolute -top-1 -bottom-1 w-[2px] -translate-x-1/2 bg-white shadow-[0_0_8px_rgba(255,255,255,0.75)] z-40"
            >
              <div className="absolute -top-1 left-1/2 -translate-x-1/2 h-2 w-2 rounded-full bg-white shadow" />
            </div>
          </div>

          {/* Bottom Time Ruler */}
          <div
            data-testid="timeline-ruler"
            className="relative h-5 mt-1.5"
          >
            {ticks.map((tickSec) => {
              const pct = matchTimeToPercent(tickSec, match.match_duration_sec);
              const isStart = tickSec === 0;
              const isNearEnd = pct > 96;
              return (
                <span
                  key={tickSec}
                  style={{ left: `${pct}%` }}
                  className={`absolute top-0 text-[11px] font-mono tabular-nums text-slate-500 whitespace-nowrap ${
                    isStart
                      ? 'translate-x-0'
                      : isNearEnd
                        ? '-translate-x-full'
                        : '-translate-x-1/2'
                  }`}
                >
                  {formatTickLabel(tickSec)}
                </span>
              );
            })}
          </div>
        </div>
      </div>
    </section>
  );
}
