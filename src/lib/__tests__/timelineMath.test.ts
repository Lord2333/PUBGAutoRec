import { describe, expect, it } from 'vitest';
import type { MatchClip } from '@/types/ipc';
import {
  clampTrimDrag,
  clipMatchesFilter,
  computeTicks,
  findClipAtMatchTime,
  findNextPlayableClip,
  formatClipEventTitle,
  formatMatchClock,
  formatTickLabel,
  matchTimeToPercent,
  percentToMatchTime,
} from '@/lib/timelineMath';

function makeClip(overrides: Partial<MatchClip> & { id: string }): MatchClip {
  return {
    file: `${overrides.id}.mp4`,
    match_start_sec: 10,
    match_end_sec: 50,
    duration_sec: 40,
    trim_start_sec: 5,
    trim_end_sec: 35,
    selected: true,
    favorite: false,
    events: [],
    ...overrides,
  };
}

describe('timelineMath', () => {
  describe('matchTimeToPercent and percentToMatchTime', () => {
    it('converts match seconds to percentage and back accurately', () => {
      expect(matchTimeToPercent(830, 1660)).toBeCloseTo(50, 5);
      expect(percentToMatchTime(50, 1660)).toBeCloseTo(830, 5);
      expect(matchTimeToPercent(0, 1660)).toBe(0);
      expect(matchTimeToPercent(1660, 1660)).toBe(100);
    });

    it('clamps out-of-bounds and handles invalid durations safely', () => {
      expect(matchTimeToPercent(-10, 100)).toBe(0);
      expect(matchTimeToPercent(150, 100)).toBe(100);
      expect(matchTimeToPercent(10, 0)).toBe(0);
      expect(matchTimeToPercent(10, -50)).toBe(0);
      expect(percentToMatchTime(-20, 100)).toBe(0);
      expect(percentToMatchTime(140, 100)).toBe(100);
      expect(percentToMatchTime(50, 0)).toBe(0);
    });
  });

  describe('findClipAtMatchTime', () => {
    const clips: MatchClip[] = [
      makeClip({
        id: 'clip_01',
        match_start_sec: 10,
        match_end_sec: 50,
        duration_sec: 40,
      }),
      makeClip({
        id: 'clip_02',
        match_start_sec: 200,
        match_end_sec: 260,
        duration_sec: 60,
      }),
    ];

    it('returns null inside blackened empty zones', () => {
      expect(findClipAtMatchTime(clips, 0)).toBeNull();
      expect(findClipAtMatchTime(clips, 9.9)).toBeNull();
      expect(findClipAtMatchTime(clips, 100)).toBeNull();
      expect(findClipAtMatchTime(clips, 199.9)).toBeNull();
      expect(findClipAtMatchTime(clips, 300)).toBeNull();
    });

    it('returns the matching clip inside clip intervals and at boundaries', () => {
      expect(findClipAtMatchTime(clips, 10)?.id).toBe('clip_01');
      expect(findClipAtMatchTime(clips, 32)?.id).toBe('clip_01');
      expect(findClipAtMatchTime(clips, 200)?.id).toBe('clip_02');
      expect(findClipAtMatchTime(clips, 230)?.id).toBe('clip_02');
      expect(findClipAtMatchTime(clips, 260)?.id).toBe('clip_02');
    });
  });

  describe('clipMatchesFilter and findNextPlayableClip', () => {
    const clips: MatchClip[] = [
      makeClip({
        id: 'clip_01',
        match_start_sec: 100,
        match_end_sec: 150,
        duration_sec: 50,
        events: [
          {
            id: 'e1',
            event_type: 'knockout',
            match_time_sec: 120,
            offset_in_clip_sec: 20,
            actor: 'PlayerA',
            target: 'Enemy1',
            self_inflicted: false,
          },
        ],
      }),
      makeClip({
        id: 'clip_02',
        match_start_sec: 400,
        match_end_sec: 440,
        duration_sec: 40,
        events: [
          {
            id: 'e2',
            event_type: 'manual',
            match_time_sec: 425,
            offset_in_clip_sec: 25,
            actor: 'PlayerA',
            target: '',
            self_inflicted: false,
          },
        ],
      }),
      makeClip({
        id: 'clip_03',
        match_start_sec: 900,
        match_end_sec: 950,
        duration_sec: 50,
        events: [
          {
            id: 'e3',
            event_type: 'knockout',
            match_time_sec: 920,
            offset_in_clip_sec: 20,
            actor: 'PlayerA',
            target: 'Enemy2',
            self_inflicted: false,
          },
          {
            id: 'e4',
            event_type: 'kill',
            match_time_sec: 935,
            offset_in_clip_sec: 35,
            actor: 'PlayerA',
            target: 'Enemy2',
            self_inflicted: false,
          },
        ],
      }),
    ];

    it('matches clips according to EventFilter', () => {
      expect(clipMatchesFilter(clips[0], 'all')).toBe(true);
      expect(clipMatchesFilter(clips[0], 'knockout')).toBe(true);
      expect(clipMatchesFilter(clips[0], 'kill')).toBe(false);
      expect(clipMatchesFilter(clips[1], 'manual')).toBe(true);
      expect(clipMatchesFilter(clips[2], 'kill')).toBe(true);
    });

    it('skips clips excluded by eventFilter and returns null after the last clip', () => {
      expect(findNextPlayableClip(clips, 'clip_01', 'all')?.id).toBe('clip_02');
      expect(findNextPlayableClip(clips, 'clip_01', 'knockout')?.id).toBe('clip_03');
      expect(findNextPlayableClip(clips, 'clip_01', 'death')).toBeNull();
      expect(findNextPlayableClip(clips, 'clip_03', 'all')).toBeNull();
      expect(findNextPlayableClip(clips, 'missing', 'all')).toBeNull();
    });
  });

  describe('clampTrimDrag', () => {
    const clip = makeClip({
      id: 'clip_01',
      duration_sec: 58,
      trim_start_sec: 15,
      trim_end_sec: 53,
    });

    it('enforces 0 <= trim_start <= trim_end - 1.0 when dragging start handle', () => {
      expect(clampTrimDrag(clip, 'start', -12)).toEqual({
        trim_start_sec: 0,
        trim_end_sec: 53,
      });
      expect(clampTrimDrag(clip, 'start', 20)).toEqual({
        trim_start_sec: 20,
        trim_end_sec: 53,
      });
      expect(clampTrimDrag(clip, 'start', 52.7)).toEqual({
        trim_start_sec: 52,
        trim_end_sec: 53,
      });
      expect(clampTrimDrag(clip, 'start', 70)).toEqual({
        trim_start_sec: 52,
        trim_end_sec: 53,
      });
    });

    it('enforces trim_start + 1.0 <= trim_end <= duration_sec when dragging end handle', () => {
      expect(clampTrimDrag(clip, 'end', 15.2)).toEqual({
        trim_start_sec: 15,
        trim_end_sec: 16,
      });
      expect(clampTrimDrag(clip, 'end', 0)).toEqual({
        trim_start_sec: 15,
        trim_end_sec: 16,
      });
      expect(clampTrimDrag(clip, 'end', 44)).toEqual({
        trim_start_sec: 15,
        trim_end_sec: 44,
      });
      expect(clampTrimDrag(clip, 'end', 999)).toEqual({
        trim_start_sec: 15,
        trim_end_sec: 58,
      });
    });

    it('respects custom minLenSec', () => {
      expect(clampTrimDrag(clip, 'start', 51, 3.0)).toEqual({
        trim_start_sec: 50,
        trim_end_sec: 53,
      });
      expect(clampTrimDrag(clip, 'end', 16, 3.0)).toEqual({
        trim_start_sec: 15,
        trim_end_sec: 18,
      });
    });
  });

  describe('computeTicks and clock formatters', () => {
    it('generates clean 5-minute ticks for a 1660s match at 1x zoom and denser ticks when zoomed', () => {
      const ticks1x = computeTicks(1660, 1);
      expect(ticks1x).toEqual([0, 300, 600, 900, 1200, 1500]);

      const ticks5x = computeTicks(1660, 5);
      expect(ticks5x.length).toBeGreaterThan(ticks1x.length);
      expect(ticks5x[0]).toBe(0);
      expect(ticks5x[ticks5x.length - 1]).toBeLessThanOrEqual(1660);

      expect(computeTicks(0, 1)).toEqual([0]);
    });

    it('formats MM:SS clocks and clamps negatives to 00:00', () => {
      expect(formatMatchClock(-42)).toBe('00:00');
      expect(formatMatchClock(0)).toBe('00:00');
      expect(formatMatchClock(65)).toBe('01:05');
      expect(formatMatchClock(302.9)).toBe('05:02');
      expect(formatMatchClock(1660)).toBe('27:40');
      expect(formatMatchClock(Number.NaN)).toBe('00:00');
    });

    it('formats ruler tick labels and clip event titles cleanly', () => {
      expect(formatTickLabel(0)).toBe('0m');
      expect(formatTickLabel(300)).toBe('5m');
      expect(formatTickLabel(90)).toBe('1:30');

      const clip = makeClip({
        id: 'clip_01',
        events: [
          {
            id: 'e1',
            event_type: 'knockout',
            match_time_sec: 300,
            offset_in_clip_sec: 30,
            actor: 'A',
            target: 'B',
            self_inflicted: false,
          },
          {
            id: 'e2',
            event_type: 'kill',
            match_time_sec: 318,
            offset_in_clip_sec: 48,
            actor: 'A',
            target: 'B',
            self_inflicted: false,
          },
          {
            id: 'e3',
            event_type: 'kill',
            match_time_sec: 320,
            offset_in_clip_sec: 50,
            actor: 'A',
            target: 'C',
            self_inflicted: false,
          },
        ],
      });
      expect(formatClipEventTitle(clip)).toBe('击倒 + 击杀');
    });
  });
});
