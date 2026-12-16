import { useEffect, useRef, useState } from 'react';
import {
  Monitor,
  Send,
  ShieldAlert,
  Check,
  X,
  Terminal,
  Loader2,
  Eye,
  MousePointerClick,
  Play,
  Globe,
  Layers,
} from 'lucide-react';
import { PermissionBanner } from './PermissionBanner';
import type {
  DesktopAction,
  MouseMonitorState,
  PendingAction,
  PermissionKind,
  PermissionReport,
  ScreenContextPreview,
  TurnResponse,
} from '../types';

export interface FeedItem {
  id: string;
  prompt: string;
  timestamp?: string;
  isHistorical?: boolean;
  response?: TurnResponse;
  error?: string;
}

interface ComposerPanelProps {
  feed: FeedItem[];
  pendingAction: PendingAction | null;
  isThinking: boolean;
  stepStatus?: string | null;
  shareScreen: boolean;
  permissions: PermissionReport | null;
  mouseState: MouseMonitorState | null;
  screenPreview: ScreenContextPreview | null;
  onToggleShareScreen: () => void;
  onSubmitPrompt: (prompt: string) => Promise<void>;
  onStopActiveTurn?: () => void;
  onConfirmPending: (actionId: string) => Promise<void>;
  onCancelPending: (actionId: string) => Promise<void>;
  onRequestPermission: (kind: PermissionKind) => Promise<void>;
  onGrantComputerUse: () => Promise<void>;
  onResumeMouseTakeover: () => Promise<void>;
  onInspectScreen: () => Promise<void>;
}

function formatActionLabel(action: DesktopAction): string {
  switch (action.type) {
    case 'respond':
      return 'Respond';
    case 'click':
      return `Clicked (${action.x}, ${action.y})`;
    case 'clickElement':
      return `Clicked element #${action.elementIndex}`;
    case 'move':
      return `Moved (${action.x}, ${action.y})`;
    case 'drag':
      return `Dragged (${action.fromX}, ${action.fromY}) → (${action.toX}, ${action.toY})`;
    case 'typeText':
      return `Typed "${action.text.slice(0, 24)}${action.text.length > 24 ? '…' : ''}"`;
    case 'shortcut':
      return `Shortcut ${action.keys.join('+')}`;
    case 'pressKey':
      return action.modifiers && action.modifiers.length > 0
        ? `Key ${[...action.modifiers, action.key].join('+')}`
        : `Key ${action.key}`;
    case 'keyDown':
      return `KeyDown ${action.key}`;
    case 'keyUp':
      return `KeyUp ${action.key}`;
    case 'focusWindow':
      return `Focused "${action.titleOrProcess}"`;
    case 'scroll':
      return `Scrolled ${action.delta}`;
    case 'openApp':
      return `Opened ${action.name}`;
    case 'openUrl':
      return `Opened ${action.url.slice(0, 32)}${action.url.length > 32 ? '…' : ''}`;
    case 'wait':
      return `Waited ${action.durationMs}ms`;
    case 'annotate':
      return action.label ? `Marked "${action.label}"` : `Annotated (${action.kind})`;
    case 'clearAnnotations':
      return 'Cleared annotations';
  }
}

export function ComposerPanel({
  feed,
  pendingAction,
  isThinking,
  stepStatus,
  shareScreen,
  permissions,
  mouseState,
  screenPreview,
  onToggleShareScreen,
  onSubmitPrompt,
  onStopActiveTurn,
  onConfirmPending,
  onCancelPending,
  onRequestPermission,
  onGrantComputerUse,
  onResumeMouseTakeover,
  onInspectScreen,
}: ComposerPanelProps) {
  const [input, setInput] = useState('');
  const [inspecting, setInspecting] = useState(false);
  const [showPreviewCard, setShowPreviewCard] = useState(false);
  const [resuming, setResuming] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const feedEndRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    feedEndRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [feed, pendingAction, screenPreview, showPreviewCard]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = input.trim();
    if (!trimmed || isThinking) return;
    setInput('');
    await onSubmitPrompt(trimmed);
  };

  const handleWhatsOnScreen = async () => {
    if (isThinking) return;
    await onSubmitPrompt("What's on my screen right now? Explain what is visible and active.");
  };

  const handleInspectScreen = async () => {
    if (inspecting) return;
    setInspecting(true);
    try {
      await onInspectScreen();
      setShowPreviewCard(true);
    } catch {
      // Errors surfaced via status/banner if needed
    } finally {
      setInspecting(false);
    }
  };

  const handleResume = async () => {
    setResuming(true);
    try {
      await onResumeMouseTakeover();
    } finally {
      setResuming(false);
    }
  };

  const hasGlobalPermissionIssue = Boolean(
    permissions && (!permissions.allRequiredGranted || permissions.targetRequiresElevation),
  );

  return (
    <div
      className="mt-2 flex-1 min-h-0 rounded-2xl border border-white/12 shadow-[0_18px_48px_rgba(0,0,0,0.6)] backdrop-blur-xl flex flex-col overflow-hidden"
      style={{ backgroundColor: 'rgba(18, 18, 22, 0.94)' }}
    >
      {/* Quick Context & Control Strip */}
      <div className="px-3 py-1.5 border-b border-white/8 bg-black/25 flex flex-wrap items-center justify-between gap-1.5 text-[11px]">
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            disabled={isThinking}
            onClick={handleWhatsOnScreen}
            className="inline-flex items-center gap-1 px-2 py-1 rounded-lg bg-indigo-500/20 hover:bg-indigo-500/30 disabled:opacity-40 text-indigo-100 border border-indigo-400/35 transition-colors cursor-pointer"
          >
            <Eye className="h-3 w-3 text-cyan-300" />
            What&apos;s on screen?
          </button>

          <button
            type="button"
            disabled={inspecting}
            onClick={handleInspectScreen}
            title="Inspect live UI Automation & browser context without running an LLM turn"
            className="inline-flex items-center gap-1 px-2 py-1 rounded-lg bg-white/6 hover:bg-white/12 disabled:opacity-40 text-zinc-200 border border-white/10 transition-colors cursor-pointer"
          >
            {inspecting ? (
              <Loader2 className="h-3 w-3 animate-spin text-cyan-300" />
            ) : (
              <Layers className="h-3 w-3 text-zinc-300" />
            )}
            Inspect Screen
          </button>
        </div>

        {mouseState && (
          <div className="flex items-center gap-1.5 text-[10px] text-zinc-400">
            <MousePointerClick className="h-3 w-3 text-cyan-400" />
            <span className="tabular-nums">
              ({mouseState.x}, {mouseState.y})
            </span>
            {mouseState.aiControlling && !mouseState.userOverrideActive && (
              <span className="px-1.5 py-0.5 rounded-full bg-cyan-500/20 text-cyan-200 border border-cyan-400/35">
                AI Active
              </span>
            )}
          </div>
        )}
      </div>

      {/* Response Feed */}
      <div className="flex-1 overflow-y-auto p-3 space-y-2.5 text-xs">
        {/* Global Permission Banner when required Windows permissions/elevation are missing */}
        {hasGlobalPermissionIssue && permissions && (
          <PermissionBanner
            report={permissions}
            onRequestPermission={onRequestPermission}
            onGrantComputerUse={onGrantComputerUse}
            compact
          />
        )}

        {/* Mouse Takeover Banner */}
        {mouseState?.userOverrideActive && (
          <div className="rounded-xl border border-amber-400/45 bg-amber-500/12 px-3 py-2 flex items-center justify-between gap-2">
            <div className="min-w-0">
              <div className="text-[11px] font-semibold text-amber-200">
                Paused — User Mouse Takeover
              </div>
              <p className="text-[10px] text-amber-100/80 truncate">
                {mouseState.pauseReason ||
                  'Physical mouse movement detected; AI control yielded safely.'}
              </p>
            </div>
            <button
              type="button"
              disabled={resuming}
              onClick={handleResume}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] font-medium bg-amber-500/25 hover:bg-amber-500/35 text-amber-100 border border-amber-400/45 cursor-pointer shrink-0 disabled:opacity-50"
            >
              <Play className="h-3 w-3" />
              {resuming ? 'Resuming...' : 'Resume AI Control'}
            </button>
          </div>
        )}

        {/* Optional Inspect Screen Preview Card */}
        {showPreviewCard && screenPreview && (
          <div className="rounded-xl border border-cyan-400/30 bg-cyan-950/25 p-2.5 space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-1.5 text-[11px] font-semibold text-cyan-200">
                <Monitor className="h-3.5 w-3.5" />
                Live Screen &amp; UI Context
              </div>
              <button
                type="button"
                onClick={() => setShowPreviewCard(false)}
                className="text-zinc-400 hover:text-zinc-200 cursor-pointer"
                title="Hide preview"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>

            <div className="text-[11px] text-zinc-200 space-y-0.5">
              <div>
                <span className="text-zinc-400">Window:</span>{' '}
                {screenPreview.activeWindowTitle || 'Unknown'}{' '}
                {screenPreview.activeProcess ? (
                  <span className="text-zinc-400">({screenPreview.activeProcess})</span>
                ) : null}
              </div>
              <div className="text-[10px] text-zinc-400 flex flex-wrap items-center gap-x-2">
                <span>
                  Virtual Screen: ({screenPreview.screenX}, {screenPreview.screenY}){' '}
                  {screenPreview.screenWidth}×{screenPreview.screenHeight}
                </span>
                <span>· UI Elements: {screenPreview.uiElementCount}</span>
                <span>· Capture: {screenPreview.captureAvailable ? 'Ready' : 'Blocked'}</span>
              </div>
              {screenPreview.browserContext?.isBrowser && (
                <div className="flex items-center gap-1.5 text-[10px] text-cyan-200/90 pt-0.5">
                  <Globe className="h-3 w-3 shrink-0" />
                  <span className="truncate">
                    {screenPreview.browserContext.browserName || 'Browser'}
                    {screenPreview.browserContext.pageTitle
                      ? ` — ${screenPreview.browserContext.pageTitle}`
                      : ''}
                    {screenPreview.browserContext.url
                      ? ` (${screenPreview.browserContext.url})`
                      : ''}
                  </span>
                </div>
              )}
            </div>

            {screenPreview.topElements.length > 0 && (
              <div className="flex flex-wrap gap-1 pt-1">
                {screenPreview.topElements.slice(0, 6).map((el) => (
                  <span
                    key={el.index}
                    className="px-1.5 py-0.5 rounded bg-black/35 border border-white/10 text-[10px] text-zinc-300 truncate max-w-[165px]"
                    title={`[${el.index}] ${el.controlType}: ${el.name} @ (${el.cx}, ${el.cy})`}
                  >
                    [{el.index}] {el.name || el.controlType}
                  </span>
                ))}
              </div>
            )}
          </div>
        )}

        {feed.length === 0 && !pendingAction && (
          <div className="h-full flex flex-col items-center justify-center text-center text-zinc-400 px-6 py-8">
            <Terminal className="h-6 w-6 text-indigo-400/80 mb-2" />
            <p className="text-zinc-200 font-medium mb-1">Ask WinDive anything</p>
            <p className="text-[11px] text-zinc-400">
              Try &ldquo;What&apos;s on my screen?&rdquo;, &ldquo;open notepad&rdquo;, or toggle
              Share Screen for visual computer use.
            </p>
          </div>
        )}

        {feed.map((item) => (
          <div key={item.id} className="space-y-1.5">
            <div className="flex justify-end items-center gap-1.5">
              {item.isHistorical && (
                <span className="text-[9px] text-zinc-500 uppercase tracking-wider">Saved</span>
              )}
              <div className="max-w-[85%] rounded-xl rounded-br-sm bg-indigo-500/20 border border-indigo-400/25 px-3 py-1.5 text-zinc-100">
                {item.prompt}
              </div>
            </div>

            {item.error ? (
              <div className="rounded-xl rounded-bl-sm bg-rose-500/15 border border-rose-400/30 px-3 py-2 text-rose-200">
                {item.error}
              </div>
            ) : item.response ? (
              <div className="rounded-xl rounded-bl-sm bg-white/5 border border-white/8 px-3 py-2 text-zinc-200 space-y-1.5">
                <p className="whitespace-pre-wrap leading-relaxed text-zinc-100">
                  {item.response.message}
                </p>

                {item.response.groundTruthSummary && (
                  <div className="rounded-lg bg-black/30 border border-cyan-400/20 px-2 py-1 text-[10px] text-cyan-200/90">
                    <span className="font-semibold text-cyan-300">Observed: </span>
                    {item.response.groundTruthSummary}
                  </div>
                )}

                {item.response.blockedByPermission && (
                  <div className="pt-1">
                    <PermissionBanner
                      report={item.response.blockedByPermission}
                      onRequestPermission={onRequestPermission}
                      onGrantComputerUse={onGrantComputerUse}
                      compact
                    />
                  </div>
                )}

                {(() => {
                  const desktopActions = item.response.actions.filter(
                    (act) => act.type !== 'respond',
                  );
                  if (desktopActions.length === 0) return null;
                  const confirmed = !item.response.pendingConfirmation;
                  return (
                    <div className="flex flex-wrap gap-1 pt-1">
                      {desktopActions.map((act, idx) => (
                        <span
                          key={idx}
                          className={`inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] border ${
                            confirmed
                              ? 'bg-emerald-500/12 text-emerald-200 border-emerald-400/25'
                              : 'bg-white/8 text-zinc-300 border-white/10'
                          }`}
                        >
                          {confirmed && <Check className="h-2.5 w-2.5 shrink-0" />}
                          {formatActionLabel(act)}
                        </span>
                      ))}
                    </div>
                  );
                })()}

                <div className="text-[10px] text-zinc-500 flex items-center justify-between pt-0.5">
                  <span>
                    {item.response.providerUsed}
                    {item.response.modelUsed ? ` · ${item.response.modelUsed}` : ''}
                  </span>
                  {item.isHistorical && item.timestamp ? (
                    <span>{item.timestamp}</span>
                  ) : item.response.localOnly ? (
                    <span>Local fast-path</span>
                  ) : null}
                </div>
              </div>
            ) : null}
          </div>
        ))}

        {/* Inline Confirmation Card */}
        {pendingAction && (
          <div className="rounded-xl border border-amber-400/35 bg-amber-500/10 p-3 space-y-2">
            <div className="flex items-start gap-2">
              <ShieldAlert className="h-4 w-4 text-amber-300 shrink-0 mt-0.5" />
              <div className="min-w-0 flex-1">
                <p className="text-xs font-semibold text-amber-200">Confirmation Required</p>
                <p className="text-[11px] text-zinc-200 mt-0.5 break-words">
                  {pendingAction.summary}
                </p>
              </div>
            </div>
            <div className="flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={() => onCancelPending(pendingAction.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] bg-white/8 hover:bg-white/14 text-zinc-200 border border-white/10 cursor-pointer"
              >
                <X className="h-3 w-3" />
                Cancel
              </button>
              <button
                type="button"
                onClick={() => onConfirmPending(pendingAction.id)}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg text-[11px] font-medium bg-amber-500/25 hover:bg-amber-500/35 text-amber-100 border border-amber-400/40 cursor-pointer"
              >
                <Check className="h-3 w-3" />
                Allow
              </button>
            </div>
          </div>
        )}

        {/* Live autonomous step status */}
        {isThinking && (
          <div className="rounded-xl border border-indigo-400/30 bg-indigo-500/10 px-3 py-2 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 min-w-0">
              <Loader2 className="h-3.5 w-3.5 text-cyan-300 animate-spin shrink-0" />
              <span className="text-[11px] font-medium text-indigo-100 truncate">
                {stepStatus || 'Observing screen...'}
              </span>
            </div>
            {onStopActiveTurn && (
              <button
                type="button"
                onClick={onStopActiveTurn}
                className="px-2 py-0.5 rounded-md text-[10px] font-medium bg-rose-500/25 hover:bg-rose-500/35 text-rose-100 border border-rose-400/45 cursor-pointer shrink-0"
              >
                Stop (Esc)
              </button>
            )}
          </div>
        )}

        <div ref={feedEndRef} />
      </div>

      {/* Input Bar */}
      <form
        onSubmit={handleSubmit}
        className="border-t border-white/10 p-2.5 flex items-center gap-2 bg-black/20"
      >
        <button
          type="button"
          onClick={onToggleShareScreen}
          title="Include screenshot of active screen"
          className={`inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11px] font-medium border transition-colors shrink-0 cursor-pointer ${
            shareScreen
              ? 'bg-emerald-500/20 border-emerald-400/40 text-emerald-200'
              : 'bg-white/5 hover:bg-white/10 border-white/10 text-zinc-400'
          }`}
        >
          <Monitor className="h-3.5 w-3.5" />
          Screen
        </button>

        <input
          ref={inputRef}
          type="text"
          value={input}
          onChange={(e) => setInput(e.target.value)}
          placeholder="Type a command or ask about your screen..."
          className="flex-1 min-w-0 bg-transparent text-xs text-zinc-100 placeholder:text-zinc-500 focus:outline-none"
        />

        <button
          type="submit"
          disabled={!input.trim() || isThinking}
          className="h-7 w-7 rounded-lg flex items-center justify-center bg-indigo-500/80 hover:bg-indigo-500 disabled:opacity-40 text-white transition-colors shrink-0 cursor-pointer"
        >
          {isThinking ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Send className="h-3.5 w-3.5" />
          )}
        </button>
      </form>
    </div>
  );
}
