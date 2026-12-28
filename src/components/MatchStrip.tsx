import { useEffect, useState, type KeyboardEvent, type MouseEvent, type WheelEvent } from 'react';
import { Trash2, Trophy } from 'lucide-react';
import { getMapThumbnail } from '@/assets/maps';
import { useAppStore } from '@/store/useAppStore';
import type { MatchManifest } from '@/types/ipc';

function formatMatchClockHHMM(startedAtMs: number): string {
  if (!Number.isFinite(startedAtMs) || startedAtMs <= 0) {
    return '--:--';
  }
  const date = new Date(startedAtMs);
  if (Number.isNaN(date.getTime())) {
    return '--:--';
  }
  const hh = String(date.getHours()).padStart(2, '0');
  const mm = String(date.getMinutes()).padStart(2, '0');
  return `${hh}:${mm}`;
}

function formatGameMode(mode: string): string {
  const cleaned = (mode || '').trim().toLowerCase();
  if (!cleaned) return 'BR';
  if (cleaned === 'manual') return 'Manual';
  return cleaned
    .split(/[-_\s]+/)
    .filter(Boolean)
    .map((part) => {
      if (part === 'fpp' || part === 'tpp' || part === 'tdm' || part === 'br') {
        return part.toUpperCase();
      }
      return part.charAt(0).toUpperCase() + part.slice(1);
    })
    .join(' ');
}

export function MatchStrip() {
  const matches = useAppStore((s) => s.matches);
  const activeMatchFolder = useAppStore((s) => s.activeMatchFolder);
  const selectMatch = useAppStore((s) => s.selectMatch);
  const deleteMatch = useAppStore((s) => s.deleteMatch);

  const [confirmDeleteFolder, setConfirmDeleteFolder] = useState<string | null>(null);
  const [deletingFolder, setDeletingFolder] = useState<string | null>(null);

  useEffect(() => {
    if (!confirmDeleteFolder) return;
    const onKeyDown = (e: globalThis.KeyboardEvent) => {
      if (e.key === 'Escape') {
        setConfirmDeleteFolder(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [confirmDeleteFolder]);

  const handleWheel = (e: WheelEvent<HTMLDivElement>) => {
    if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      e.currentTarget.scrollLeft += e.deltaY;
    }
  };

  const handleSelectCard = (match: MatchManifest) => {
    if (confirmDeleteFolder === match.folder_name) return;
    setConfirmDeleteFolder(null);
    selectMatch(match.folder_name);
  };

  const handleCardKeyDown = (e: KeyboardEvent<HTMLDivElement>, match: MatchManifest) => {
    if (e.key === 'Enter' || e.key === ' ') {
      e.preventDefault();
      handleSelectCard(match);
    }
  };

  const handleRequestDelete = (e: MouseEvent<HTMLButtonElement>, folderName: string) => {
    e.stopPropagation();
    setConfirmDeleteFolder(folderName);
  };

  const handleCancelDelete = (e: MouseEvent<HTMLButtonElement>) => {
    e.stopPropagation();
    setConfirmDeleteFolder(null);
  };

  const handleConfirmDelete = async (e: MouseEvent<HTMLButtonElement>, folderName: string) => {
    e.stopPropagation();
    setDeletingFolder(folderName);
    try {
      await deleteMatch(folderName);
    } finally {
      setDeletingFolder((prev) => (prev === folderName ? null : prev));
      setConfirmDeleteFolder((prev) => (prev === folderName ? null : prev));
    }
  };

  if (matches.length === 0) {
    return null;
  }

  return (
    <section
      aria-label="对局列表"
      className="w-full shrink-0 bg-[#0F1116] px-4 pt-3 pb-2.5 border-b border-white/[0.06]"
    >
      <div
        onWheel={handleWheel}
        className="flex items-stretch gap-3 overflow-x-auto overflow-y-hidden pb-1"
      >
        {matches.map((match, index) => {
          const isActive = match.folder_name === activeMatchFolder;
          const isConfirming = confirmDeleteFolder === match.folder_name;
          const isDeleting = deletingFolder === match.folder_name;
          const matchNumber = String(matches.length - index).padStart(2, '0');
          const timeLabel = formatMatchClockHHMM(match.started_at_ms);
          const modeLabel = formatGameMode(match.mode);
          const mapName = match.map_name || 'Unknown';
          const thumbSrc = getMapThumbnail(mapName);

          return (
            <div
              key={match.folder_name}
              role="button"
              tabIndex={0}
              aria-pressed={isActive}
              title={`${mapName} · ${modeLabel} (${match.clips.length} 段素材)`}
              onClick={() => handleSelectCard(match)}
              onKeyDown={(e) => handleCardKeyDown(e, match)}
              className={[
                'group relative min-w-[235px] max-w-[260px] shrink-0 flex items-center gap-3 p-2.5 rounded-xl border transition-all duration-150 cursor-pointer text-left focus:outline-none focus-visible:ring-2 focus-visible:ring-[#F5A623]/70',
                isActive
                  ? 'bg-[#1B1F2A] border-[#F5A623] shadow-[0_0_18px_rgba(245,166,35,0.16)]'
                  : 'bg-[#181B23] border-white/[0.08] hover:border-white/[0.18] hover:bg-[#1C202A]',
              ].join(' ')}
            >
              <div className="w-[56px] h-[56px] shrink-0 rounded-lg overflow-hidden border border-white/[0.08] bg-[#0F1116]">
                <img
                  src={thumbSrc}
                  alt={mapName}
                  draggable={false}
                  className="w-full h-full object-cover"
                />
              </div>

              <div className="min-w-0 flex-1 flex flex-col justify-center gap-1 pr-4">
                <div className="text-[13px] font-semibold text-slate-100 leading-tight truncate tabular-nums">
                  对局 {matchNumber} <span className="text-slate-500 font-normal">·</span> {timeLabel}
                </div>

                <div className="text-[11.5px] text-slate-400 leading-tight truncate">
                  {mapName} <span className="text-slate-600">·</span> {modeLabel}
                </div>

                <div className="flex items-center gap-1 text-[11.5px] leading-tight text-slate-300 tabular-nums truncate">
                  <span className="text-slate-400">Kills:</span>
                  <span className="font-semibold text-slate-100">{match.kills}</span>
                  {match.rank !== null && match.rank > 0 && (
                    <>
                      <span className="text-slate-600 mx-0.5">·</span>
                      <span className="text-slate-400">Rank:</span>
                      <span
                        className={
                          match.rank <= 3
                            ? 'font-semibold text-[#F5A623]'
                            : 'font-medium text-slate-200'
                        }
                      >
                        #{match.rank}
                      </span>
                      {match.rank <= 3 && (
                        <Trophy
                          className="w-3.5 h-3.5 text-[#F5A623] shrink-0 ml-0.5"
                          aria-label="前三名"
                        />
                      )}
                    </>
                  )}
                </div>
              </div>

              {!isConfirming && (
                <button
                  type="button"
                  onClick={(e) => handleRequestDelete(e, match.folder_name)}
                  title="删除该局素材"
                  aria-label={`删除对局 ${matchNumber}`}
                  className="absolute top-1.5 right-1.5 p-1 rounded-md text-slate-500 hover:text-red-400 hover:bg-red-500/15 opacity-0 group-hover:opacity-100 focus:opacity-100 transition-all cursor-pointer"
                >
                  <Trash2 className="w-3.5 h-3.5" aria-hidden="true" />
                </button>
              )}

              {isConfirming && (
                <div
                  onClick={(e) => e.stopPropagation()}
                  className="absolute inset-0 z-10 rounded-xl bg-[#14171F]/95 backdrop-blur-[2px] border border-red-500/40 flex flex-col items-center justify-center gap-2 px-3"
                >
                  <span className="text-[11.5px] font-medium text-slate-200 text-center">
                    删除该局全部 {match.clips.length} 段素材？
                  </span>
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      disabled={isDeleting}
                      onClick={handleCancelDelete}
                      className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-white/[0.08] hover:bg-white/[0.14] text-slate-300 transition-colors cursor-pointer disabled:opacity-50"
                    >
                      取消
                    </button>
                    <button
                      type="button"
                      disabled={isDeleting}
                      onClick={(e) => void handleConfirmDelete(e, match.folder_name)}
                      className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-red-500/90 hover:bg-red-500 text-white transition-colors cursor-pointer disabled:opacity-50"
                    >
                      {isDeleting ? '删除中...' : '确认删除'}
                    </button>
                  </div>
                </div>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}

export default MatchStrip;
