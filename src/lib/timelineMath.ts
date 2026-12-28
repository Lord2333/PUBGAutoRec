import type { EventFilter, EventType, MatchClip } from '@/types/ipc';

export type { EventFilter };

const TICK_STEPS_SEC = [5, 10, 15, 30, 60, 120, 180, 300, 600, 900, 1800];

const EVENT_TYPE_LABELS: Record<EventType, string> = {
  knockout: '击倒',
  kill: '击杀',
  knocked: '被击倒',
  death: '阵亡',
  manual: '手动标记',
};

function clamp(value: number, min: number, max: number): number {
  if (value < min) return min;
  if (value > max) return max;
  return value;
}

/**
 * Convert a match-timeline timestamp (seconds) to a [0, 100] percentage.
 */
export function matchTimeToPercent(sec: number, matchDurationSec: number): number {
  if (!Number.isFinite(sec) || !Number.isFinite(matchDurationSec) || matchDurationSec <= 0) {
    return 0;
  }
  return clamp((sec / matchDurationSec) * 100, 0, 100);
}

/**
 * Convert a [0, 100] timeline percentage back to match-timeline seconds.
 */
export function percentToMatchTime(pct: number, matchDurationSec: number): number {
  if (!Number.isFinite(pct) || !Number.isFinite(matchDurationSec) || matchDurationSec <= 0) {
    return 0;
  }
  return (clamp(pct, 0, 100) / 100) * matchDurationSec;
}

/**
 * Check whether a clip contains at least one event matching the active filter.
 */
export function clipMatchesFilter(clip: MatchClip, filter: EventFilter): boolean {
  if (filter === 'all') {
    return true;
  }
  return clip.events.some((event) => event.event_type === filter);
}

/**
 * Find the clip covering `matchSec`, or `null` if `matchSec` falls in an unrecorded empty zone.
 */
export function findClipAtMatchTime(clips: MatchClip[], matchSec: number): MatchClip | null {
  if (!Number.isFinite(matchSec)) {
    return null;
  }
  for (const clip of clips) {
    if (matchSec >= clip.match_start_sec && matchSec <= clip.match_end_sec) {
      return clip;
    }
  }
  return null;
}

/**
 * Find the next playable clip after `currentClipId` (in match chronological order)
 * that satisfies `filter`, or `null` when no subsequent matching clip exists.
 */
export function findNextPlayableClip(
  clips: MatchClip[],
  currentClipId: string,
  filter: EventFilter,
): MatchClip | null {
  if (clips.length === 0) {
    return null;
  }
  const ordered = [...clips].sort((a, b) => a.match_start_sec - b.match_start_sec);
  const currentIndex = ordered.findIndex((clip) => clip.id === currentClipId);
  if (currentIndex === -1) {
    return null;
  }
  for (let i = currentIndex + 1; i < ordered.length; i += 1) {
    if (clipMatchesFilter(ordered[i], filter)) {
      return ordered[i];
    }
  }
  return null;
}

/**
 * Clamp a pointer-dragged trim handle update so that:
 *   0 <= trim_start_sec <= trim_end_sec - minLenSec <= duration_sec
 */
export function clampTrimDrag(
  clip: MatchClip,
  handle: 'start' | 'end',
  nextLocalSec: number,
  minLenSec = 1.0,
): { trim_start_sec: number; trim_end_sec: number } {
  const duration = Number.isFinite(clip.duration_sec) ? Math.max(0, clip.duration_sec) : 0;
  const safeMinLen = Math.min(
    Number.isFinite(minLenSec) ? Math.max(0, minLenSec) : 1.0,
    duration,
  );

  const curEnd = clamp(
    Number.isFinite(clip.trim_end_sec) ? clip.trim_end_sec : duration,
    safeMinLen,
    duration,
  );
  const curStart = clamp(
    Number.isFinite(clip.trim_start_sec) ? clip.trim_start_sec : 0,
    0,
    Math.max(0, curEnd - safeMinLen),
  );

  const candidate = Number.isFinite(nextLocalSec)
    ? nextLocalSec
    : handle === 'start'
      ? curStart
      : curEnd;

  if (handle === 'start') {
    const trimStart = clamp(candidate, 0, Math.max(0, curEnd - safeMinLen));
    return {
      trim_start_sec: trimStart,
      trim_end_sec: curEnd,
    };
  }

  const trimEnd = clamp(candidate, Math.min(duration, curStart + safeMinLen), duration);
  return {
    trim_start_sec: curStart,
    trim_end_sec: trimEnd,
  };
}

/**
 * Compute adaptive ruler tick timestamps (seconds) across `[0, matchDurationSec]`
 * for a given zoom factor (`1x`–`10x`).
 */
export function computeTicks(matchDurationSec: number, zoom: number): number[] {
  if (!Number.isFinite(matchDurationSec) || matchDurationSec <= 0) {
    return [0];
  }
  const safeZoom = Number.isFinite(zoom) ? Math.max(1, zoom) : 1;
  const visibleDurationSec = matchDurationSec / safeZoom;

  let step = TICK_STEPS_SEC[TICK_STEPS_SEC.length - 1];
  for (const candidate of TICK_STEPS_SEC) {
    if (visibleDurationSec / candidate <= 8) {
      step = candidate;
      break;
    }
  }

  const ticks: number[] = [];
  for (let t = 0; t <= matchDurationSec + 1e-6; t += step) {
    ticks.push(Math.round(t));
  }
  return ticks;
}

/**
 * Format seconds as `MM:SS`, clamping negative or invalid values to `00:00`.
 */
export function formatMatchClock(sec: number): string {
  if (!Number.isFinite(sec) || sec <= 0) {
    return '00:00';
  }
  const totalSeconds = Math.floor(sec);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}

/**
 * Format a ruler tick timestamp compactly (`0m`, `5m`, or `0:30` for sub-minute ticks).
 */
export function formatTickLabel(sec: number): string {
  if (!Number.isFinite(sec) || sec <= 0) {
    return '0m';
  }
  const whole = Math.round(sec);
  if (whole % 60 === 0) {
    return `${Math.floor(whole / 60)}m`;
  }
  const minutes = Math.floor(whole / 60);
  const seconds = whole % 60;
  return `${minutes}:${String(seconds).padStart(2, '0')}`;
}

export function getEventLabel(eventType: EventType): string {
  return EVENT_TYPE_LABELS[eventType] ?? eventType;
}

/**
 * Build a concise Chinese label for a clip's unique event types in chronological order,
 * e.g. `击倒 + 击杀`.
 */
export function formatClipEventTitle(clip: MatchClip): string {
  if (!clip.events || clip.events.length === 0) {
    return clip.id;
  }
  const seen = new Set<EventType>();
  const labels: string[] = [];
  for (const ev of clip.events) {
    if (!seen.has(ev.event_type)) {
      seen.add(ev.event_type);
      labels.push(getEventLabel(ev.event_type));
    }
  }
  return labels.join(' + ');
}
