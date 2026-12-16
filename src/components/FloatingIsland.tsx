import {
  Mic,
  MicOff,
  MessageSquare,
  Settings,
  Sparkles,
  Loader2,
  AudioLines,
  Square,
  Power,
  Minus,
  X,
  ShieldAlert,
  MousePointerClick,
  Play,
  ArrowUpRight,
} from 'lucide-react';
import type { IslandMode, MouseMonitorState, PermissionReport, TurnResponse } from '../types';

interface FloatingIslandProps {
  mode: IslandMode;
  providerLabel: string;
  appEnabled: boolean;
  isListening: boolean;
  isHandsFree: boolean;
  isThinking: boolean;
  statusText?: string | null;
  stepStatus?: string | null;
  mouseState: MouseMonitorState | null;
  permissions: PermissionReport | null;
  pillReply: TurnResponse | null;
  onDismissPillReply: () => void;
  onOpenComposerWithReply: () => void;
  onResumeMouseTakeover: () => void;
  onOpenPermissionsSettings: () => void;
  onToggleMic: () => void;
  onToggleHandsFree: () => void;
  onToggleComposer: () => void;
  onToggleSettings: () => void;
  onToggleAppEnabled: () => void;
  onHideIsland: () => void;
  onQuitApp: () => void;
  onStopActiveTurn?: () => void;
}

export function FloatingIsland({
  mode,
  providerLabel,
  appEnabled,
  isListening,
  isHandsFree,
  isThinking,
  statusText,
  stepStatus,
  mouseState,
  permissions,
  pillReply,
  onDismissPillReply,
  onOpenComposerWithReply,
  onResumeMouseTakeover,
  onOpenPermissionsSettings,
  onToggleMic,
  onToggleHandsFree,
  onToggleComposer,
  onToggleSettings,
  onToggleAppEnabled,
  onHideIsland,
  onQuitApp,
  onStopActiveTurn,
}: FloatingIslandProps) {
  const userTakeover = Boolean(mouseState?.userOverrideActive);
  const hasPermissionIssue = Boolean(
    permissions && (!permissions.allRequiredGranted || permissions.targetRequiresElevation),
  );

  const subStatus = !appEnabled
    ? 'Turned Off (Ctrl+Shift+P)'
    : userTakeover
      ? 'Paused — User control'
      : isListening
        ? 'Listening...'
        : isThinking
          ? stepStatus || statusText || 'Thinking...'
          : isHandsFree
            ? statusText || 'Hands-Free On'
            : statusText || 'Ready';

  return (
    <div className="w-full flex flex-col gap-1.5">
      <div
        data-tauri-drag-region
        className="h-[56px] w-full rounded-full px-3 flex items-center justify-between gap-2 border border-white/12 shadow-[0_12px_40px_rgba(0,0,0,0.55)] backdrop-blur-xl select-none"
        style={{ backgroundColor: 'rgba(18, 18, 22, 0.90)' }}
      >
        {/* Left: Brand & live status */}
        <div data-tauri-drag-region className="flex items-center gap-2 min-w-0 flex-1 pl-1">
          <div
            data-tauri-drag-region
            className={`relative flex h-7 w-7 shrink-0 items-center justify-center rounded-full border ${
              !appEnabled || userTakeover
                ? 'border-amber-400/40 bg-amber-500/15 text-amber-300'
                : isListening
                  ? 'border-rose-400/50 bg-rose-500/20 text-rose-300'
                  : isHandsFree
                    ? 'border-emerald-400/50 bg-emerald-500/20 text-emerald-300'
                    : isThinking
                      ? 'border-sky-400/50 bg-sky-500/20 text-sky-300'
                      : 'border-indigo-400/40 bg-indigo-500/20 text-indigo-300'
            }`}
          >
            {isThinking && appEnabled && !userTakeover ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Sparkles className="h-3.5 w-3.5" />
            )}
            <span
              className={`absolute -right-0.5 -top-0.5 h-2 w-2 rounded-full ${
                !appEnabled || userTakeover
                  ? 'bg-amber-400'
                  : isListening
                    ? 'bg-rose-400 animate-ping'
                    : isHandsFree
                      ? 'bg-emerald-400 animate-pulse'
                      : isThinking
                        ? 'bg-sky-400 animate-pulse'
                        : 'bg-emerald-400'
              }`}
            />
          </div>

          <div data-tauri-drag-region className="flex flex-col min-w-0 flex-1">
            <div data-tauri-drag-region className="flex items-center gap-1.5">
              <span
                data-tauri-drag-region
                className="text-xs font-semibold tracking-tight text-zinc-100 leading-tight"
              >
                WinDive
              </span>
              {mouseState?.aiControlling && !userTakeover && (
                <span
                  title="AI is actively controlling mouse/keyboard"
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded-full text-[9px] font-semibold bg-cyan-500/20 text-cyan-200 border border-cyan-400/35"
                >
                  <MousePointerClick className="h-2.5 w-2.5" />
                  AI
                </span>
              )}
              {userTakeover && (
                <button
                  type="button"
                  onClick={onResumeMouseTakeover}
                  title="User mouse takeover active — click to resume AI control"
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded-full text-[9px] font-semibold bg-amber-500/25 hover:bg-amber-500/35 text-amber-100 border border-amber-400/45 cursor-pointer"
                >
                  <Play className="h-2 w-2" />
                  Resume
                </button>
              )}
              {hasPermissionIssue && (
                <button
                  type="button"
                  onClick={onOpenPermissionsSettings}
                  title="Windows permission or consent required"
                  className="inline-flex items-center gap-0.5 px-1.5 py-0.2 rounded-full text-[9px] font-semibold bg-amber-500/20 hover:bg-amber-500/30 text-amber-200 border border-amber-400/40 cursor-pointer"
                >
                  <ShieldAlert className="h-2.5 w-2.5" />
                  Perm
                </button>
              )}
            </div>
            <span
              data-tauri-drag-region
              className="text-[10px] text-zinc-400 truncate leading-tight"
              title={subStatus}
            >
              {subStatus}
            </span>
          </div>
        </div>

        {/* Center/Right: Controls */}
        <div className="flex items-center gap-1 shrink-0">
          {isThinking && onStopActiveTurn && (
            <button
              type="button"
              onClick={onStopActiveTurn}
              title="Stop autonomous run (Esc)"
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-full text-[11px] font-medium bg-rose-500/25 hover:bg-rose-500/35 text-rose-100 border border-rose-400/50 shadow-[0_0_16px_rgba(244,63,94,0.3)] transition-all cursor-pointer shrink-0"
            >
              <Square className="h-2.5 w-2.5 fill-current" />
              Stop
            </button>
          )}

          <button
            type="button"
            onClick={onToggleSettings}
            title="Active provider & settings"
            className="px-2 py-1 rounded-full text-[11px] font-medium bg-white/6 hover:bg-white/12 text-zinc-200 border border-white/10 transition-colors cursor-pointer max-w-[78px] truncate"
          >
            {providerLabel}
          </button>

          <button
            type="button"
            onClick={onToggleHandsFree}
            disabled={!appEnabled}
            title={isHandsFree ? 'Stop Hands-Free Voice' : 'Start Hands-Free Continuous Voice'}
            className={`h-7 w-7 rounded-full flex items-center justify-center border transition-all cursor-pointer disabled:opacity-40 ${
              isHandsFree
                ? 'bg-emerald-500/25 border-emerald-400/50 text-emerald-200 shadow-[0_0_16px_rgba(16,185,129,0.35)]'
                : 'bg-white/6 hover:bg-white/12 border-white/10 text-zinc-200'
            }`}
          >
            <AudioLines className="h-3.5 w-3.5" />
          </button>

          <button
            type="button"
            onClick={onToggleMic}
            disabled={!appEnabled}
            title="Voice command (Ctrl+Space)"
            className={`h-7 w-7 rounded-full flex items-center justify-center border transition-all cursor-pointer disabled:opacity-40 ${
              isListening
                ? 'bg-rose-500/25 border-rose-400/50 text-rose-200 shadow-[0_0_16px_rgba(244,63,94,0.35)]'
                : 'bg-white/6 hover:bg-white/12 border-white/10 text-zinc-200'
            }`}
          >
            {isListening ? <MicOff className="h-3.5 w-3.5" /> : <Mic className="h-3.5 w-3.5" />}
          </button>

          <button
            type="button"
            onClick={onToggleComposer}
            title="Command bar (Ctrl+Shift+J)"
            className={`h-7 w-7 rounded-full flex items-center justify-center border transition-all cursor-pointer ${
              mode === 'composer'
                ? 'bg-indigo-500/25 border-indigo-400/50 text-indigo-200'
                : 'bg-white/6 hover:bg-white/12 border-white/10 text-zinc-200'
            }`}
          >
            <MessageSquare className="h-3.5 w-3.5" />
          </button>

          <button
            type="button"
            onClick={onToggleSettings}
            title="Settings"
            className={`h-7 w-7 rounded-full flex items-center justify-center border transition-all cursor-pointer ${
              mode === 'settings'
                ? 'bg-indigo-500/25 border-indigo-400/50 text-indigo-200'
                : 'bg-white/6 hover:bg-white/12 border-white/10 text-zinc-200'
            }`}
          >
            <Settings className="h-3.5 w-3.5" />
          </button>

          <div className="h-4 w-px bg-white/12 mx-0.5" />

          <button
            type="button"
            onClick={onToggleAppEnabled}
            title="Turn Off / On (Ctrl+Shift+P)"
            className={`h-7 rounded-full flex items-center justify-center gap-1 border transition-all cursor-pointer ${
              appEnabled
                ? 'w-7 bg-emerald-500/20 hover:bg-emerald-500/30 border-emerald-400/45 text-emerald-300'
                : 'px-2 bg-amber-500/15 hover:bg-amber-500/25 border-amber-400/40 text-amber-200'
            }`}
          >
            <Power className="h-3.5 w-3.5 shrink-0" />
            {!appEnabled && <span className="text-[10px] font-semibold">Off</span>}
          </button>

          <button
            type="button"
            onClick={onHideIsland}
            title="Hide to Tray (Ctrl+Shift+H)"
            className="h-7 w-7 rounded-full flex items-center justify-center border bg-white/6 hover:bg-white/14 border-white/10 text-zinc-300 transition-colors cursor-pointer"
          >
            <Minus className="h-3.5 w-3.5" />
          </button>

          <button
            type="button"
            onClick={onQuitApp}
            title="Quit WinDive (Ctrl+Shift+Q)"
            className="h-7 w-7 rounded-full flex items-center justify-center border bg-white/6 hover:bg-rose-500/25 hover:border-rose-400/50 hover:text-rose-200 border-white/10 text-zinc-300 transition-colors cursor-pointer"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Readable multi-line AI reply card when in pill mode (hands-free / Q&A) */}
      {mode === 'pill' && pillReply && (
        <div
          className="rounded-2xl border border-indigo-400/35 px-3.5 py-2.5 shadow-[0_14px_36px_rgba(0,0,0,0.6)] backdrop-blur-xl flex flex-col gap-1.5"
          style={{ backgroundColor: 'rgba(18, 18, 24, 0.94)' }}
        >
          <div className="flex items-center justify-between gap-2 text-[10px]">
            <span className="font-semibold text-cyan-300 uppercase tracking-wider">
              AI Response · {pillReply.providerUsed}
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                onClick={onOpenComposerWithReply}
                className="inline-flex items-center gap-0.5 px-2 py-0.5 rounded-md bg-indigo-500/25 hover:bg-indigo-500/35 text-indigo-100 border border-indigo-400/35 cursor-pointer"
              >
                Open Chat
                <ArrowUpRight className="h-2.5 w-2.5" />
              </button>
              <button
                type="button"
                onClick={onDismissPillReply}
                title="Dismiss"
                className="p-0.5 rounded text-zinc-400 hover:text-zinc-200 cursor-pointer"
              >
                <X className="h-3 w-3" />
              </button>
            </div>
          </div>
          <p className="text-xs text-zinc-100 whitespace-pre-wrap leading-relaxed max-h-[68px] overflow-y-auto pr-1">
            {pillReply.message}
          </p>
        </div>
      )}
    </div>
  );
}
