import { Aperture, Film, Folder, Layers, Settings } from 'lucide-react';
import { useAppStore } from '@/store/useAppStore';
import type { NavTab, ObsConnectionState } from '@/types/ipc';

interface NavItemConfig {
  id: NavTab;
  label: string;
  icon: typeof Film;
}

const NAV_ITEMS: NavItemConfig[] = [
  { id: 'library', label: '素材库', icon: Film },
  { id: 'montage', label: '合集', icon: Layers },
  { id: 'folders', label: '文件夹', icon: Folder },
];

function getObsRailVisuals(obsState: ObsConnectionState): {
  dotClass: string;
  iconClass: string;
  title: string;
} {
  switch (obsState.state) {
    case 'recording':
      return {
        dotClass: 'bg-[#EF4444] animate-pulse shadow-[0_0_8px_rgba(239,68,68,0.9)]',
        iconClass: 'text-red-400',
        title: 'OBS 录制中 — 点击手动停止录制',
      };
    case 'idle':
      return {
        dotClass: 'bg-[#22C55E] shadow-[0_0_6px_rgba(34,197,94,0.85)]',
        iconClass: 'text-slate-300 group-hover:text-slate-100',
        title: 'OBS 待命 — 点击手动开始录制',
      };
    case 'connecting':
      return {
        dotClass: 'bg-[#F5A623] animate-pulse shadow-[0_0_6px_rgba(245,166,35,0.8)]',
        iconClass: 'text-[#F5A623]',
        title: 'OBS 正在连接...',
      };
    case 'disconnected':
    default:
      return {
        dotClass: 'bg-slate-500',
        iconClass: 'text-slate-500 group-hover:text-slate-300',
        title: 'OBS 未连接 — 点击尝试启动/连接',
      };
  }
}

export function LeftRail() {
  const activeNav = useAppStore((s) => s.activeNav);
  const setActiveNav = useAppStore((s) => s.setActiveNav);
  const obsState = useAppStore((s) => s.obsState);
  const toggleManualRecording = useAppStore((s) => s.toggleManualRecording);
  const settingsOpen = useAppStore((s) => s.settingsOpen);
  const setSettingsOpen = useAppStore((s) => s.setSettingsOpen);

  const obsVisuals = getObsRailVisuals(obsState);

  return (
    <aside
      aria-label="主导航"
      className="w-[56px] shrink-0 bg-[#14171F] border-r border-white/[0.08] flex flex-col items-center justify-between py-2 select-none"
    >
      <nav className="flex flex-col w-full gap-1">
        {NAV_ITEMS.map(({ id, label, icon: Icon }) => {
          const isActive = activeNav === id;
          return (
            <button
              key={id}
              type="button"
              onClick={() => setActiveNav(id)}
              aria-current={isActive ? 'page' : undefined}
              title={label}
              className={[
                'relative w-full h-[54px] flex flex-col items-center justify-center gap-1.5 transition-colors cursor-pointer focus:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-[#F5A623]/70',
                isActive
                  ? 'text-[#F5A623] bg-[#F5A623]/[0.08]'
                  : 'text-slate-400 hover:text-slate-100 hover:bg-white/[0.04]',
              ].join(' ')}
            >
              {isActive && (
                <span
                  aria-hidden="true"
                  className="absolute left-0 top-2 bottom-2 w-[3px] rounded-r bg-[#F5A623] shadow-[0_0_8px_rgba(245,166,35,0.65)]"
                />
              )}
              <Icon className="w-[18px] h-[18px] stroke-[1.9]" aria-hidden="true" />
              <span className="text-[10px] font-medium leading-none tracking-tight">{label}</span>
            </button>
          );
        })}
      </nav>

      <div className="flex flex-col w-full gap-1 pt-2 border-t border-white/[0.06]">
        <button
          type="button"
          onClick={() => void toggleManualRecording()}
          title={obsVisuals.title}
          aria-label={obsVisuals.title}
          className="group relative w-full h-[50px] flex flex-col items-center justify-center gap-1.5 text-slate-400 hover:text-slate-100 hover:bg-white/[0.04] transition-colors cursor-pointer focus:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-[#F5A623]/70"
        >
          <span className="relative inline-flex items-center justify-center">
            <Aperture
              className={`w-[19px] h-[19px] stroke-[1.8] transition-colors ${obsVisuals.iconClass}`}
              aria-hidden="true"
            />
            <span
              aria-hidden="true"
              className={`absolute -top-0.5 -right-1 w-2 h-2 rounded-full ring-2 ring-[#14171F] ${obsVisuals.dotClass}`}
            />
          </span>
          <span className="text-[10px] font-medium leading-none tracking-tight">OBS</span>
        </button>

        <button
          type="button"
          onClick={() => setSettingsOpen(true)}
          title="打开设置"
          aria-label="设置"
          aria-pressed={settingsOpen}
          className={[
            'relative w-full h-[50px] flex flex-col items-center justify-center gap-1.5 transition-colors cursor-pointer focus:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-[#F5A623]/70',
            settingsOpen
              ? 'text-[#F5A623] bg-[#F5A623]/[0.08]'
              : 'text-slate-400 hover:text-slate-100 hover:bg-white/[0.04]',
          ].join(' ')}
        >
          <Settings className="w-[18px] h-[18px] stroke-[1.8]" aria-hidden="true" />
          <span className="text-[10px] font-medium leading-none tracking-tight">设置</span>
        </button>
      </div>
    </aside>
  );
}

export default LeftRail;
