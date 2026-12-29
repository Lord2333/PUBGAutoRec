import { useEffect, useMemo, useState } from 'react';
import {
  ArrowDown,
  ArrowUp,
  Clapperboard,
  Film,
  ListVideo,
  Star,
  Trash2,
  Volume2,
} from 'lucide-react';
import { getMapThumbnail } from '@/assets/maps';
import { VideoStage } from '@/components/VideoStage';
import { formatMatchClock } from '@/lib/timelineMath';
import { useAppStore } from '@/store/useAppStore';
import type {
  ClipEvent,
  EventType,
  ExportAudioMode,
  ExportSegmentInput,
  MatchClip,
  MatchManifest,
  MontageDraft,
  MontageItem,
} from '@/types/ipc';

const MIN_MONTAGE_SEGMENT_SEC = 0.5;

const EVENT_BADGE_META: Record<
  EventType,
  { label: string; badgeClass: string }
> = {
  knockout: {
    label: '击倒',
    badgeClass: 'bg-emerald-500/15 text-emerald-300 border-emerald-500/30',
  },
  kill: {
    label: '击杀',
    badgeClass: 'bg-[#F5A623]/15 text-[#F5A623] border-[#F5A623]/30',
  },
  knocked: {
    label: '被击倒',
    badgeClass: 'bg-orange-500/15 text-orange-300 border-orange-500/30',
  },
  death: {
    label: '阵亡',
    badgeClass: 'bg-red-500/15 text-red-300 border-red-500/30',
  },
  manual: {
    label: 'F8',
    badgeClass: 'bg-sky-500/15 text-sky-300 border-sky-500/30',
  },
};

function formatMatchTime(startedAtMs: number): string {
  if (!Number.isFinite(startedAtMs) || startedAtMs <= 0) return '--:--';
  const d = new Date(startedAtMs);
  if (Number.isNaN(d.getTime())) return '--:--';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function getUniqueEventTypes(events: ClipEvent[]): EventType[] {
  const seen = new Set<EventType>();
  const result: EventType[] = [];
  for (const evt of events) {
    if (!seen.has(evt.event_type)) {
      seen.add(evt.event_type);
      result.push(evt.event_type);
    }
  }
  return result;
}

function formatEventSummary(events: ClipEvent[], fallbackId: string): string {
  const unique = getUniqueEventTypes(events);
  if (unique.length === 0) return fallbackId;
  return unique.map((t) => EVENT_BADGE_META[t]?.label ?? t).join(' + ');
}

function roundTenth(value: number): number {
  return Math.round(value * 10) / 10;
}

function clampMontageTrim(
  durationSec: number,
  currentStart: number,
  currentEnd: number,
  handle: 'start' | 'end',
  nextValue: number
): { trim_start_sec: number; trim_end_sec: number } {
  const safeDuration = Number.isFinite(durationSec) ? Math.max(0, durationSec) : 0;
  const minGap = Math.min(MIN_MONTAGE_SEGMENT_SEC, safeDuration);

  const safeEnd = Math.min(
    safeDuration,
    Math.max(minGap, Number.isFinite(currentEnd) ? currentEnd : safeDuration)
  );
  const safeStart = Math.min(
    Math.max(0, safeEnd - minGap),
    Math.max(0, Number.isFinite(currentStart) ? currentStart : 0)
  );

  const candidate = Number.isFinite(nextValue)
    ? nextValue
    : handle === 'start'
      ? safeStart
      : safeEnd;

  if (handle === 'start') {
    const endRounded = Math.min(safeDuration, roundTenth(safeEnd));
    const maxStart = Math.max(0, roundTenth(endRounded - minGap));
    const clampedStart = Math.min(maxStart, Math.max(0, roundTenth(candidate)));
    return {
      trim_start_sec: clampedStart,
      trim_end_sec: endRounded,
    };
  }

  const startRounded = Math.max(0, roundTenth(safeStart));
  const minEnd = Math.min(safeDuration, roundTenth(startRounded + minGap));
  const clampedEnd = Math.min(safeDuration, Math.max(minEnd, roundTenth(candidate)));
  return {
    trim_start_sec: startRounded,
    trim_end_sec: clampedEnd,
  };
}

interface ResolvedQueueEntry {
  item: MontageItem;
  match: MatchManifest | null;
  clip: MatchClip | null;
  durationSec: number;
}

export function MontageView() {
  const matches = useAppStore((s) => s.matches);
  const montageDraft = useAppStore((s) => s.montageDraft);
  const config = useAppStore((s) => s.config);
  const paths = useAppStore((s) => s.paths);
  const exportJob = useAppStore((s) => s.exportJob);
  const exportAudioMode = useAppStore((s) => s.exportAudioMode);
  const volume = useAppStore((s) => s.volume);
  const muted = useAppStore((s) => s.muted);

  const addToMontage = useAppStore((s) => s.addToMontage);
  const updateMontageDraft = useAppStore((s) => s.updateMontageDraft);
  const setExportAudioMode = useAppStore((s) => s.setExportAudioMode);
  const startExport = useAppStore((s) => s.startExport);

  const safeExportAudioMode: ExportAudioMode = exportAudioMode ?? 'all';

  const [selectedMatchFolder, setSelectedMatchFolder] = useState<string>('all');
  const [favoritesOnly, setFavoritesOnly] = useState<boolean>(false);
  const [focusedItemId, setFocusedItemId] = useState<string | null>(null);
  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [inputDrafts, setInputDrafts] = useState<Record<string, string>>({});

  // Build quick lookup map for matches & clips
  const clipLookup = useMemo(() => {
    const map = new Map<string, { match: MatchManifest; clip: MatchClip }>();
    for (const match of matches) {
      for (const clip of match.clips) {
        map.set(`${match.folder_name}::${clip.id}`, { match, clip });
      }
    }
    return map;
  }, [matches]);

  // Reset match filter if selected match was deleted
  useEffect(() => {
    if (
      selectedMatchFolder !== 'all' &&
      !matches.some((m) => m.folder_name === selectedMatchFolder)
    ) {
      setSelectedMatchFolder('all');
    }
  }, [matches, selectedMatchFolder]);

  // Filtered browser clips across matches
  const filteredBrowserClips = useMemo(() => {
    const entries: Array<{ match: MatchManifest; clip: MatchClip }> = [];
    for (const match of matches) {
      if (
        selectedMatchFolder !== 'all' &&
        match.folder_name !== selectedMatchFolder
      ) {
        continue;
      }
      for (const clip of match.clips) {
        if (favoritesOnly && !clip.favorite) {
          continue;
        }
        entries.push({ match, clip });
      }
    }
    return entries;
  }, [matches, selectedMatchFolder, favoritesOnly]);

  // Count occurrences of each clip in the current montage queue
  const queueCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const item of montageDraft.items) {
      const key = `${item.match_folder}::${item.clip_id}`;
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return counts;
  }, [montageDraft.items]);

  // Resolve montage queue entries with their source match & clip metadata
  const resolvedQueue = useMemo<ResolvedQueueEntry[]>(() => {
    return montageDraft.items.map((item) => {
      const found = clipLookup.get(`${item.match_folder}::${item.clip_id}`);
      const durationSec = found
        ? found.clip.duration_sec
        : Math.max(item.trim_end_sec, MIN_MONTAGE_SEGMENT_SEC);
      return {
        item,
        match: found?.match ?? null,
        clip: found?.clip ?? null,
        durationSec,
      };
    });
  }, [montageDraft.items, clipLookup]);

  // Keep focused item synced to a valid item in queue
  useEffect(() => {
    if (resolvedQueue.length === 0) {
      setFocusedItemId(null);
      setIsPlaying(false);
      return;
    }
    if (
      !focusedItemId ||
      !resolvedQueue.some((entry) => entry.item.id === focusedItemId)
    ) {
      setFocusedItemId(resolvedQueue[0].item.id);
      setIsPlaying(false);
    }
  }, [resolvedQueue, focusedItemId]);

  const focusedIndex = useMemo(() => {
    if (!focusedItemId) return -1;
    return resolvedQueue.findIndex((entry) => entry.item.id === focusedItemId);
  }, [resolvedQueue, focusedItemId]);

  const focusedEntry = focusedIndex >= 0 ? resolvedQueue[focusedIndex] : null;

  // Derived preview clip carrying the montage-local trim range (isolated from source MatchClip)
  const previewClip = useMemo<MatchClip | null>(() => {
    if (!focusedEntry || !focusedEntry.clip) return null;
    return {
      ...focusedEntry.clip,
      trim_start_sec: focusedEntry.item.trim_start_sec,
      trim_end_sec: focusedEntry.item.trim_end_sec,
    };
  }, [focusedEntry]);

  const handlePreviewClipEnded = () => {
    if (focusedIndex >= 0) {
      for (let i = focusedIndex + 1; i < resolvedQueue.length; i += 1) {
        if (resolvedQueue[i].clip) {
          setFocusedItemId(resolvedQueue[i].item.id);
          return;
        }
      }
    }
    setIsPlaying(false);
  };

  const totalTrimmedSec = useMemo(() => {
    return resolvedQueue.reduce((acc, entry) => {
      return acc + Math.max(0, entry.item.trim_end_sec - entry.item.trim_start_sec);
    }, 0);
  }, [resolvedQueue]);

  // Persist ONLY to _montage_draft.json via updateMontageDraft (NEVER updateClip!)
  const persistDraftItems = (nextItems: MontageItem[]) => {
    const nextDraft: MontageDraft = {
      schema_version: 1,
      items: nextItems,
    };
    void updateMontageDraft(nextDraft);
  };

  const handleAddClip = (matchFolder: string, clip: MatchClip) => {
    void addToMontage(matchFolder, clip);
  };

  const handleMoveItem = (index: number, direction: -1 | 1) => {
    const targetIndex = index + direction;
    if (
      targetIndex < 0 ||
      targetIndex >= montageDraft.items.length ||
      index < 0 ||
      index >= montageDraft.items.length
    ) {
      return;
    }
    const nextItems = [...montageDraft.items];
    const [moved] = nextItems.splice(index, 1);
    nextItems.splice(targetIndex, 0, moved);
    persistDraftItems(nextItems);
  };

  const handleRemoveItem = (itemId: string) => {
    const nextItems = montageDraft.items.filter((item) => item.id !== itemId);
    persistDraftItems(nextItems);
  };

  const handleClearQueue = () => {
    setIsPlaying(false);
    setInputDrafts({});
    persistDraftItems([]);
  };

  const commitItemTrim = (
    itemId: string,
    durationSec: number,
    handle: 'start' | 'end',
    nextValue: number
  ) => {
    const nextItems = montageDraft.items.map((item) => {
      if (item.id !== itemId) return item;
      const clamped = clampMontageTrim(
        durationSec,
        item.trim_start_sec,
        item.trim_end_sec,
        handle,
        nextValue
      );
      return {
        ...item,
        trim_start_sec: clamped.trim_start_sec,
        trim_end_sec: clamped.trim_end_sec,
      };
    });
    persistDraftItems(nextItems);
  };

  const handleNumericTrimChange = (
    item: MontageItem,
    durationSec: number,
    handle: 'start' | 'end',
    rawValue: string
  ) => {
    const draftKey = `${item.id}:${handle}`;
    if (rawValue.trim() === '') {
      setInputDrafts((prev) => ({ ...prev, [draftKey]: rawValue }));
      return;
    }
    const parsed = Number(rawValue);
    if (!Number.isFinite(parsed)) {
      setInputDrafts((prev) => ({ ...prev, [draftKey]: rawValue }));
      return;
    }

    const clamped = clampMontageTrim(
      durationSec,
      item.trim_start_sec,
      item.trim_end_sec,
      handle,
      parsed
    );
    const committedValue =
      handle === 'start' ? clamped.trim_start_sec : clamped.trim_end_sec;

    // Keep raw typed string temporarily if user is mid-typing a number that got clamped
    if (Math.abs(committedValue - parsed) > 0.001) {
      setInputDrafts((prev) => ({ ...prev, [draftKey]: rawValue }));
    } else {
      setInputDrafts((prev) => {
        if (!(draftKey in prev)) return prev;
        const next = { ...prev };
        delete next[draftKey];
        return next;
      });
    }

    commitItemTrim(item.id, durationSec, handle, parsed);
  };

  const handleNumericTrimBlur = (itemId: string, handle: 'start' | 'end') => {
    const draftKey = `${itemId}:${handle}`;
    setInputDrafts((prev) => {
      if (!(draftKey in prev)) return prev;
      const next = { ...prev };
      delete next[draftKey];
      return next;
    });
  };

  const handleSliderTrimChange = (
    itemId: string,
    durationSec: number,
    handle: 'start' | 'end',
    rawValue: string
  ) => {
    const parsed = Number(rawValue);
    if (!Number.isFinite(parsed)) return;
    handleNumericTrimBlur(itemId, handle);
    commitItemTrim(itemId, durationSec, handle, parsed);
  };

  const handleExportMontage = () => {
    if (montageDraft.items.length === 0) return;
    const segments: ExportSegmentInput[] = montageDraft.items.map((item) => ({
      match_folder: item.match_folder,
      clip_id: item.clip_id,
      trim_start_sec: item.trim_start_sec,
      trim_end_sec: item.trim_end_sec,
    }));
    void startExport('Montage', segments, safeExportAudioMode);
  };

  const isExporting = exportJob?.status === 'running';

  return (
    <div className="flex flex-1 min-h-0 overflow-hidden bg-[#0F1116] text-slate-100">
      {/* Left Pane: Cross-match clip browser */}
      <aside
        aria-label="跨局素材浏览"
        className="flex w-[40%] min-w-[310px] max-w-[440px] shrink-0 flex-col border-r border-white/8 bg-[#14171F]"
      >
        <div className="shrink-0 space-y-3 border-b border-white/8 p-4">
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Film className="h-4 w-4 text-[#F5A623]" aria-hidden="true" />
              <h1 className="text-sm font-semibold tracking-wide text-slate-100">
                跨局素材选择
              </h1>
            </div>
            <span className="rounded-full border border-white/8 bg-[#181B23] px-2 py-0.5 text-[11px] text-slate-400 tabular-nums">
              {filteredBrowserClips.length} 段
            </span>
          </div>

          <div className="flex items-center gap-2">
            <select
              aria-label="筛选对局"
              value={selectedMatchFolder}
              onChange={(e) => setSelectedMatchFolder(e.target.value)}
              className="min-w-0 flex-1 rounded-lg border border-white/10 bg-[#181B23] px-2.5 py-1.5 text-xs text-slate-100 outline-none focus:border-[#F5A623]"
            >
              <option value="all">全部对局 ({matches.length})</option>
              {matches.map((match) => (
                <option key={match.folder_name} value={match.folder_name}>
                  {match.map_name} · {formatMatchTime(match.started_at_ms)} ·{' '}
                  {match.kills}K ({match.clips.length}段)
                </option>
              ))}
            </select>

            <button
              type="button"
              aria-pressed={favoritesOnly}
              onClick={() => setFavoritesOnly((prev) => !prev)}
              className={`shrink-0 inline-flex items-center gap-1 rounded-lg border px-2.5 py-1.5 text-xs font-medium transition-colors cursor-pointer ${
                favoritesOnly
                  ? 'border-[#F5A623] bg-[#F5A623]/15 text-[#F5A623]'
                  : 'border-white/10 bg-[#181B23] text-slate-300 hover:border-white/20 hover:text-slate-100'
              }`}
            >
              仅看收藏 ☆
            </button>
          </div>
        </div>

        {/* Scrollable clip cards */}
        <div className="flex-1 overflow-y-auto p-3 space-y-2.5">
          {matches.length === 0 ? (
            <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-white/10 bg-[#0F1116]/60 px-4 py-12 text-center">
              <Film className="mb-2.5 h-8 w-8 text-slate-600" aria-hidden="true" />
              <p className="text-xs font-medium text-slate-300">暂无对局素材</p>
              <p className="mt-1 text-[11px] text-slate-500">
                完成 PUBG 对局自动粗剪或按 F8 手动标记后，素材将出现在此列表。
              </p>
            </div>
          ) : filteredBrowserClips.length === 0 ? (
            <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-white/10 bg-[#0F1116]/60 px-4 py-12 text-center space-y-2">
              <p className="text-xs text-slate-400">
                当前筛选条件下没有符合的片段
              </p>
              <button
                type="button"
                onClick={() => {
                  setSelectedMatchFolder('all');
                  setFavoritesOnly(false);
                }}
                className="rounded-md border border-white/10 bg-[#181B23] px-2.5 py-1 text-[11px] text-[#F5A623] hover:bg-[#222633] transition-colors cursor-pointer"
              >
                重置筛选
              </button>
            </div>
          ) : (
            filteredBrowserClips.map(({ match, clip }) => {
              const clipKey = `${match.folder_name}::${clip.id}`;
              const countInQueue = queueCounts.get(clipKey) ?? 0;
              const eventTypes = getUniqueEventTypes(clip.events);
              const trimmedDur = Math.max(0, clip.trim_end_sec - clip.trim_start_sec);

              return (
                <div
                  key={clipKey}
                  data-testid={`montage-source-${match.folder_name}-${clip.id}`}
                  className="rounded-xl border border-white/8 bg-[#181B23] p-3 transition-colors hover:border-white/15"
                >
                  <div className="flex items-start gap-3">
                    <img
                      src={getMapThumbnail(match.map_name)}
                      alt={match.map_name}
                      className="h-12 w-12 shrink-0 rounded-lg border border-white/10 object-cover bg-[#0F1116]"
                    />

                    <div className="min-w-0 flex-1 space-y-1.5">
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-1.5 min-w-0">
                          <span className="text-xs font-semibold text-slate-100 truncate">
                            {match.map_name}
                          </span>
                          <span className="text-[11px] text-slate-400 tabular-nums shrink-0">
                            {formatMatchTime(match.started_at_ms)}
                          </span>
                          <span className="rounded bg-white/5 px-1.5 py-0.5 text-[10px] text-slate-300 tabular-nums shrink-0">
                            {match.kills}K
                          </span>
                        </div>
                        {clip.favorite && (
                          <Star
                            className="h-3.5 w-3.5 shrink-0 fill-[#F5A623] text-[#F5A623]"
                            aria-label="已收藏"
                          />
                        )}
                      </div>

                      <div className="flex flex-wrap items-center gap-1">
                        {eventTypes.length > 0 ? (
                          eventTypes.map((evType) => {
                            const meta = EVENT_BADGE_META[evType];
                            return (
                              <span
                                key={evType}
                                className={`rounded border px-1.5 py-0.5 text-[10px] font-medium leading-none ${meta.badgeClass}`}
                              >
                                {meta.label}
                              </span>
                            );
                          })
                        ) : (
                          <span className="rounded border border-white/10 bg-white/5 px-1.5 py-0.5 text-[10px] text-slate-400 leading-none">
                            {clip.id}
                          </span>
                        )}
                      </div>

                      <div className="flex items-center justify-between gap-2 pt-0.5">
                        <div className="flex items-center gap-2 text-[11px] text-slate-400 tabular-nums">
                          <span>
                            {formatMatchClock(clip.match_start_sec)} -{' '}
                            {formatMatchClock(clip.match_end_sec)}
                          </span>
                          <span className="text-slate-600">·</span>
                          <span>时长 {formatMatchClock(trimmedDur)}</span>
                        </div>
                      </div>
                    </div>
                  </div>

                  <div className="mt-2.5 flex items-center justify-between gap-2 border-t border-white/6 pt-2">
                    <span className="text-[11px] text-slate-500 tabular-nums">
                      {countInQueue > 0 ? (
                        <span className="text-[#F5A623]/90">
                          已在合集队列 ×{countInQueue}
                        </span>
                      ) : (
                        <span>粗剪全长 {clip.duration_sec.toFixed(1)}s</span>
                      )}
                    </span>

                    <button
                      type="button"
                      onClick={() => handleAddClip(match.folder_name, clip)}
                      className="inline-flex items-center gap-1 rounded-lg border border-[#F5A623]/40 bg-[#F5A623]/12 px-2.5 py-1 text-xs font-medium text-[#F5A623] hover:bg-[#F5A623] hover:text-[#0F1116] transition-colors cursor-pointer"
                    >
                      + 加入合集
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </aside>

      {/* Right Pane: Inline preview + Ordered montage queue + Export footer */}
      <section
        aria-label="合集队列与预览"
        className="flex min-w-0 flex-1 flex-col overflow-hidden bg-[#0F1116]"
      >
        {/* Compact inline VideoStage preview */}
        <div className="shrink-0 border-b border-white/8 bg-[#090A0E]">
          <div className="flex items-center justify-between gap-3 border-b border-white/6 bg-[#14171F]/80 px-4 py-2">
            <div className="flex items-center gap-2 min-w-0">
              <span className="rounded bg-[#F5A623]/15 px-1.5 py-0.5 text-[11px] font-semibold text-[#F5A623] tabular-nums">
                {focusedEntry ? `#${focusedIndex + 1}` : '预览'}
              </span>
              <span className="text-xs font-medium text-slate-200 truncate">
                {focusedEntry
                  ? `${focusedEntry.match?.map_name ?? focusedEntry.item.match_folder} · ${
                      focusedEntry.clip
                        ? formatEventSummary(
                            focusedEntry.clip.events,
                            focusedEntry.item.clip_id
                          )
                        : focusedEntry.item.clip_id
                    }`
                  : '在左侧添加片段后点击队列条目预览'}
              </span>
            </div>
            {focusedEntry && (
              <span className="shrink-0 text-[11px] text-slate-400 tabular-nums">
                合集区间 {formatMatchClock(focusedEntry.item.trim_start_sec)} -{' '}
                {formatMatchClock(focusedEntry.item.trim_end_sec)}
              </span>
            )}
          </div>

          <div className="flex h-[200px] sm:h-[224px] w-full flex-col bg-black">
            <VideoStage
              key={focusedEntry?.item.id ?? 'empty'}
              clip={previewClip}
              matchFolder={focusedEntry?.item.match_folder ?? null}
              clipsDir={paths?.clips_dir ?? null}
              watermark={config?.watermark ?? null}
              watermarkImagePath={paths?.watermark_image ?? null}
              isPlaying={isPlaying}
              volume={volume}
              muted={muted}
              onPlayingChange={setIsPlaying}
              onClipEnded={handlePreviewClipEnded}
            />
          </div>
        </div>

        {/* Ordered Montage Queue */}
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex shrink-0 items-center justify-between gap-3 border-b border-white/6 px-4 py-2.5 bg-[#14171F]/40">
            <div className="flex items-center gap-2 min-w-0">
              <ListVideo className="h-4 w-4 text-[#F5A623] shrink-0" aria-hidden="true" />
              <h2 className="text-xs font-semibold tracking-wide text-slate-100">
                合集播放队列
              </h2>
              <span className="rounded-full bg-[#181B23] border border-white/8 px-2 py-0.5 text-[11px] text-slate-300 tabular-nums">
                {resolvedQueue.length} 段
              </span>
              <span className="hidden xl:inline text-[11px] text-slate-500 truncate">
                · 独立精剪仅保存至合集草稿，不改动原对局素材
              </span>
            </div>

            {resolvedQueue.length > 0 && (
              <button
                type="button"
                onClick={handleClearQueue}
                className="text-[11px] text-slate-400 hover:text-red-300 transition-colors cursor-pointer"
              >
                清空队列
              </button>
            )}
          </div>

          <div className="flex-1 overflow-y-auto p-4 space-y-2.5">
            {resolvedQueue.length === 0 ? (
              <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-white/10 bg-[#14171F]/50 px-6 py-12 text-center">
                <Clapperboard
                  className="mb-3 h-9 w-9 text-slate-600"
                  aria-hidden="true"
                />
                <p className="text-sm font-medium text-slate-200">
                  合集队列为空
                </p>
                <p className="mt-1 max-w-sm text-xs text-slate-400">
                  从左侧跨局浏览区点击「+ 加入合集」，可自由调整顺序并独立微调每段起止时间，一键合成跨局高光集锦。
                </p>
              </div>
            ) : (
              resolvedQueue.map((entry, index) => {
                const { item, match, clip, durationSec } = entry;
                const isFocused = item.id === focusedItemId;
                const trimmedLen = Math.max(0, item.trim_end_sec - item.trim_start_sec);
                const minGap = Math.min(MIN_MONTAGE_SEGMENT_SEC, durationSec);
                const maxStart = Math.max(0, roundTenth(item.trim_end_sec - minGap));
                const minEnd = Math.min(
                  durationSec,
                  roundTenth(item.trim_start_sec + minGap)
                );

                const startInputId = `montage-trim-start-${item.id}`;
                const endInputId = `montage-trim-end-${item.id}`;
                const startDraftKey = `${item.id}:start`;
                const endDraftKey = `${item.id}:end`;
                const startDisplay =
                  startDraftKey in inputDrafts
                    ? inputDrafts[startDraftKey]
                    : String(item.trim_start_sec);
                const endDisplay =
                  endDraftKey in inputDrafts
                    ? inputDrafts[endDraftKey]
                    : String(item.trim_end_sec);

                const mapLabel = match?.map_name ?? item.match_folder;
                const eventSummary = clip
                  ? formatEventSummary(clip.events, item.clip_id)
                  : item.clip_id;

                return (
                  <div
                    key={item.id}
                    data-testid={`montage-item-${item.id}`}
                    data-montage-index={index}
                    data-match-folder={item.match_folder}
                    data-clip-id={item.clip_id}
                    onClick={() => {
                      if (focusedItemId !== item.id) {
                        setFocusedItemId(item.id);
                        setIsPlaying(false);
                      }
                    }}
                    className={`rounded-xl border p-3.5 transition-colors cursor-pointer ${
                      isFocused
                        ? 'border-[#F5A623]/75 bg-[#181B23] shadow-[0_0_0_1px_rgba(245,166,35,0.2)]'
                        : 'border-white/8 bg-[#14171F] hover:border-white/15'
                    }`}
                  >
                    {/* Queue item header */}
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <div className="flex items-center gap-2 min-w-0">
                        <span className="inline-flex h-6 min-w-[2rem] items-center justify-center rounded-md bg-[#F5A623]/15 px-1.5 text-xs font-semibold text-[#F5A623] tabular-nums">
                          #{index + 1}
                        </span>

                        <span className="inline-flex items-center gap-1.5 rounded-md border border-white/10 bg-[#0F1116] px-2 py-0.5 text-xs font-medium text-slate-200">
                          <img
                            src={getMapThumbnail(mapLabel)}
                            alt=""
                            aria-hidden="true"
                            className="h-3.5 w-3.5 rounded-xs object-cover"
                          />
                          {mapLabel}
                          {match && (
                            <span className="text-[10px] text-slate-400 tabular-nums">
                              {formatMatchTime(match.started_at_ms)}
                            </span>
                          )}
                        </span>

                        <span className="text-xs font-medium text-slate-100 truncate">
                          {eventSummary}
                        </span>

                        <span className="text-[11px] text-slate-400 tabular-nums shrink-0">
                          ({formatMatchClock(trimmedLen)} / {trimmedLen.toFixed(1)}s)
                        </span>
                      </div>

                      {/* Reorder & Remove Controls */}
                      <div
                        className="flex items-center gap-1 shrink-0"
                        onClick={(e) => e.stopPropagation()}
                      >
                        <button
                          type="button"
                          disabled={index === 0}
                          onClick={() => handleMoveItem(index, -1)}
                          title={`上移 #${index + 1}`}
                          className="inline-flex items-center gap-1 rounded-md border border-white/10 bg-[#181B23] px-2 py-1 text-[11px] font-medium text-slate-200 hover:border-white/20 hover:bg-[#222633] disabled:opacity-35 transition-colors cursor-pointer"
                        >
                          <ArrowUp className="h-3 w-3" aria-hidden="true" />
                          上移
                        </button>
                        <button
                          type="button"
                          disabled={index === resolvedQueue.length - 1}
                          onClick={() => handleMoveItem(index, 1)}
                          title={`下移 #${index + 1}`}
                          className="inline-flex items-center gap-1 rounded-md border border-white/10 bg-[#181B23] px-2 py-1 text-[11px] font-medium text-slate-200 hover:border-white/20 hover:bg-[#222633] disabled:opacity-35 transition-colors cursor-pointer"
                        >
                          <ArrowDown className="h-3 w-3" aria-hidden="true" />
                          下移
                        </button>
                        <button
                          type="button"
                          onClick={() => handleRemoveItem(item.id)}
                          title={`移除 #${index + 1}`}
                          className="inline-flex items-center gap-1 rounded-md border border-red-500/25 bg-red-500/10 px-2 py-1 text-[11px] font-medium text-red-300 hover:bg-red-500/20 transition-colors cursor-pointer"
                        >
                          <Trash2 className="h-3 w-3" aria-hidden="true" />
                          移除
                        </button>
                      </div>
                    </div>

                    {/* Local isolated trim controls */}
                    <div
                      className="mt-3 grid grid-cols-1 lg:grid-cols-2 gap-3 rounded-lg border border-white/6 bg-[#0F1116]/75 px-3 py-2.5"
                      onClick={(e) => e.stopPropagation()}
                    >
                      <div className="flex items-center gap-2">
                        <label
                          htmlFor={startInputId}
                          className="shrink-0 text-[11px] font-medium text-slate-400"
                        >
                          起点
                        </label>
                        <input
                          id={startInputId}
                          type="number"
                          min={0}
                          max={maxStart}
                          step={0.5}
                          value={startDisplay}
                          onChange={(e) =>
                            handleNumericTrimChange(
                              item,
                              durationSec,
                              'start',
                              e.target.value
                            )
                          }
                          onBlur={() => handleNumericTrimBlur(item.id, 'start')}
                          className="w-16 shrink-0 rounded-md border border-white/10 bg-[#181B23] px-2 py-1 text-xs text-slate-100 tabular-nums outline-none focus:border-[#F5A623]"
                        />
                        <span className="text-[11px] text-slate-500 shrink-0">s</span>
                        <input
                          type="range"
                          min={0}
                          max={durationSec}
                          step={0.5}
                          value={item.trim_start_sec}
                          aria-label={`#${index + 1} 起始位置`}
                          onChange={(e) =>
                            handleSliderTrimChange(
                              item.id,
                              durationSec,
                              'start',
                              e.target.value
                            )
                          }
                          className="min-w-0 flex-1"
                        />
                      </div>

                      <div className="flex items-center gap-2">
                        <label
                          htmlFor={endInputId}
                          className="shrink-0 text-[11px] font-medium text-slate-400"
                        >
                          终点
                        </label>
                        <input
                          id={endInputId}
                          type="number"
                          min={minEnd}
                          max={durationSec}
                          step={0.5}
                          value={endDisplay}
                          onChange={(e) =>
                            handleNumericTrimChange(
                              item,
                              durationSec,
                              'end',
                              e.target.value
                            )
                          }
                          onBlur={() => handleNumericTrimBlur(item.id, 'end')}
                          className="w-16 shrink-0 rounded-md border border-white/10 bg-[#181B23] px-2 py-1 text-xs text-slate-100 tabular-nums outline-none focus:border-[#F5A623]"
                        />
                        <span className="text-[11px] text-slate-500 shrink-0">
                          s / {durationSec.toFixed(1)}s
                        </span>
                        <input
                          type="range"
                          min={0}
                          max={durationSec}
                          step={0.5}
                          value={item.trim_end_sec}
                          aria-label={`#${index + 1} 结束位置`}
                          onChange={(e) =>
                            handleSliderTrimChange(
                              item.id,
                              durationSec,
                              'end',
                              e.target.value
                            )
                          }
                          className="min-w-0 flex-1"
                        />
                      </div>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </div>

        {/* Footer: total montage summary + Export Audio Track + Export CTA */}
        <footer className="flex shrink-0 items-center justify-between gap-4 border-t border-white/8 bg-[#14171F] px-5 py-3">
          <div className="flex items-center gap-3 text-xs text-slate-300 tabular-nums">
            <span>
              已加入{' '}
              <strong className="font-semibold text-slate-100">
                {resolvedQueue.length}
              </strong>{' '}
              段
            </span>
            <span className="text-slate-600">·</span>
            <span>
              合集总时长{' '}
              <strong className="font-semibold text-[#F5A623]">
                {formatMatchClock(totalTrimmedSec)}
              </strong>
            </span>
          </div>

          <div className="flex items-center gap-2.5 shrink-0">
            <div className="relative inline-flex items-center">
              <Volume2
                className="pointer-events-none absolute left-2 h-3.5 w-3.5 text-slate-400"
                aria-hidden="true"
              />
              <select
                aria-label="导出音轨"
                data-testid="montage-export-audio-select"
                value={safeExportAudioMode}
                disabled={isExporting}
                onChange={(e) => setExportAudioMode(e.target.value as ExportAudioMode)}
                title="选择本次合集导出的音轨模式"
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
              disabled={resolvedQueue.length === 0 || isExporting}
              onClick={handleExportMontage}
              className="inline-flex items-center gap-2 rounded-lg bg-[#F5A623] px-4 py-2 text-xs font-semibold text-[#0F1116] shadow-[0_0_20px_rgba(245,166,35,0.2)] hover:bg-[#FFB84D] disabled:opacity-40 disabled:shadow-none transition-colors cursor-pointer"
            >
              <Clapperboard className="h-4 w-4" aria-hidden="true" />
              合成导出合集 MP4
            </button>
          </div>
        </footer>
      </section>
    </div>
  );
}

export default MontageView;
