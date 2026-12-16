import { ShieldAlert, ShieldCheck, Lock, ExternalLink, ArrowUpRight, MonitorCheck } from 'lucide-react';
import { useState } from 'react';
import type { PermissionItem, PermissionKind, PermissionReport } from '../types';

interface PermissionBannerProps {
  report: PermissionReport;
  onRequestPermission: (kind: PermissionKind) => Promise<void>;
  onGrantComputerUse: () => Promise<void>;
  compact?: boolean;
}

function getActionButtonLabel(item: PermissionItem): string {
  if (item.actionLabel && item.actionLabel.trim().length > 0) {
    return item.actionLabel;
  }
  switch (item.kind) {
    case 'computerUseConsent':
      return 'Allow Computer Use';
    case 'uiAutomationAndUipi':
      return 'Relaunch as Admin (UAC)';
    case 'screenCapture':
      return 'Open Screen Capture Settings';
    case 'microphone':
      return 'Open Microphone Settings';
    case 'interactiveSession':
      return 'Check Session';
  }
}

export function PermissionBanner({
  report,
  onRequestPermission,
  onGrantComputerUse,
  compact = false,
}: PermissionBannerProps) {
  const [busyKind, setBusyKind] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const missingItems = report.items.filter(
    (item) =>
      !item.granted ||
      (item.kind === 'uiAutomationAndUipi' && report.targetRequiresElevation),
  );

  if (missingItems.length === 0 && report.allRequiredGranted && !report.targetRequiresElevation) {
    return null;
  }

  const handleAction = async (item: PermissionItem) => {
    setBusyKind(item.kind);
    setError(null);
    try {
      if (item.kind === 'computerUseConsent') {
        await onGrantComputerUse();
      } else {
        await onRequestPermission(item.kind);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyKind(null);
    }
  };

  return (
    <div
      className={`rounded-xl border border-amber-400/35 bg-amber-500/10 ${
        compact ? 'p-2.5 space-y-2' : 'p-3 space-y-2.5'
      }`}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-start gap-2 min-w-0">
          <ShieldAlert className="h-4 w-4 text-amber-300 shrink-0 mt-0.5" />
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs font-semibold text-amber-100">
                {report.targetRequiresElevation
                  ? 'Elevated Window Requires UAC'
                  : 'Windows Permissions Needed'}
              </span>
              <span className="px-1.5 py-0.5 rounded-full text-[9px] font-medium bg-white/10 text-zinc-300 border border-white/10">
                {report.integrityLevel}
                {report.isElevated ? ' · Admin' : ''}
              </span>
            </div>
            {report.targetRequiresElevation && report.targetWindowLabel && (
              <p className="text-[11px] text-amber-200/90 mt-0.5">
                Target &ldquo;{report.targetWindowLabel}&rdquo; runs at higher integrity (UIPI).
                Relaunch WinDive as Administrator to control it.
              </p>
            )}
          </div>
        </div>
      </div>

      <div className="space-y-1.5">
        {missingItems.map((item) => {
          const isBusy = busyKind === item.kind;
          const isConsent = item.kind === 'computerUseConsent';
          const isUac = item.kind === 'uiAutomationAndUipi';
          return (
            <div
              key={item.kind}
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-black/30 border border-white/10 px-2.5 py-1.5"
            >
              <div className="min-w-0 flex-1">
                <div className="flex items-center gap-1.5">
                  {isConsent ? (
                    <MonitorCheck className="h-3 w-3 text-cyan-300 shrink-0" />
                  ) : (
                    <Lock className="h-3 w-3 text-amber-300 shrink-0" />
                  )}
                  <span className="text-[11px] font-medium text-zinc-100">{item.label}</span>
                  {item.required && (
                    <span className="text-[9px] px-1 py-0.2 rounded bg-amber-500/20 text-amber-200 border border-amber-400/25">
                      Required
                    </span>
                  )}
                </div>
                <p className="text-[10px] text-zinc-400 mt-0.5 break-words">{item.detail}</p>
              </div>

              {(item.canRequestInApp || item.settingsUri || isConsent) && (
                <button
                  type="button"
                  disabled={isBusy}
                  onClick={() => handleAction(item)}
                  className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[10px] font-medium border transition-colors cursor-pointer shrink-0 disabled:opacity-50 ${
                    isConsent
                      ? 'bg-emerald-500/25 hover:bg-emerald-500/35 text-emerald-100 border-emerald-400/40'
                      : isUac
                        ? 'bg-amber-500/25 hover:bg-amber-500/35 text-amber-100 border-amber-400/45'
                        : 'bg-indigo-500/25 hover:bg-indigo-500/35 text-indigo-100 border-indigo-400/40'
                  }`}
                >
                  {isConsent ? (
                    <ShieldCheck className="h-3 w-3" />
                  ) : item.settingsUri ? (
                    <ExternalLink className="h-3 w-3" />
                  ) : (
                    <ArrowUpRight className="h-3 w-3" />
                  )}
                  {isBusy ? 'Working...' : getActionButtonLabel(item)}
                </button>
              )}
            </div>
          );
        })}
      </div>

      {error && (
        <div className="text-[10px] text-rose-200 bg-rose-500/15 border border-rose-400/30 rounded-lg px-2 py-1">
          {error}
        </div>
      )}
    </div>
  );
}
