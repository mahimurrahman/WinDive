import { useEffect, useMemo, useState } from 'react';
import {
  Bot,
  Mic,
  Activity,
  CheckCircle2,
  XCircle,
  KeyRound,
  Trash2,
  RefreshCw,
  Terminal,
  Eye,
  EyeOff,
  Volume2,
  AudioLines,
  Square,
  Power,
  X,
  ShieldCheck,
  ShieldAlert,
  MousePointerClick,
  Play,
  ExternalLink,
  ArrowUpRight,
  Lock,
} from 'lucide-react';
import type {
  AcpAgentInfo,
  AppStateSnapshot,
  DoctorReport,
  MemoryEntry,
  MouseMonitorState,
  PermissionItem,
  PermissionKind,
  PermissionReport,
  ProviderKind,
  ProviderStatus,
  SafetyPrivacyConfig,
  SttMode,
  WinDiveConfig,
} from '../types';

export type SettingsTab = 'agent' | 'voice' | 'safety' | 'memory';

interface SettingsPanelProps {
  initialTab?: SettingsTab;
  appState: AppStateSnapshot;
  appEnabled: boolean;
  appConfig: WinDiveConfig | null;
  permissions: PermissionReport | null;
  mouseState: MouseMonitorState | null;
  providers: ProviderStatus[];
  acpAgents: AcpAgentInfo[];
  memoryEntries: MemoryEntry[];
  doctorReport: DoctorReport | null;
  speakReplies: boolean;
  onToggleSpeakReplies: () => void;
  onConnectProvider: (kind: ProviderKind, apiKey: string, model: string) => Promise<string>;
  onRemoveProvider: (kind: ProviderKind) => Promise<void>;
  onSelectProvider: (kind: ProviderKind, model: string, customAcpCmd?: string) => Promise<void>;
  onFetchModels: (kind: ProviderKind) => Promise<string[]>;
  onTestCliProvider: (kind: ProviderKind, customCmd?: string) => Promise<string>;
  onSaveVoiceSettings: (
    mode: SttMode,
    sttModel: string,
    localSttPath: string,
  ) => Promise<void>;
  onToggleHandsFree: () => Promise<void>;
  onTestMic: () => Promise<string>;
  onStartVoiceTest: () => Promise<void>;
  onStopVoiceTest: () => Promise<string>;
  onRefreshMemory: () => Promise<void>;
  onClearMemory: () => Promise<void>;
  onRunDoctor: () => Promise<void>;
  onRefreshPermissions: () => Promise<void>;
  onRequestPermission: (kind: PermissionKind) => Promise<void>;
  onSetComputerUseConsent: (consented: boolean) => Promise<void>;
  onResumeMouseTakeover: () => Promise<void>;
  onUpdateSafetySettings: (safety: SafetyPrivacyConfig) => Promise<void>;
  onToggleAppEnabled: () => void;
  onQuitApp: () => void;
  onClose: () => void;
}

const DEFAULT_SAFETY: SafetyPrivacyConfig = {
  confirmSend: true,
  confirmDelete: true,
  confirmPay: true,
  confirmPublish: true,
  confirmShell: true,
  blockedApps: ['1Password.exe', 'Bitwarden.exe', 'KeePassXC.exe', 'WindowsSecurity.exe'],
  secretRedactionEnabled: true,
  uiaFirstZeroScreenshot: false,
  localAuditOnly: true,
};

const STT_OPTIONS: Array<{
  mode: SttMode;
  label: string;
  desc: string;
  models: string[];
  requiresKey?: ProviderKind;
}> = [
  {
    mode: 'auto',
    label: 'Auto (Smart Match)',
    desc: 'Uses saved Groq, Gemini, or OpenAI key automatically',
    models: ['auto'],
  },
  {
    mode: 'groqWhisper',
    label: 'Groq Whisper',
    desc: 'Ultra-fast cloud Whisper (uses Groq key)',
    models: ['whisper-large-v3-turbo', 'whisper-large-v3'],
    requiresKey: 'groq',
  },
  {
    mode: 'geminiAudio',
    label: 'Google Gemini Voice',
    desc: 'Multimodal audio transcription (uses Gemini key)',
    models: ['gemini-3.8-flash', 'gemini-flash-latest', 'gemini-4-neon'],
    requiresKey: 'gemini',
  },
  {
    mode: 'openAiWhisper',
    label: 'OpenAI Voice',
    desc: 'GPT-4o Mini Transcribe / Whisper-1 (uses OpenAI key)',
    models: ['gpt-4o-mini-transcribe', 'whisper-1'],
    requiresKey: 'openAi',
  },
  {
    mode: 'localCli',
    label: 'Local CLI',
    desc: 'Offline whisper-cli.exe',
    models: ['whisper-cli.exe'],
  },
];

function getPermissionActionLabel(item: PermissionItem): string {
  if (item.actionLabel && item.actionLabel.trim().length > 0) {
    return item.actionLabel;
  }
  switch (item.kind) {
    case 'computerUseConsent':
      return 'Allow Computer Use';
    case 'uiAutomationAndUipi':
      return 'Relaunch as Admin (UAC)';
    case 'screenCapture':
      return 'Open Settings';
    case 'microphone':
      return 'Open Settings';
    case 'interactiveSession':
      return 'Recheck';
  }
}

export function SettingsPanel({
  initialTab = 'agent',
  appState,
  appEnabled,
  appConfig,
  permissions,
  mouseState,
  providers,
  acpAgents,
  memoryEntries,
  doctorReport,
  speakReplies,
  onToggleSpeakReplies,
  onConnectProvider,
  onRemoveProvider,
  onSelectProvider,
  onFetchModels,
  onTestCliProvider,
  onSaveVoiceSettings,
  onToggleHandsFree,
  onTestMic,
  onStartVoiceTest,
  onStopVoiceTest,
  onRefreshMemory,
  onClearMemory,
  onRunDoctor,
  onRefreshPermissions,
  onRequestPermission,
  onSetComputerUseConsent,
  onResumeMouseTakeover,
  onUpdateSafetySettings,
  onToggleAppEnabled,
  onQuitApp,
  onClose,
}: SettingsPanelProps) {
  const [tab, setTab] = useState<SettingsTab>(initialTab);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);

  useEffect(() => {
    setTab(initialTab);
  }, [initialTab]);

  // Agent state
  const [apiKeys, setApiKeys] = useState<Record<string, string>>({});
  const [showKeys, setShowKeys] = useState<Record<string, boolean>>({});
  const [models, setModels] = useState<Record<string, string>>({});
  const [customModelMode, setCustomModelMode] = useState<Record<string, boolean>>({});
  const [customAcpCmd, setCustomAcpCmd] = useState(appState.customAcpCmd || '');

  // Voice state
  const [sttMode, setSttMode] = useState<SttMode>(appState.sttMode);
  const [sttModel, setSttModel] = useState<string>(appState.sttModel || 'whisper-large-v3-turbo');
  const [localSttPath, setLocalSttPath] = useState(appState.localSttPath || 'whisper-cli.exe');
  const [isTestingVoice, setIsTestingVoice] = useState(false);
  const [voiceTranscript, setVoiceTranscript] = useState<string | null>(null);

  // Safety & Privacy state synced from appConfig
  const [safetyDraft, setSafetyDraft] = useState<SafetyPrivacyConfig>(
    () => appConfig?.safetyPrivacy ?? DEFAULT_SAFETY,
  );
  const [blockedAppsText, setBlockedAppsText] = useState<string>(() =>
    (appConfig?.safetyPrivacy?.blockedApps ?? DEFAULT_SAFETY.blockedApps).join(', '),
  );

  useEffect(() => {
    if (appConfig?.safetyPrivacy) {
      setSafetyDraft(appConfig.safetyPrivacy);
      setBlockedAppsText(appConfig.safetyPrivacy.blockedApps.join(', '));
    }
  }, [appConfig]);

  const directProviders = providers.filter((p) => p.isDirectApi);
  const claudeCli = providers.find((p) => p.kind === 'claudeCli');
  const codexCli = providers.find((p) => p.kind === 'codexCli');

  const keyStatusMap = useMemo(() => {
    const map: Partial<Record<ProviderKind, boolean>> = {};
    for (const p of directProviders) {
      map[p.kind] = p.configured;
    }
    return map;
  }, [directProviders]);

  const runAction = async (key: string, fn: () => Promise<string | void>) => {
    setBusyKey(key);
    setNotice(null);
    try {
      const msg = await fn();
      if (msg) setNotice({ ok: true, text: msg });
    } catch (err) {
      setNotice({ ok: false, text: err instanceof Error ? err.message : String(err) });
    } finally {
      setBusyKey(null);
    }
  };

  const selectedSttSpec =
    STT_OPTIONS.find((opt) => opt.mode === sttMode) ?? STT_OPTIONS[0];

  const handleSelectSttMode = (mode: SttMode) => {
    setSttMode(mode);
    const spec = STT_OPTIONS.find((o) => o.mode === mode);
    if (spec && spec.models.length > 0) {
      setSttModel(spec.models[0]);
    }
  };

  const renderSttKeyBadge = () => {
    if (sttMode === 'auto') {
      const ready = Boolean(keyStatusMap.groq || keyStatusMap.gemini || keyStatusMap.openAi);
      const activeNames = [
        keyStatusMap.groq ? 'Groq' : null,
        keyStatusMap.gemini ? 'Gemini' : null,
        keyStatusMap.openAi ? 'OpenAI' : null,
      ]
        .filter(Boolean)
        .join(', ');
      return (
        <span
          className={`px-2 py-0.5 rounded-full text-[10px] border ${
            ready
              ? 'bg-emerald-500/15 text-emerald-300 border-emerald-400/30'
              : 'bg-amber-500/15 text-amber-300 border-amber-400/30'
          }`}
        >
          {ready ? `Ready (${activeNames})` : 'Add Groq, Gemini, or OpenAI key in Agent tab'}
        </span>
      );
    }
    if (selectedSttSpec.requiresKey) {
      const ok = Boolean(keyStatusMap[selectedSttSpec.requiresKey]);
      return (
        <span
          className={`px-2 py-0.5 rounded-full text-[10px] border ${
            ok
              ? 'bg-emerald-500/15 text-emerald-300 border-emerald-400/30'
              : 'bg-rose-500/15 text-rose-300 border-rose-400/30'
          }`}
        >
          {ok ? 'API Key Connected' : 'API Key Missing'}
        </span>
      );
    }
    return (
      <span className="px-2 py-0.5 rounded-full text-[10px] bg-white/8 text-zinc-300 border border-white/10">
        Offline CLI
      </span>
    );
  };

  const computerUseConsented = Boolean(appConfig?.permissions?.computerUseConsented);
  const hasPermissionIssue = Boolean(
    permissions && (!permissions.allRequiredGranted || permissions.targetRequiresElevation),
  );

  const handleToggleSafetyField = (
    field:
      | 'confirmSend'
      | 'confirmDelete'
      | 'confirmPay'
      | 'confirmPublish'
      | 'confirmShell'
      | 'secretRedactionEnabled',
  ) => {
    const parsedBlocked = blockedAppsText
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    const updated: SafetyPrivacyConfig = {
      ...safetyDraft,
      [field]: !safetyDraft[field],
      blockedApps: parsedBlocked,
    };
    setSafetyDraft(updated);
    runAction(`safety-${field}`, async () => {
      await onUpdateSafetySettings(updated);
      return 'Updated safety & privacy settings';
    });
  };

  return (
    <div
      className="mt-2 flex-1 min-h-0 rounded-2xl border border-white/12 shadow-[0_18px_48px_rgba(0,0,0,0.6)] backdrop-blur-xl flex flex-col overflow-hidden"
      style={{ backgroundColor: 'rgba(18, 18, 22, 0.94)' }}
    >
      {/* Tabs header */}
      <div className="flex items-center justify-between px-3 py-2 border-b border-white/10 bg-black/20">
        <div className="flex items-center gap-1 flex-wrap">
          {[
            { id: 'agent', label: 'Agent', icon: Bot },
            { id: 'voice', label: 'Voice', icon: Mic },
            {
              id: 'safety',
              label: 'Safety & Control',
              icon: hasPermissionIssue ? ShieldAlert : ShieldCheck,
              alert: hasPermissionIssue,
            },
            { id: 'memory', label: 'Memory & Doctor', icon: Activity },
          ].map(({ id, label, icon: Icon, alert }) => (
            <button
              key={id}
              type="button"
              onClick={() => {
                setTab(id as SettingsTab);
                setNotice(null);
              }}
              className={`inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11px] font-medium transition-colors cursor-pointer ${
                tab === id
                  ? 'bg-indigo-500/25 text-indigo-200 border border-indigo-400/35'
                  : alert
                    ? 'text-amber-200 bg-amber-500/10 hover:bg-amber-500/20 border border-amber-400/30'
                    : 'text-zinc-400 hover:text-zinc-200 hover:bg-white/6 border border-transparent'
              }`}
            >
              <Icon className="h-3.5 w-3.5" />
              {label}
            </button>
          ))}
        </div>

        <button
          type="button"
          onClick={onClose}
          className="text-[11px] text-zinc-400 hover:text-zinc-200 px-2 py-1 rounded-md hover:bg-white/6 cursor-pointer shrink-0"
        >
          Collapse
        </button>
      </div>

      {notice && (
        <div
          className={`mx-3 mt-2 px-3 py-1.5 rounded-lg text-[11px] border flex items-center gap-2 ${
            notice.ok
              ? 'bg-emerald-500/15 border-emerald-400/30 text-emerald-200'
              : 'bg-rose-500/15 border-rose-400/30 text-rose-200'
          }`}
        >
          {notice.ok ? (
            <CheckCircle2 className="h-3.5 w-3.5 shrink-0" />
          ) : (
            <XCircle className="h-3.5 w-3.5 shrink-0" />
          )}
          <span className="truncate">{notice.text}</span>
        </div>
      )}

      {/* Body */}
      <div className="flex-1 overflow-y-auto p-3 space-y-3 text-xs">
        {tab === 'agent' && (
          <>
            <div className="space-y-2">
              <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                Direct API Providers (Free Tier First)
              </h3>
              {directProviders.map((p) => {
                const isActive = appState.activeProvider === p.kind;
                const modelVal =
                  models[p.kind] ?? (isActive ? appState.activeModel : p.defaultModel);
                const keyVal = apiKeys[p.kind] ?? '';
                const isRevealed = Boolean(showKeys[p.kind]);
                const isCustom = Boolean(customModelMode[p.kind]);

                const freeSet = new Set(p.freeModels);
                const extraFree = p.availableModels.filter(
                  (m) => m.endsWith(':free') && !freeSet.has(m),
                );
                const allFree = [...p.freeModels, ...extraFree];
                const allFreeSet = new Set(allFree);

                const paidSet = new Set(p.paidModels);
                const extraPaid = p.availableModels.filter(
                  (m) => !allFreeSet.has(m) && !paidSet.has(m),
                );
                const allPaid = [...p.paidModels, ...extraPaid];
                const isSelectedFree = allFreeSet.has(modelVal);

                return (
                  <div
                    key={p.kind}
                    className={`rounded-xl border p-2.5 space-y-2 ${
                      isActive
                        ? 'border-indigo-400/45 bg-indigo-500/10'
                        : 'border-white/10 bg-white/[0.03]'
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-2 min-w-0">
                        <span className="font-semibold text-zinc-100">{p.name}</span>
                        {p.configured ? (
                          <span className="px-1.5 py-0.5 rounded-full text-[10px] bg-emerald-500/20 text-emerald-300 border border-emerald-400/30">
                            Connected
                          </span>
                        ) : (
                          <span className="px-1.5 py-0.5 rounded-full text-[10px] bg-white/8 text-zinc-400">
                            Not connected
                          </span>
                        )}
                        <span
                          className={`px-1.5 py-0.5 rounded-full text-[9px] font-semibold border ${
                            isSelectedFree
                              ? 'bg-emerald-500/15 text-emerald-300 border-emerald-400/30'
                              : 'bg-amber-500/15 text-amber-300 border-amber-400/30'
                          }`}
                        >
                          {isSelectedFree ? 'FREE' : 'PAID'}
                        </span>
                      </div>

                      <div className="flex items-center gap-1.5 shrink-0">
                        {p.configured && !isActive && (
                          <button
                            type="button"
                            disabled={busyKey === `select-${p.kind}`}
                            onClick={() =>
                              runAction(`select-${p.kind}`, async () => {
                                await onSelectProvider(p.kind, modelVal);
                                return `Switched active provider to ${p.name}`;
                              })
                            }
                            className="px-2 py-1 rounded-md text-[10px] font-medium bg-indigo-500/25 hover:bg-indigo-500/35 text-indigo-200 border border-indigo-400/30 cursor-pointer"
                          >
                            Use
                          </button>
                        )}
                        {isActive && (
                          <span className="px-2 py-1 rounded-md text-[10px] font-medium bg-indigo-500/30 text-indigo-100 border border-indigo-400/40">
                            Active
                          </span>
                        )}
                        {p.configured && (
                          <button
                            type="button"
                            disabled={busyKey === `remove-${p.kind}`}
                            onClick={() =>
                              runAction(`remove-${p.kind}`, async () => {
                                await onRemoveProvider(p.kind);
                                return `Removed ${p.name} API key`;
                              })
                            }
                            title="Remove API key"
                            className="p-1 rounded-md text-zinc-400 hover:text-rose-300 hover:bg-rose-500/15 cursor-pointer"
                          >
                            <Trash2 className="h-3.5 w-3.5" />
                          </button>
                        )}
                      </div>
                    </div>

                    <div className="grid grid-cols-1 sm:grid-cols-2 gap-1.5">
                      <div className="flex items-center gap-1.5 rounded-lg bg-black/30 border border-white/10 px-2 py-1">
                        <KeyRound className="h-3 w-3 text-zinc-500 shrink-0" />
                        <input
                          type={isRevealed ? 'text' : 'password'}
                          value={keyVal}
                          onChange={(e) =>
                            setApiKeys((prev) => ({ ...prev, [p.kind]: e.target.value }))
                          }
                          placeholder={p.configured ? '•••••••• (saved)' : `Paste ${p.name} API key`}
                          className="w-full bg-transparent text-[11px] text-zinc-100 placeholder:text-zinc-500 focus:outline-none"
                        />
                        <button
                          type="button"
                          onClick={() =>
                            setShowKeys((prev) => ({ ...prev, [p.kind]: !prev[p.kind] }))
                          }
                          title={isRevealed ? 'Hide API key' : 'Show API key'}
                          className="text-zinc-400 hover:text-zinc-200 cursor-pointer shrink-0"
                        >
                          {isRevealed ? (
                            <EyeOff className="h-3.5 w-3.5" />
                          ) : (
                            <Eye className="h-3.5 w-3.5" />
                          )}
                        </button>
                      </div>

                      <div className="flex items-center gap-1">
                        <select
                          value={isCustom ? '__custom__' : modelVal}
                          onChange={(e) => {
                            const val = e.target.value;
                            if (val === '__custom__') {
                              setCustomModelMode((prev) => ({ ...prev, [p.kind]: true }));
                              return;
                            }
                            setCustomModelMode((prev) => ({ ...prev, [p.kind]: false }));
                            setModels((prev) => ({ ...prev, [p.kind]: val }));
                            if (p.configured) {
                              runAction(`model-${p.kind}`, async () => {
                                await onSelectProvider(p.kind, val);
                                return `Updated ${p.name} model to ${val}`;
                              });
                            }
                          }}
                          className="flex-1 min-w-0 rounded-lg bg-black/40 border border-white/10 px-2 py-1 text-[11px] text-zinc-100 focus:outline-none"
                        >
                          {allFree.length > 0 && (
                            <optgroup label="Free / Free-Tier Models">
                              {allFree.map((m) => (
                                <option key={m} value={m} className="bg-zinc-900 text-zinc-100">
                                  [FREE] {m}
                                </option>
                              ))}
                            </optgroup>
                          )}
                          {allPaid.length > 0 && (
                            <optgroup label="Paid / Frontier Models">
                              {allPaid.map((m) => (
                                <option key={m} value={m} className="bg-zinc-900 text-zinc-100">
                                  [PAID] {m}
                                </option>
                              ))}
                            </optgroup>
                          )}
                          <option value="__custom__" className="bg-zinc-900 text-zinc-300">
                            Custom model ID...
                          </option>
                        </select>

                        {p.configured && (
                          <button
                            type="button"
                            disabled={busyKey === `fetch-${p.kind}`}
                            onClick={() =>
                              runAction(`fetch-${p.kind}`, async () => {
                                const fetched = await onFetchModels(p.kind);
                                return `Loaded ${fetched.length} models for ${p.name}`;
                              })
                            }
                            title="Refresh live models from provider"
                            className="p-1.5 rounded-lg bg-white/8 hover:bg-white/14 text-zinc-300 border border-white/10 cursor-pointer shrink-0"
                          >
                            <RefreshCw
                              className={`h-3 w-3 ${
                                busyKey === `fetch-${p.kind}` ? 'animate-spin' : ''
                              }`}
                            />
                          </button>
                        )}
                      </div>
                    </div>

                    {isCustom && (
                      <div className="flex items-center gap-1.5">
                        <input
                          type="text"
                          value={modelVal}
                          onChange={(e) =>
                            setModels((prev) => ({ ...prev, [p.kind]: e.target.value }))
                          }
                          placeholder="Enter custom model ID..."
                          className="flex-1 rounded-lg bg-black/30 border border-white/10 px-2 py-1 text-[11px] text-zinc-100 placeholder:text-zinc-500 focus:outline-none"
                        />
                        {p.configured && (
                          <button
                            type="button"
                            onClick={() =>
                              runAction(`apply-custom-${p.kind}`, async () => {
                                await onSelectProvider(p.kind, modelVal.trim());
                                return `Applied model ${modelVal.trim()}`;
                              })
                            }
                            className="px-2 py-1 rounded-md text-[10px] bg-indigo-500/25 text-indigo-100 border border-indigo-400/35 cursor-pointer"
                          >
                            Apply
                          </button>
                        )}
                      </div>
                    )}

                    <div className="flex justify-end">
                      <button
                        type="button"
                        disabled={!keyVal.trim() || busyKey === `connect-${p.kind}`}
                        onClick={() =>
                          runAction(`connect-${p.kind}`, async () => {
                            const detail = await onConnectProvider(
                              p.kind,
                              keyVal.trim(),
                              modelVal.trim(),
                            );
                            setApiKeys((prev) => ({ ...prev, [p.kind]: '' }));
                            return detail;
                          })
                        }
                        className="px-2.5 py-1 rounded-md text-[11px] font-medium bg-white/10 hover:bg-white/15 disabled:opacity-40 text-zinc-100 border border-white/10 cursor-pointer"
                      >
                        {busyKey === `connect-${p.kind}` ? 'Verifying...' : 'Connect & Verify'}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>

            {/* CLI & ACP Section */}
            <div className="space-y-2 pt-1">
              <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                CLI &amp; ACP Agents
              </h3>

              {[claudeCli, codexCli]
                .filter((p): p is ProviderStatus => Boolean(p))
                .map((p) => {
                  const isActive = appState.activeProvider === p.kind;
                  return (
                    <div
                      key={p.kind}
                      className={`rounded-xl border p-2.5 space-y-1.5 ${
                        isActive
                          ? 'border-indigo-400/45 bg-indigo-500/10'
                          : 'border-white/10 bg-white/[0.03]'
                      }`}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="min-w-0">
                          <div className="flex items-center gap-2">
                            <Terminal className="h-3.5 w-3.5 text-zinc-400 shrink-0" />
                            <span className="font-semibold text-zinc-100">{p.name}</span>
                            <span
                              className={`px-1.5 py-0.5 rounded-full text-[10px] ${
                                p.configured
                                  ? 'bg-emerald-500/20 text-emerald-300 border border-emerald-400/30'
                                  : 'bg-white/8 text-zinc-400'
                              }`}
                            >
                              {p.configured ? 'Detected' : 'Not detected'}
                            </span>
                          </div>
                          {p.detail && (
                            <p className="text-[10px] text-zinc-400 mt-0.5 truncate">{p.detail}</p>
                          )}
                        </div>

                        <div className="flex items-center gap-1.5 shrink-0">
                          <button
                            type="button"
                            disabled={busyKey === `test-${p.kind}`}
                            onClick={() =>
                              runAction(`test-${p.kind}`, () => onTestCliProvider(p.kind))
                            }
                            className="px-2 py-1 rounded-md text-[10px] bg-white/8 hover:bg-white/14 text-zinc-200 border border-white/10 cursor-pointer"
                          >
                            {busyKey === `test-${p.kind}` ? 'Testing...' : 'Test CLI'}
                          </button>
                          <button
                            type="button"
                            onClick={() =>
                              runAction(`select-${p.kind}`, async () => {
                                await onSelectProvider(p.kind, p.defaultModel);
                                return `Selected ${p.name}`;
                              })
                            }
                            className={`px-2.5 py-1 rounded-md text-[10px] font-medium border cursor-pointer ${
                              isActive
                                ? 'bg-indigo-500/30 text-indigo-100 border-indigo-400/40'
                                : 'bg-white/8 hover:bg-white/15 text-zinc-200 border-white/10'
                            }`}
                          >
                            {isActive ? 'Active' : 'Use'}
                          </button>
                        </div>
                      </div>
                    </div>
                  );
                })}

              {acpAgents.map((agent) => {
                const isSelectedPreset =
                  appState.activeProvider === 'acp' &&
                  appState.customAcpCmd.trim() === agent.command;
                return (
                  <div
                    key={agent.id}
                    className={`rounded-xl border p-2.5 space-y-1 ${
                      isSelectedPreset
                        ? 'border-indigo-400/45 bg-indigo-500/10'
                        : 'border-white/10 bg-white/[0.03]'
                    }`}
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <Terminal className="h-3.5 w-3.5 text-zinc-400 shrink-0" />
                          <span className="font-semibold text-zinc-100">{agent.name}</span>
                          <span
                            className={`px-1.5 py-0.5 rounded-full text-[10px] ${
                              agent.detected
                                ? 'bg-emerald-500/20 text-emerald-300 border border-emerald-400/30'
                                : 'bg-white/8 text-zinc-400'
                            }`}
                          >
                            {agent.detected ? 'Detected' : 'Not detected'}
                          </span>
                        </div>
                        <p className="text-[10px] text-zinc-400 mt-0.5 truncate">{agent.detail}</p>
                      </div>

                      <div className="flex items-center gap-1.5 shrink-0">
                        <button
                          type="button"
                          disabled={busyKey === `test-acp-${agent.id}`}
                          onClick={() =>
                            runAction(`test-acp-${agent.id}`, () =>
                              onTestCliProvider('acp', agent.command),
                            )
                          }
                          className="px-2 py-1 rounded-md text-[10px] bg-white/8 hover:bg-white/14 text-zinc-200 border border-white/10 cursor-pointer"
                        >
                          {busyKey === `test-acp-${agent.id}` ? 'Testing...' : 'Test CLI'}
                        </button>
                        <button
                          type="button"
                          onClick={() =>
                            runAction(`select-acp-${agent.id}`, async () => {
                              setCustomAcpCmd(agent.command);
                              await onSelectProvider('acp', 'default', agent.command);
                              return `Selected ACP agent: ${agent.name}`;
                            })
                          }
                          className={`px-2.5 py-1 rounded-md text-[10px] font-medium border cursor-pointer ${
                            isSelectedPreset
                              ? 'bg-indigo-500/30 text-indigo-100 border-indigo-400/40'
                              : 'bg-white/8 hover:bg-white/15 text-zinc-200 border-white/10'
                          }`}
                        >
                          {isSelectedPreset ? 'Active' : 'Use'}
                        </button>
                      </div>
                    </div>
                  </div>
                );
              })}

              <div className="rounded-xl border border-white/10 bg-white/[0.03] p-2.5 space-y-2">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-semibold text-zinc-100">Custom ACP Command</span>
                  <div className="flex items-center gap-1.5">
                    <button
                      type="button"
                      disabled={!customAcpCmd.trim() || busyKey === 'test-custom-acp'}
                      onClick={() =>
                        runAction('test-custom-acp', () =>
                          onTestCliProvider('acp', customAcpCmd.trim()),
                        )
                      }
                      className="px-2 py-1 rounded-md text-[10px] bg-white/8 hover:bg-white/14 disabled:opacity-40 text-zinc-200 border border-white/10 cursor-pointer"
                    >
                      Test CLI
                    </button>
                    <button
                      type="button"
                      disabled={!customAcpCmd.trim()}
                      onClick={() =>
                        runAction('select-custom-acp', async () => {
                          await onSelectProvider('acp', 'default', customAcpCmd.trim());
                          return `Selected Custom ACP: ${customAcpCmd.trim()}`;
                        })
                      }
                      className="px-2.5 py-1 rounded-md text-[10px] font-medium bg-white/10 hover:bg-white/15 disabled:opacity-40 text-zinc-100 border border-white/10 cursor-pointer"
                    >
                      Use
                    </button>
                  </div>
                </div>
                <input
                  type="text"
                  value={customAcpCmd}
                  onChange={(e) => setCustomAcpCmd(e.target.value)}
                  placeholder="Custom ACP command (e.g. opencode acp, cursor, devin)"
                  className="w-full rounded-lg bg-black/30 border border-white/10 px-2.5 py-1.5 text-[11px] text-zinc-100 placeholder:text-zinc-500 focus:outline-none"
                />
              </div>
            </div>
          </>
        )}

        {tab === 'voice' && (
          <div className="space-y-3">
            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3 space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <div className="font-semibold text-zinc-100 flex items-center gap-1.5">
                    <AudioLines className="h-3.5 w-3.5 text-emerald-400" />
                    Hands-Free Continuous Voice
                  </div>
                  <p className="text-[10px] text-zinc-400 mt-0.5">
                    Speak naturally without clicking — pauses auto-submit. Say &ldquo;stop
                    listening&rdquo; to turn off.
                  </p>
                </div>
                <button
                  type="button"
                  disabled={busyKey === 'hands-free'}
                  onClick={() => runAction('hands-free', onToggleHandsFree)}
                  className={`px-3 py-1.5 rounded-lg text-[11px] font-medium border cursor-pointer shrink-0 ${
                    appState.isHandsFree
                      ? 'bg-emerald-500/25 border-emerald-400/45 text-emerald-100'
                      : 'bg-white/10 hover:bg-white/15 border-white/10 text-zinc-100'
                  }`}
                >
                  {appState.isHandsFree ? 'Stop Hands-Free' : 'Start Hands-Free'}
                </button>
              </div>

              <div className="flex items-center justify-between gap-2 pt-2 border-t border-white/10">
                <div className="flex items-center gap-1.5 text-[11px] text-zinc-300">
                  <Volume2 className="h-3.5 w-3.5 text-indigo-300" />
                  Speak replies (TTS)
                </div>
                <button
                  type="button"
                  onClick={onToggleSpeakReplies}
                  className={`px-2.5 py-1 rounded-md text-[10px] font-medium border cursor-pointer ${
                    speakReplies
                      ? 'bg-indigo-500/25 border-indigo-400/40 text-indigo-100'
                      : 'bg-white/8 border-white/10 text-zinc-400'
                  }`}
                >
                  {speakReplies ? 'On' : 'Off'}
                </button>
              </div>
            </div>

            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3 space-y-3">
              <div className="flex items-center justify-between gap-2">
                <label className="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                  Voice-to-Text Backend
                </label>
                {renderSttKeyBadge()}
              </div>

              <div className="grid grid-cols-1 sm:grid-cols-2 gap-2">
                {STT_OPTIONS.map((opt) => (
                  <button
                    key={opt.mode}
                    type="button"
                    onClick={() => handleSelectSttMode(opt.mode)}
                    className={`p-2.5 rounded-xl border text-left cursor-pointer ${
                      sttMode === opt.mode
                        ? 'bg-indigo-500/20 border-indigo-400/45 text-indigo-100'
                        : 'bg-black/25 border-white/10 text-zinc-300 hover:bg-white/5'
                    }`}
                  >
                    <div className="font-semibold text-xs">{opt.label}</div>
                    <div className="text-[10px] text-zinc-400 mt-0.5">{opt.desc}</div>
                  </button>
                ))}
              </div>

              {selectedSttSpec.models.length > 1 && (
                <div className="space-y-1">
                  <label className="text-[11px] text-zinc-400">STT Model</label>
                  <select
                    value={sttModel}
                    onChange={(e) => setSttModel(e.target.value)}
                    className="w-full rounded-lg bg-black/40 border border-white/10 px-2.5 py-1.5 text-xs text-zinc-100 focus:outline-none"
                  >
                    {selectedSttSpec.models.map((m) => (
                      <option key={m} value={m} className="bg-zinc-900 text-zinc-100">
                        {m}
                      </option>
                    ))}
                  </select>
                </div>
              )}

              {sttMode === 'localCli' && (
                <div className="space-y-1">
                  <label className="text-[11px] text-zinc-400">Local Executable Path</label>
                  <input
                    type="text"
                    value={localSttPath}
                    onChange={(e) => setLocalSttPath(e.target.value)}
                    placeholder="C:\Tools\whisper-cli.exe"
                    className="w-full rounded-lg bg-black/30 border border-white/10 px-2.5 py-1.5 text-xs text-zinc-100 focus:outline-none"
                  />
                </div>
              )}

              <div className="flex flex-wrap items-center justify-between gap-2 pt-2 border-t border-white/10">
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    disabled={busyKey === 'test-mic'}
                    onClick={() => runAction('test-mic', onTestMic)}
                    className="px-2.5 py-1.5 rounded-lg text-[11px] bg-white/10 hover:bg-white/15 text-zinc-100 border border-white/10 cursor-pointer"
                  >
                    {busyKey === 'test-mic' ? 'Checking...' : 'Test Mic'}
                  </button>

                  <button
                    type="button"
                    disabled={busyKey === 'voice-test'}
                    onClick={async () => {
                      if (!isTestingVoice) {
                        setVoiceTranscript(null);
                        await runAction('voice-test', async () => {
                          await onSaveVoiceSettings(sttMode, sttModel, localSttPath.trim());
                          await onStartVoiceTest();
                          setIsTestingVoice(true);
                          return 'Recording... speak now and click Stop & Transcribe';
                        });
                      } else {
                        await runAction('voice-test', async () => {
                          const text = await onStopVoiceTest();
                          setIsTestingVoice(false);
                          setVoiceTranscript(text || '(No speech detected)');
                          return 'Transcription complete';
                        });
                      }
                    }}
                    className={`inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded-lg text-[11px] font-medium border cursor-pointer ${
                      isTestingVoice
                        ? 'bg-rose-500/25 border-rose-400/45 text-rose-100'
                        : 'bg-emerald-500/20 hover:bg-emerald-500/30 border-emerald-400/35 text-emerald-100'
                    }`}
                  >
                    {isTestingVoice ? (
                      <>
                        <Square className="h-3 w-3" />
                        Stop &amp; Transcribe
                      </>
                    ) : (
                      <>
                        <Mic className="h-3 w-3" />
                        Record &amp; Test Voice
                      </>
                    )}
                  </button>
                </div>

                <button
                  type="button"
                  disabled={busyKey === 'save-voice'}
                  onClick={() =>
                    runAction('save-voice', async () => {
                      await onSaveVoiceSettings(sttMode, sttModel, localSttPath.trim());
                      return 'Saved voice settings';
                    })
                  }
                  className="px-3 py-1.5 rounded-lg text-[11px] font-medium bg-indigo-500/30 hover:bg-indigo-500/40 text-indigo-100 border border-indigo-400/40 cursor-pointer"
                >
                  Save Voice Settings
                </button>
              </div>

              {voiceTranscript !== null && (
                <div className="rounded-lg bg-black/35 border border-white/10 p-2.5 space-y-1">
                  <div className="text-[10px] uppercase tracking-wider text-zinc-400">
                    Test Transcript
                  </div>
                  <p className="text-xs text-zinc-100 whitespace-pre-wrap">{voiceTranscript}</p>
                </div>
              )}
            </div>
          </div>
        )}

        {tab === 'safety' && (
          <div className="space-y-3">
            {/* Permissions & Elevation Card */}
            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3 space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-300 flex items-center gap-1.5">
                    <ShieldCheck className="h-3.5 w-3.5 text-cyan-300" />
                    Permissions &amp; Elevation
                  </h3>
                  {permissions && (
                    <p className="text-[10px] text-zinc-400 mt-0.5">
                      Session {permissions.sessionId ?? 'N/A'} · Integrity:{' '}
                      <span className="text-zinc-200 font-medium">
                        {permissions.integrityLevel}
                      </span>
                      {permissions.isElevated ? ' (Elevated Admin)' : ' (Standard User)'}
                    </p>
                  )}
                </div>
                <button
                  type="button"
                  disabled={busyKey === 'refresh-perms'}
                  onClick={() =>
                    runAction('refresh-perms', async () => {
                      await onRefreshPermissions();
                      return 'Refreshed Windows permissions';
                    })
                  }
                  className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[10px] bg-white/8 hover:bg-white/14 text-zinc-200 border border-white/10 cursor-pointer"
                >
                  <RefreshCw
                    className={`h-3 w-3 ${busyKey === 'refresh-perms' ? 'animate-spin' : ''}`}
                  />
                  Refresh
                </button>
              </div>

              {/* Explicit Computer-Use Host Consent toggle */}
              <div className="flex items-center justify-between gap-2 rounded-lg bg-black/30 border border-white/10 px-2.5 py-2">
                <div className="min-w-0">
                  <div className="text-[11px] font-medium text-zinc-100">
                    Computer-Use Host Consent
                  </div>
                  <p className="text-[10px] text-zinc-400">
                    Allow WinDive to perform mouse &amp; keyboard actions on your desktop.
                  </p>
                </div>
                <button
                  type="button"
                  disabled={busyKey === 'consent-toggle'}
                  onClick={() =>
                    runAction('consent-toggle', async () => {
                      await onSetComputerUseConsent(!computerUseConsented);
                      return !computerUseConsented
                        ? 'Computer-use host consent granted'
                        : 'Computer-use host consent revoked';
                    })
                  }
                  className={`px-2.5 py-1 rounded-md text-[10px] font-medium border cursor-pointer shrink-0 ${
                    computerUseConsented
                      ? 'bg-emerald-500/25 border-emerald-400/45 text-emerald-100'
                      : 'bg-amber-500/20 border-amber-400/40 text-amber-100'
                  }`}
                >
                  {computerUseConsented ? 'Allowed' : 'Disabled'}
                </button>
              </div>

              {permissions ? (
                <div className="space-y-1.5">
                  {permissions.items.map((item) => {
                    const needsUac =
                      item.kind === 'uiAutomationAndUipi' && permissions.targetRequiresElevation;
                    return (
                      <div
                        key={item.kind}
                        className="flex flex-wrap items-center justify-between gap-2 rounded-lg bg-black/25 border border-white/8 px-2.5 py-1.5"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5">
                            {item.granted && !needsUac ? (
                              <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400 shrink-0" />
                            ) : (
                              <Lock className="h-3.5 w-3.5 text-amber-300 shrink-0" />
                            )}
                            <span className="text-[11px] font-medium text-zinc-100">
                              {item.label}
                            </span>
                            <span
                              className={`text-[9px] px-1.5 py-0.2 rounded-full border ${
                                item.granted && !needsUac
                                  ? 'bg-emerald-500/15 text-emerald-300 border-emerald-400/30'
                                  : 'bg-amber-500/15 text-amber-200 border-amber-400/35'
                              }`}
                            >
                              {needsUac ? 'Elevation Needed' : item.granted ? 'Granted' : 'Missing'}
                            </span>
                          </div>
                          <p className="text-[10px] text-zinc-400 mt-0.5 break-words">
                            {item.detail}
                          </p>
                        </div>

                        {(!item.granted || needsUac) &&
                          (item.canRequestInApp || item.settingsUri) && (
                            <button
                              type="button"
                              disabled={busyKey === `perm-${item.kind}`}
                              onClick={() =>
                                runAction(`perm-${item.kind}`, async () => {
                                  if (item.kind === 'computerUseConsent') {
                                    await onSetComputerUseConsent(true);
                                  } else {
                                    await onRequestPermission(item.kind);
                                  }
                                  return `Requested ${item.label}`;
                                })
                              }
                              className="inline-flex items-center gap-1 px-2 py-1 rounded-md text-[10px] font-medium bg-indigo-500/25 hover:bg-indigo-500/35 text-indigo-100 border border-indigo-400/40 cursor-pointer shrink-0"
                            >
                              {item.settingsUri ? (
                                <ExternalLink className="h-3 w-3" />
                              ) : (
                                <ArrowUpRight className="h-3 w-3" />
                              )}
                              {getPermissionActionLabel(item)}
                            </button>
                          )}
                      </div>
                    );
                  })}
                </div>
              ) : (
                <p className="text-[11px] text-zinc-400">
                  Loading Windows permission diagnostics...
                </p>
              )}
            </div>

            {/* Mouse Monitor & AI Cursor Card */}
            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3 space-y-2.5">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-300 flex items-center gap-1.5">
                  <MousePointerClick className="h-3.5 w-3.5 text-cyan-300" />
                  Mouse Monitor &amp; AI Cursor
                </h3>
                {mouseState?.userOverrideActive && (
                  <button
                    type="button"
                    disabled={busyKey === 'resume-mouse'}
                    onClick={() =>
                      runAction('resume-mouse', async () => {
                        await onResumeMouseTakeover();
                        return 'Resumed AI mouse control';
                      })
                    }
                    className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[10px] font-medium bg-amber-500/25 hover:bg-amber-500/35 text-amber-100 border border-amber-400/45 cursor-pointer"
                  >
                    <Play className="h-3 w-3" />
                    Resume AI Control
                  </button>
                )}
              </div>

              {mouseState ? (
                <div className="grid grid-cols-2 sm:grid-cols-4 gap-2 text-[11px]">
                  <div className="rounded-lg bg-black/30 border border-white/8 px-2.5 py-1.5">
                    <div className="text-[9px] uppercase text-zinc-500">Pointer (X, Y)</div>
                    <div className="font-mono text-zinc-100 tabular-nums">
                      ({mouseState.x}, {mouseState.y})
                    </div>
                  </div>
                  <div className="rounded-lg bg-black/30 border border-white/8 px-2.5 py-1.5">
                    <div className="text-[9px] uppercase text-zinc-500">AI Controlling</div>
                    <div
                      className={
                        mouseState.aiControlling ? 'text-cyan-300 font-semibold' : 'text-zinc-400'
                      }
                    >
                      {mouseState.aiControlling ? 'Active' : 'Idle'}
                    </div>
                  </div>
                  <div className="rounded-lg bg-black/30 border border-white/8 px-2.5 py-1.5">
                    <div className="text-[9px] uppercase text-zinc-500">User Override</div>
                    <div
                      className={
                        mouseState.userOverrideActive
                          ? 'text-amber-300 font-semibold'
                          : 'text-emerald-300'
                      }
                    >
                      {mouseState.userOverrideActive ? 'Paused (User)' : 'Clear'}
                    </div>
                  </div>
                  <div className="rounded-lg bg-black/30 border border-white/8 px-2.5 py-1.5">
                    <div className="text-[9px] uppercase text-zinc-500">Overlay Cursor</div>
                    <div className="text-zinc-200">
                      {appConfig?.cursor?.visible ?? true ? 'Visible' : 'Hidden'} ·{' '}
                      {appConfig?.cursor?.showTrail ?? true ? 'Trail On' : 'Trail Off'}
                    </div>
                  </div>
                </div>
              ) : (
                <p className="text-[11px] text-zinc-400">
                  Waiting for live mouse monitor state...
                </p>
              )}
              {mouseState?.pauseReason && (
                <p className="text-[10px] text-amber-200/90">
                  Last pause reason: {mouseState.pauseReason}
                </p>
              )}
            </div>

            {/* Safety & Privacy Controls */}
            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3 space-y-2.5">
              <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-300">
                Safety &amp; Privacy Guardrails
              </h3>

              <div className="grid grid-cols-1 sm:grid-cols-2 gap-1.5">
                {(
                  [
                    ['confirmSend', 'Confirm before sending messages'],
                    ['confirmDelete', 'Confirm before deleting items'],
                    ['confirmPay', 'Confirm before payments/checkout'],
                    ['confirmPublish', 'Confirm before publishing/deploying'],
                    ['confirmShell', 'Confirm before shell/admin commands'],
                    ['secretRedactionEnabled', 'Redact passwords & secrets'],
                  ] as const
                ).map(([field, label]) => {
                  const enabled = safetyDraft[field];
                  return (
                    <button
                      key={field}
                      type="button"
                      disabled={busyKey === `safety-${field}`}
                      onClick={() => handleToggleSafetyField(field)}
                      className="flex items-center justify-between gap-2 rounded-lg bg-black/25 hover:bg-black/35 border border-white/8 px-2.5 py-1.5 text-left cursor-pointer"
                    >
                      <span className="text-[11px] text-zinc-200">{label}</span>
                      <span
                        className={`px-1.5 py-0.5 rounded text-[9px] font-semibold border shrink-0 ${
                          enabled
                            ? 'bg-emerald-500/20 text-emerald-300 border-emerald-400/35'
                            : 'bg-white/8 text-zinc-400 border-white/10'
                        }`}
                      >
                        {enabled ? 'ON' : 'OFF'}
                      </span>
                    </button>
                  );
                })}
              </div>

              <div className="space-y-1.5 pt-1">
                <label className="text-[11px] text-zinc-400">
                  Blocked Apps (never capture or automate, comma-separated)
                </label>
                <div className="flex items-center gap-1.5">
                  <input
                    type="text"
                    value={blockedAppsText}
                    onChange={(e) => setBlockedAppsText(e.target.value)}
                    placeholder="1Password.exe, Bitwarden.exe, KeePassXC.exe, WindowsSecurity.exe"
                    className="flex-1 rounded-lg bg-black/30 border border-white/10 px-2.5 py-1.5 text-[11px] text-zinc-100 placeholder:text-zinc-500 focus:outline-none"
                  />
                  <button
                    type="button"
                    disabled={busyKey === 'save-blocked-apps'}
                    onClick={() =>
                      runAction('save-blocked-apps', async () => {
                        const parsed = blockedAppsText
                          .split(',')
                          .map((s) => s.trim())
                          .filter(Boolean);
                        const updated: SafetyPrivacyConfig = {
                          ...safetyDraft,
                          blockedApps: parsed,
                        };
                        setSafetyDraft(updated);
                        await onUpdateSafetySettings(updated);
                        return 'Saved blocked apps & safety policy';
                      })
                    }
                    className="px-2.5 py-1.5 rounded-lg text-[11px] font-medium bg-indigo-500/30 hover:bg-indigo-500/40 text-indigo-100 border border-indigo-400/40 cursor-pointer shrink-0"
                  >
                    Save
                  </button>
                </div>
              </div>
            </div>
          </div>
        )}

        {tab === 'memory' && (
          <div className="space-y-3">
            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3 space-y-2">
              <div className="flex items-center justify-between">
                <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                  System Diagnostics
                </h3>
                <button
                  type="button"
                  disabled={busyKey === 'doctor'}
                  onClick={() => runAction('doctor', onRunDoctor)}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium bg-indigo-500/25 hover:bg-indigo-500/35 text-indigo-100 border border-indigo-400/35 cursor-pointer"
                >
                  <RefreshCw className={`h-3 w-3 ${busyKey === 'doctor' ? 'animate-spin' : ''}`} />
                  Run Doctor
                </button>
              </div>

              {doctorReport ? (
                <div className="space-y-1.5 pt-1">
                  {doctorReport.checks.map((chk, idx) => (
                    <div
                      key={idx}
                      className="flex items-start justify-between gap-2 rounded-lg bg-black/25 border border-white/8 px-2.5 py-1.5"
                    >
                      <div className="flex items-center gap-1.5 shrink-0">
                        {chk.ok ? (
                          <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" />
                        ) : (
                          <XCircle className="h-3.5 w-3.5 text-rose-400" />
                        )}
                        <span className="font-medium text-zinc-200">{chk.name}</span>
                      </div>
                      <span className="text-[10px] text-zinc-400 text-right">{chk.detail}</span>
                    </div>
                  ))}
                </div>
              ) : (
                <p className="text-[11px] text-zinc-400">
                  Click &ldquo;Run Doctor&rdquo; to verify Windows context, permissions, audio
                  devices, STT readiness, API keys, and CLI/ACP agents.
                </p>
              )}
            </div>

            <div className="rounded-xl border border-white/10 bg-white/[0.03] p-3 space-y-2">
              <div className="flex items-center justify-between">
                <h3 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-400">
                  Recent SQLite Memory ({memoryEntries.length})
                </h3>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => runAction('refresh-mem', onRefreshMemory)}
                    className="px-2 py-1 rounded-md text-[10px] bg-white/8 hover:bg-white/12 text-zinc-300 border border-white/10 cursor-pointer"
                  >
                    Refresh
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      runAction('clear-mem', async () => {
                        await onClearMemory();
                        return 'Cleared memory history';
                      })
                    }
                    className="px-2 py-1 rounded-md text-[10px] bg-rose-500/15 hover:bg-rose-500/25 text-rose-200 border border-rose-400/30 cursor-pointer"
                  >
                    Clear
                  </button>
                </div>
              </div>

              {memoryEntries.length === 0 ? (
                <p className="text-[11px] text-zinc-500">No turns recorded yet.</p>
              ) : (
                <div className="space-y-1.5 max-h-48 overflow-y-auto">
                  {memoryEntries.map((entry) => (
                    <div
                      key={entry.id}
                      className="rounded-lg bg-black/25 border border-white/8 p-2 space-y-1"
                    >
                      <div className="flex items-center justify-between text-[10px] text-zinc-500">
                        <span>{entry.provider}</span>
                        <span>{entry.timestamp}</span>
                      </div>
                      <p className="text-[11px] text-zinc-200 font-medium truncate">
                        {entry.prompt}
                      </p>
                      <p className="text-[10px] text-zinc-400 line-clamp-2">{entry.response}</p>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
      </div>

      {/* Power & Shortcuts Footer */}
      <div className="border-t border-white/10 bg-black/30 px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-[10px]">
        <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1 text-zinc-400">
          <span className="font-semibold text-zinc-300 uppercase tracking-wider">Shortcuts:</span>
          <span>
            <kbd className="px-1 py-0.5 rounded bg-white/8 text-zinc-200">Ctrl+Space</kbd> Voice
          </span>
          <span>
            <kbd className="px-1 py-0.5 rounded bg-white/8 text-zinc-200">Ctrl+Shift+J</kbd>{' '}
            Composer
          </span>
          <span>
            <kbd className="px-1 py-0.5 rounded bg-white/8 text-zinc-200">Ctrl+Shift+P</kbd> On/Off
          </span>
          <span>
            <kbd className="px-1 py-0.5 rounded bg-white/8 text-zinc-200">Ctrl+Shift+H</kbd>{' '}
            Hide/Show
          </span>
          <span>
            <kbd className="px-1 py-0.5 rounded bg-white/8 text-zinc-200">Ctrl+Shift+Q</kbd> Quit
          </span>
          <span>
            <kbd className="px-1 py-0.5 rounded bg-white/8 text-zinc-200">Esc</kbd> Stop Agent
          </span>
        </div>
        <div className="flex items-center gap-1.5 shrink-0">
          <button
            type="button"
            onClick={onToggleAppEnabled}
            className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium border cursor-pointer ${
              appEnabled
                ? 'bg-emerald-500/20 hover:bg-emerald-500/30 border-emerald-400/40 text-emerald-200'
                : 'bg-amber-500/20 hover:bg-amber-500/30 border-amber-400/40 text-amber-200'
            }`}
          >
            <Power className="h-3 w-3" />
            {appEnabled ? 'Turn Off' : 'Turn On'}
          </button>
          <button
            type="button"
            onClick={onQuitApp}
            className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-[11px] font-medium bg-rose-500/20 hover:bg-rose-500/30 border border-rose-400/40 text-rose-200 cursor-pointer"
          >
            <X className="h-3 w-3" />
            Quit WinDive
          </button>
        </div>
      </div>
    </div>
  );
}
