import { useEffect, useState } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  CheckCircle2,
  Info,
  Loader2,
  RefreshCw,
  ShieldCheck,
  X,
} from 'lucide-react';
import { useAppStore } from '@/store/useAppStore';
import type { PubgReplayCheckStatus } from '@/types/ipc';

const REPLAY_SETTING_PATH = '设置 → 游戏玩法 → 功能 → 回放';

interface VariantMeta {
  title: string;
  cardBorder: string;
  iconWrap: string;
}

function getVariantMeta(status: PubgReplayCheckStatus): VariantMeta {
  switch (status) {
    case 'auto_enabled':
      return {
        title: '已自动开启 PUBG 回放录制',
        cardBorder: 'border-[#10B981]/30',
        iconWrap: 'border-[#10B981]/30 bg-[#10B981]/12 text-[#10B981]',
      };
    case 'enabled':
      return {
        title: 'PUBG 回放录制已开启',
        cardBorder: 'border-[#10B981]/30',
        iconWrap: 'border-[#10B981]/30 bg-[#10B981]/12 text-[#10B981]',
      };
    case 'disabled_while_running':
    case 'disabled':
      return {
        title: 'PUBG 回放（Demo）录制已关闭',
        cardBorder: 'border-[#F59E0B]/35',
        iconWrap: 'border-[#F59E0B]/35 bg-[#F59E0B]/12 text-[#F59E0B]',
      };
    case 'error':
      return {
        title: 'PUBG 回放设置检查失败',
        cardBorder: 'border-[#EF4444]/35',
        iconWrap: 'border-[#EF4444]/35 bg-[#EF4444]/12 text-[#EF4444]',
      };
    case 'not_configured':
    case 'file_not_found':
    default:
      return {
        title: '未检测到 PUBG 回放配置',
        cardBorder: 'border-white/12',
        iconWrap: 'border-white/15 bg-white/[0.06] text-slate-300',
      };
  }
}

function VariantIcon({ status }: { status: PubgReplayCheckStatus }) {
  switch (status) {
    case 'auto_enabled':
    case 'enabled':
      return <CheckCircle2 className="h-4 w-4 shrink-0" aria-hidden="true" />;
    case 'disabled_while_running':
    case 'disabled':
      return <AlertTriangle className="h-4 w-4 shrink-0" aria-hidden="true" />;
    case 'error':
      return <AlertCircle className="h-4 w-4 shrink-0" aria-hidden="true" />;
    case 'not_configured':
    case 'file_not_found':
    default:
      return <Info className="h-4 w-4 shrink-0" aria-hidden="true" />;
  }
}

export function PubgReplayAlertModal() {
  const pubgReplayCheck = useAppStore((s) => s.pubgReplayCheck);
  const pubgReplayModalOpen = useAppStore((s) => s.pubgReplayModalOpen);
  const dismissPubgReplayModal = useAppStore((s) => s.dismissPubgReplayModal);
  const checkPubgReplay = useAppStore((s) => s.checkPubgReplay);

  const [checking, setChecking] = useState(false);

  useEffect(() => {
    setChecking(false);
  }, [pubgReplayModalOpen, pubgReplayCheck?.status]);

  useEffect(() => {
    if (!pubgReplayModalOpen || !pubgReplayCheck || checking) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        dismissPubgReplayModal();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [pubgReplayModalOpen, pubgReplayCheck, checking, dismissPubgReplayModal]);

  if (!pubgReplayModalOpen || !pubgReplayCheck) {
    return null;
  }

  const { status, ini_path, was_readonly_restored, message } = pubgReplayCheck;
  const meta = getVariantMeta(status);
  const trimmedMessage = message?.trim() || '';

  const handleRecheck = async (autoFix: boolean) => {
    if (checking) return;
    setChecking(true);
    try {
      await checkPubgReplay(autoFix);
    } finally {
      setChecking(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 backdrop-blur-sm p-4"
      role="dialog"
      aria-modal="true"
      aria-labelledby="pubg-replay-alert-modal-title"
      data-testid="pubg-replay-alert-modal"
      data-status={status}
    >
      <div
        className={`w-full max-w-lg rounded-xl border bg-[#14171F] shadow-2xl overflow-hidden text-slate-100 ${meta.cardBorder}`}
      >
        {/* Header */}
        <div className="flex items-center justify-between border-b border-white/8 px-5 py-4">
          <div className="flex items-center gap-2.5 min-w-0">
            <div
              className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border ${meta.iconWrap}`}
            >
              <VariantIcon status={status} />
            </div>
            <h2
              id="pubg-replay-alert-modal-title"
              className="text-sm font-semibold tracking-wide text-slate-100 truncate"
            >
              {meta.title}
            </h2>
          </div>

          <button
            type="button"
            disabled={checking}
            onClick={dismissPubgReplayModal}
            aria-label="关闭弹窗"
            className="rounded-md p-1 text-slate-400 hover:bg-white/5 hover:text-slate-200 disabled:opacity-50 transition-colors cursor-pointer"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        {/* Body */}
        <div className="px-5 py-4 space-y-3.5 text-xs leading-relaxed">
          {status === 'auto_enabled' && (
            <>
              <p className="text-slate-200">
                检测到 PUBG 回放（Demo）录制此前处于关闭状态，PUBGAutoRec
                已为你自动开启。现在直接启动游戏即可在每局结束后自动粗剪。
              </p>

              <div className="rounded-lg border border-[#10B981]/25 bg-[#10B981]/10 px-3.5 py-2.5 text-emerald-200/95">
                提示：若你在游戏内同步了云端设置，请首次进大厅后确认「
                <span className="font-semibold text-emerald-100">{REPLAY_SETTING_PATH}</span>
                」已开启。
              </div>

              {was_readonly_restored && (
                <div className="flex items-start gap-2 rounded-lg border border-white/10 bg-[#181B23] px-3.5 py-2.5 text-slate-300">
                  <ShieldCheck
                    className="mt-0.5 h-4 w-4 shrink-0 text-[#10B981]"
                    aria-hidden="true"
                  />
                  <span>
                    原配置文件为只读属性，已临时开启回放并恢复只读属性（原始配置已备份为{' '}
                    <code className="font-mono text-[11px] text-slate-200">
                      .pubgautorec.bak
                    </code>
                    ）。
                  </span>
                </div>
              )}
            </>
          )}

          {status === 'disabled_while_running' && (
            <>
              <p className="text-slate-200">
                检测到 PUBG 正在运行且回放（Demo）录制已关闭！游戏运行期间修改配置不会生效，请在游戏内手动开启；否则本局结束后无法自动粗剪（退游后本软件也会自动帮你开启配置，供下次生效）。
              </p>

              <div className="rounded-lg border border-[#F59E0B]/35 bg-[#F59E0B]/10 px-3.5 py-3 space-y-1.5">
                <div className="text-[11px] font-medium text-amber-300/90">
                  请在 PUBG 游戏内按以下路径开启：
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-semibold text-[13px] text-[#F59E0B] select-text">
                    {REPLAY_SETTING_PATH}
                  </span>
                  <span className="rounded border border-[#F59E0B]/40 bg-[#F59E0B]/15 px-1.5 py-0.5 text-[10px] font-semibold text-amber-200">
                    开启
                  </span>
                </div>
              </div>
            </>
          )}

          {status === 'disabled' && (
            <>
              <p className="text-slate-200">
                {trimmedMessage ||
                  '检测到 PUBG 回放（Demo）录制当前处于关闭状态。关闭回放会导致对局结束后无法自动识别击杀/击倒并粗剪。'}
              </p>
              <div className="rounded-lg border border-[#F59E0B]/30 bg-[#F59E0B]/10 px-3.5 py-2.5 text-amber-200/95">
                你可以点击下方「立即自动开启」，或在游戏内进入「
                <span className="font-semibold text-[#F59E0B]">{REPLAY_SETTING_PATH}</span>
                」手动开启。
              </div>
            </>
          )}

          {status === 'error' && (
            <>
              <div
                role="alert"
                className="rounded-lg border border-[#EF4444]/30 bg-[#EF4444]/10 px-3.5 py-3 text-red-200 break-words select-text"
              >
                {trimmedMessage ||
                  '读取或更新 PUBG GameUserSettings.ini 时发生异常，请确认文件权限或手动在游戏内检查设置。'}
              </div>
              <p className="text-slate-400">
                你也可以在游戏内手动确认「
                <span className="font-medium text-slate-200">{REPLAY_SETTING_PATH}</span>
                」已处于开启状态。
              </p>
            </>
          )}

          {(status === 'not_configured' || status === 'file_not_found') && (
            <>
              <p className="text-slate-200">
                {trimmedMessage ||
                  '未找到 PUBG 游戏配置文件或回放配置项。若尚未运行过 PUBG，请在首次进入大厅后确认开启回放录制。'}
              </p>
              <div className="rounded-lg border border-white/10 bg-[#181B23] px-3.5 py-2.5 text-slate-300">
                游戏内路径：
                <span className="ml-1 font-medium text-[#F5A623]">{REPLAY_SETTING_PATH}</span>
              </div>
            </>
          )}

          {status === 'enabled' && (
            <p className="text-emerald-200/95">
              {trimmedMessage ||
                '已确认 PUBG 回放（Demo）录制处于开启状态，每局结束后将自动解析回放并无损粗剪高光片段。'}
            </p>
          )}

          {ini_path && (
            <div className="rounded-lg border border-white/8 bg-[#0F1116] px-3 py-2 space-y-0.5">
              <div className="text-[10px] uppercase tracking-wider text-slate-500">
                配置文件路径
              </div>
              <p className="text-[11px] font-mono text-slate-400 break-all select-text">
                {ini_path}
              </p>
            </div>
          )}
        </div>

        {/* Footer actions */}
        <div className="flex flex-wrap items-center justify-end gap-2.5 border-t border-white/8 bg-[#0F1116]/60 px-5 py-3.5">
          {status === 'auto_enabled' || status === 'enabled' ? (
            <button
              type="button"
              onClick={dismissPubgReplayModal}
              className="inline-flex items-center gap-1.5 rounded-lg bg-[#10B981] px-4 py-1.5 text-xs font-semibold text-[#0F1116] hover:bg-[#34D399] shadow-[0_0_16px_rgba(16,185,129,0.22)] transition-colors cursor-pointer"
            >
              知道了
            </button>
          ) : status === 'disabled_while_running' ? (
            <>
              <button
                type="button"
                disabled={checking}
                onClick={dismissPubgReplayModal}
                className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3.5 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] disabled:opacity-50 transition-colors cursor-pointer"
              >
                稍后处理
              </button>
              <button
                type="button"
                disabled={checking}
                onClick={() => void handleRecheck(false)}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] px-3.5 py-1.5 text-xs font-semibold text-[#0F1116] hover:bg-[#FFB84D] shadow-[0_0_16px_rgba(245,166,35,0.22)] disabled:opacity-50 transition-colors cursor-pointer"
              >
                {checking ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                ) : (
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                )}
                我已开启，重新检查
              </button>
            </>
          ) : status === 'disabled' ? (
            <>
              <button
                type="button"
                disabled={checking}
                onClick={dismissPubgReplayModal}
                className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3.5 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] disabled:opacity-50 transition-colors cursor-pointer"
              >
                稍后处理
              </button>
              <button
                type="button"
                disabled={checking}
                onClick={() => void handleRecheck(true)}
                className="inline-flex items-center gap-1.5 rounded-lg bg-[#F5A623] px-3.5 py-1.5 text-xs font-semibold text-[#0F1116] hover:bg-[#FFB84D] disabled:opacity-50 transition-colors cursor-pointer"
              >
                {checking && <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />}
                立即自动开启
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                disabled={checking}
                onClick={dismissPubgReplayModal}
                className="inline-flex items-center gap-1.5 rounded-lg border border-white/10 bg-[#181B23] px-3.5 py-1.5 text-xs font-medium text-slate-200 hover:border-white/20 hover:bg-[#1E222D] disabled:opacity-50 transition-colors cursor-pointer"
              >
                稍后处理
              </button>
              <button
                type="button"
                disabled={checking}
                onClick={() => void handleRecheck(false)}
                className="inline-flex items-center gap-1.5 rounded-lg border border-[#F5A623]/40 bg-[#F5A623]/15 px-3.5 py-1.5 text-xs font-medium text-[#F5A623] hover:bg-[#F5A623] hover:text-[#0F1116] disabled:opacity-50 transition-colors cursor-pointer"
              >
                {checking ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
                ) : (
                  <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                )}
                重新检查
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}

export default PubgReplayAlertModal;
