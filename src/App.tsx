import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { AgentOverlay } from './components/AgentOverlay';
import { FloatingIsland } from './components/FloatingIsland';
import { ComposerPanel, type FeedItem } from './components/ComposerPanel';
import { SettingsPanel, type SettingsTab } from './components/SettingsPanel';
import type {
  AcpAgentInfo,
  AppEnabledPayload,
  AppStateSnapshot,
  DoctorReport,
  IslandMode,
  MemoryEntry,
  MouseMonitorState,
  OverlayActivePayload,
  OverlayOrigin,
  OverlayTrailPayload,
  PendingAction,
  PermissionKind,
  PermissionReport,
  ProviderKind,
  ProviderStatus,
  SafetyPrivacyConfig,
  ScreenContextPreview,
  StepStatusPayload,
  SttMode,
  TurnResponse,
  WinDiveConfig,
} from './types';

const MODE_SIZES: Record<IslandMode, { width: number; height: number }> = {
  pill: { width: 550, height: 72 },
  composer: { width: 560, height: 470 },
  settings: { width: 600, height: 580 },
};

const DEFAULT_APP_STATE: AppStateSnapshot = {
  activeProvider: 'groq',
  activeModel: 'meta-llama/llama-4-scout-17b-16e-instruct',
  sttMode: 'auto',
  sttModel: 'whisper-large-v3-turbo',
  localSttPath: 'whisper-cli.exe',
  customAcpCmd: '',
  isRecording: false,
  isHandsFree: false,
  isRunningTurn: false,
  appEnabled: true,
};

function speakReplyIfEnabled(text: string, enabled: boolean) {
  if (!enabled || !text.trim() || typeof window === 'undefined' || !('speechSynthesis' in window)) {
    return;
  }
  try {
    window.speechSynthesis.cancel();
    const utterance = new SpeechSynthesisUtterance(text);
    utterance.rate = 1.05;
    window.speechSynthesis.speak(utterance);
  } catch {
    // Ignore TTS errors in restricted webviews
  }
}

function memoryToFeedItem(entry: MemoryEntry): FeedItem {
  return {
    id: `mem-${entry.id}`,
    prompt: entry.prompt,
    timestamp: entry.timestamp,
    isHistorical: true,
    response: {
      id: entry.id,
      message: entry.response,
      actions: [],
      providerUsed: entry.provider,
      modelUsed: '',
      localOnly: false,
    },
  };
}

export default function App() {
  if (typeof window !== 'undefined' && window.location.search.includes('view=overlay')) {
    return <AgentOverlay />;
  }
  return <MainIslandApp />;
}

function MainIslandApp() {
  const [mode, setMode] = useState<IslandMode>('pill');
  const [settingsTab, setSettingsTab] = useState<SettingsTab>('agent');
  const [appState, setAppState] = useState<AppStateSnapshot>(DEFAULT_APP_STATE);
  const [appConfig, setAppConfig] = useState<WinDiveConfig | null>(null);
  const [permissions, setPermissions] = useState<PermissionReport | null>(null);
  const [mouseState, setMouseState] = useState<MouseMonitorState | null>(null);
  const [screenPreview, setScreenPreview] = useState<ScreenContextPreview | null>(null);
  const [overlayOrigin, setOverlayOrigin] = useState<OverlayOrigin | null>(null);

  const [providers, setProviders] = useState<ProviderStatus[]>([]);
  const [acpAgents, setAcpAgents] = useState<AcpAgentInfo[]>([]);
  const [memoryEntries, setMemoryEntries] = useState<MemoryEntry[]>([]);
  const [doctorReport, setDoctorReport] = useState<DoctorReport | null>(null);

  const [isListening, setIsListening] = useState(false);
  const [isHandsFree, setIsHandsFree] = useState(false);
  const [appEnabled, setAppEnabled] = useState(true);
  const [speakReplies, setSpeakReplies] = useState(false);
  const [isThinking, setIsThinking] = useState(false);
  const [shareScreen, setShareScreen] = useState(true);
  const [statusText, setStatusText] = useState<string | null>(null);
  const [stepStatus, setStepStatus] = useState<string | null>(null);
  const [feed, setFeed] = useState<FeedItem[]>([]);
  const [pillReply, setPillReply] = useState<TurnResponse | null>(null);
  const [pendingAction, setPendingAction] = useState<PendingAction | null>(null);

  const historyHydratedRef = useRef(false);
  const configAppliedRef = useRef(false);
  const modeRef = useRef<IslandMode>('pill');

  useEffect(() => {
    modeRef.current = mode;
    if (mode !== 'pill') {
      setPillReply(null);
    }
  }, [mode]);

  const refreshPermissions = useCallback(async () => {
    try {
      const report = await invoke<PermissionReport>('get_windows_permissions');
      setPermissions(report);
    } catch {
      // Ignore if backend permission command is unavailable
    }
  }, []);

  const refreshAll = useCallback(async () => {
    try {
      const [stateRes, provsRes, agentsRes, memRes, cfgRes, permRes, mouseRes] =
        await Promise.allSettled([
          invoke<AppStateSnapshot>('get_app_state'),
          invoke<ProviderStatus[]>('list_provider_statuses'),
          invoke<AcpAgentInfo[]>('list_acp_agents'),
          invoke<MemoryEntry[]>('get_memory_entries', { limit: 25 }),
          invoke<WinDiveConfig>('get_app_config'),
          invoke<PermissionReport>('get_windows_permissions'),
          invoke<MouseMonitorState>('get_mouse_monitor_state'),
        ]);

      if (stateRes.status === 'fulfilled') {
        const state = stateRes.value;
        setAppState(state);
        setIsListening(state.isRecording);
        setIsHandsFree(state.isHandsFree);
        setAppEnabled(state.appEnabled ?? true);
      }
      if (provsRes.status === 'fulfilled') {
        setProviders(provsRes.value);
      }
      if (agentsRes.status === 'fulfilled') {
        setAcpAgents(agentsRes.value);
      }
      if (memRes.status === 'fulfilled') {
        const mem = memRes.value;
        setMemoryEntries(mem);
        if (!historyHydratedRef.current && mem.length > 0) {
          historyHydratedRef.current = true;
          const chronological = [...mem].reverse().map(memoryToFeedItem);
          setFeed((prev) => (prev.length === 0 ? chronological : prev));
        }
      }
      if (cfgRes.status === 'fulfilled') {
        const cfg = cfgRes.value;
        setAppConfig(cfg);
        if (!configAppliedRef.current) {
          configAppliedRef.current = true;
          setShareScreen(cfg.shareScreen ?? true);
          setSpeakReplies(cfg.speakReplies ?? false);
        }
      }
      if (permRes.status === 'fulfilled') {
        setPermissions(permRes.value);
      }
      if (mouseRes.status === 'fulfilled') {
        setMouseState(mouseRes.value);
      }
    } catch {
      // Ignore during initial boot if backend isn't ready yet
    }
  }, []);

  useEffect(() => {
    refreshAll();
  }, [refreshAll]);

  useEffect(() => {
    const base = MODE_SIZES[mode];
    const hasPillCard = mode === 'pill' && pillReply !== null;
    const width =
      mode === 'pill'
        ? hasPillCard
          ? 580
          : isThinking
            ? 620
            : !appEnabled
              ? 570
              : base.width
        : base.width;
    const height = hasPillCard ? 186 : base.height;
    invoke('resize_island', { width, height }).catch(() => {});
  }, [mode, isThinking, appEnabled, pillReply]);

  const handleToggleAppEnabled = useCallback(() => {
    const next = !appEnabled;
    invoke<boolean>('set_app_enabled', { enabled: next }).catch(() => {});
  }, [appEnabled]);

  const handleHideIsland = useCallback(() => {
    invoke('toggle_island_visibility').catch(() => {});
  }, []);

  const handleQuitApp = useCallback(() => {
    invoke('quit_app').catch(() => {});
  }, []);

  const handleStopActiveTurn = useCallback(() => {
    setStepStatus('Stopping...');
    setStatusText('Stopping...');
    invoke('cancel_active_turn').catch(() => {});
  }, []);

  const handleRequestPermission = useCallback(async (kind: PermissionKind) => {
    const updated = await invoke<PermissionReport>('request_windows_permission', { kind });
    setPermissions(updated);
  }, []);

  const handleSetComputerUseConsent = useCallback(
    async (consented: boolean) => {
      const updated = await invoke<PermissionReport>('set_computer_use_consent', { consented });
      setPermissions(updated);
      const cfg = await invoke<WinDiveConfig>('get_app_config').catch(() => null);
      if (cfg) setAppConfig(cfg);
    },
    [],
  );

  const handleResumeMouseTakeover = useCallback(async () => {
    await invoke('resume_from_mouse_takeover');
    const latest = await invoke<MouseMonitorState>('get_mouse_monitor_state').catch(() => null);
    if (latest) setMouseState(latest);
    setStatusText(null);
  }, []);

  const handleInspectScreen = useCallback(async () => {
    const preview = await invoke<ScreenContextPreview>('inspect_screen_context');
    setScreenPreview(preview);
    if (preview.permissions) {
      setPermissions(preview.permissions);
    }
  }, []);

  const handleSubmitPrompt = useCallback(
    async (prompt: string) => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
      setIsThinking(true);
      setStepStatus('Observing screen...');
      setStatusText('Observing screen...');
      try {
        const res = await invoke<TurnResponse>('submit_prompt', {
          prompt,
          shareScreen,
        });
        setFeed((prev) => [...prev, { id, prompt, response: res }]);
        setPendingAction(res.pendingConfirmation ?? null);
        if (res.blockedByPermission) {
          setPermissions(res.blockedByPermission);
          setMode('composer');
        } else if (modeRef.current === 'pill' && res.message.trim()) {
          setPillReply(res);
        }
        setStatusText(null);
        setStepStatus(null);
        speakReplyIfEnabled(res.message, speakReplies);
        const mem = await invoke<MemoryEntry[]>('get_memory_entries', { limit: 25 });
        setMemoryEntries(mem);
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setFeed((prev) => [...prev, { id, prompt, error: msg }]);
        setStatusText(null);
        setStepStatus(null);
      } finally {
        setIsThinking(false);
        refreshPermissions();
      }
    },
    [shareScreen, speakReplies, refreshPermissions],
  );

  const handleToggleMic = useCallback(async () => {
    if (isListening) {
      setIsListening(false);
      setIsThinking(true);
      setStatusText('Transcribing...');
      try {
        const transcript = await invoke<string>('stop_voice_and_transcribe');
        if (transcript.trim()) {
          setMode('composer');
          await handleSubmitPrompt(transcript.trim());
        } else {
          setStatusText('No speech detected');
        }
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setMode('composer');
        setFeed((prev) => [
          ...prev,
          { id: `${Date.now()}`, prompt: '[Voice]', error: msg },
        ]);
        setStatusText(null);
      } finally {
        setIsThinking(false);
      }
    } else {
      try {
        await invoke('start_voice_recording');
        setIsListening(true);
        setStatusText('Listening...');
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        setStatusText(msg);
        refreshPermissions();
      }
    }
  }, [isListening, handleSubmitPrompt, refreshPermissions]);

  const handleToggleHandsFree = useCallback(async () => {
    try {
      if (isHandsFree) {
        await invoke('stop_hands_free_voice');
        setIsHandsFree(false);
        setStatusText(null);
      } else {
        await invoke('start_hands_free_voice');
        setIsHandsFree(true);
        setStatusText('Hands-Free On');
      }
      await refreshAll();
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setStatusText(msg);
      refreshPermissions();
      throw err;
    }
  }, [isHandsFree, refreshAll, refreshPermissions]);

  useEffect(() => {
    const unlisteners: Array<() => void> = [];

    listen('windive://toggle-voice', () => {
      handleToggleMic();
    }).then((fn) => unlisteners.push(fn));

    listen('windive://open-composer', () => {
      setMode((prev) => (prev === 'composer' ? 'pill' : 'composer'));
    }).then((fn) => unlisteners.push(fn));

    listen('windive://open-settings', () => {
      setSettingsTab('agent');
      setMode('settings');
    }).then((fn) => unlisteners.push(fn));

    listen('windive://cancel', () => {
      setIsListening(false);
      setIsThinking(false);
      setStepStatus(null);
      setStatusText(null);
      setMode('pill');
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayActivePayload>('windive://overlay-active', (event) => {
      const payload = event.payload;
      if (payload.active) {
        setIsThinking(true);
        if (payload.status) {
          setStepStatus(payload.status);
          setStatusText(payload.status);
        }
      } else {
        setIsThinking(false);
        setStepStatus(null);
      }
    }).then((fn) => unlisteners.push(fn));

    listen<StepStatusPayload>('windive://step-status', (event) => {
      const { step, label } = event.payload;
      const text = label ? `Step ${step} · ${label}` : `Step ${step}`;
      setStepStatus(text);
      setStatusText(text);
    }).then((fn) => unlisteners.push(fn));

    listen<AppEnabledPayload>('windive://app-enabled', (event) => {
      const enabled = Boolean(event.payload.enabled);
      setAppEnabled(enabled);
      if (!enabled) {
        setIsHandsFree(false);
        setIsListening(false);
        setIsThinking(false);
        setStepStatus(null);
        setPillReply(null);
        setStatusText('Turned Off (Ctrl+Shift+P)');
        setMode((prev) => (prev === 'composer' ? 'pill' : prev));
      } else {
        setStatusText(null);
      }
    }).then((fn) => unlisteners.push(fn));

    listen<string>('windive://voice-transcript', (event) => {
      const text = event.payload;
      if (text) {
        setStatusText(`Heard: ${text.slice(0, 36)}`);
      }
    }).then((fn) => unlisteners.push(fn));

    listen<TurnResponse>('windive://hands-free-response', (event) => {
      const res = event.payload;
      setFeed((prev) => [
        ...prev,
        { id: res.id || `${Date.now()}`, prompt: '[Hands-Free]', response: res },
      ]);
      setPendingAction(res.pendingConfirmation ?? null);
      if (res.blockedByPermission) {
        setPermissions(res.blockedByPermission);
        setMode('composer');
      } else if (modeRef.current === 'pill' && res.message.trim()) {
        setPillReply(res);
      }
      setStatusText('Hands-Free On');
      speakReplyIfEnabled(res.message, speakReplies);
      invoke<MemoryEntry[]>('get_memory_entries', { limit: 25 })
        .then(setMemoryEntries)
        .catch(() => {});
    }).then((fn) => unlisteners.push(fn));

    listen('windive://hands-free-stopped', () => {
      setIsHandsFree(false);
      setStatusText(null);
      refreshAll();
    }).then((fn) => unlisteners.push(fn));

    listen<string>('windive://voice-error', (event) => {
      setStatusText(event.payload);
    }).then((fn) => unlisteners.push(fn));

    listen<MouseMonitorState>('windive://mouse-state', (event) => {
      setMouseState(event.payload);
      if (event.payload.userOverrideActive) {
        setStatusText('Paused — User control');
      }
    }).then((fn) => unlisteners.push(fn));

    listen<PermissionReport>('windive://permission-needed', (event) => {
      setPermissions(event.payload);
      if (modeRef.current === 'pill') {
        setMode('composer');
      }
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayOrigin>('windive://overlay-origin', (event) => {
      setOverlayOrigin(event.payload);
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayTrailPayload>('windive://overlay-trail', (event) => {
      if (event.payload?.keyCombo && event.payload.keyCombo.length > 0) {
        setStatusText(`Keys: ${event.payload.keyCombo.join('+')}`);
      }
    }).then((fn) => unlisteners.push(fn));

    return () => {
      unlisteners.forEach((fn) => fn());
    };
  }, [handleToggleMic, refreshAll, speakReplies]);

  // Keep overlayOrigin referenced so TS noUnusedLocals stays satisfied while exposing diagnostic info if needed
  void overlayOrigin;

  const activeProviderMeta = providers.find((p) => p.kind === appState.activeProvider);
  const providerLabel = activeProviderMeta?.name ?? 'Groq';

  return (
    <div className="h-screen w-screen p-2 flex flex-col bg-transparent overflow-hidden">
      <FloatingIsland
        mode={mode}
        providerLabel={providerLabel}
        appEnabled={appEnabled}
        isListening={isListening}
        isHandsFree={isHandsFree}
        isThinking={isThinking}
        statusText={statusText}
        stepStatus={stepStatus}
        mouseState={mouseState}
        permissions={permissions}
        pillReply={pillReply}
        onDismissPillReply={() => setPillReply(null)}
        onOpenComposerWithReply={() => {
          setPillReply(null);
          setMode('composer');
        }}
        onResumeMouseTakeover={() => {
          handleResumeMouseTakeover().catch(() => {});
        }}
        onOpenPermissionsSettings={() => {
          setSettingsTab('safety');
          setMode('settings');
        }}
        onToggleMic={handleToggleMic}
        onToggleHandsFree={() => {
          handleToggleHandsFree().catch(() => {});
        }}
        onToggleComposer={() => setMode((m) => (m === 'composer' ? 'pill' : 'composer'))}
        onToggleSettings={() => {
          setSettingsTab('agent');
          setMode((m) => (m === 'settings' ? 'pill' : 'settings'));
        }}
        onToggleAppEnabled={handleToggleAppEnabled}
        onHideIsland={handleHideIsland}
        onQuitApp={handleQuitApp}
        onStopActiveTurn={handleStopActiveTurn}
      />

      {mode === 'composer' && (
        <ComposerPanel
          feed={feed}
          pendingAction={pendingAction}
          isThinking={isThinking}
          stepStatus={stepStatus}
          shareScreen={shareScreen}
          permissions={permissions}
          mouseState={mouseState}
          screenPreview={screenPreview}
          onToggleShareScreen={() => setShareScreen((s) => !s)}
          onSubmitPrompt={handleSubmitPrompt}
          onStopActiveTurn={handleStopActiveTurn}
          onConfirmPending={async (actionId) => {
            const msg = await invoke<string>('confirm_pending_action', { actionId });
            setPendingAction(null);
            setFeed((prev) => [
              ...prev,
              {
                id: `${Date.now()}`,
                prompt: '[Confirmed]',
                response: {
                  id: actionId,
                  message: msg,
                  actions: [],
                  providerUsed: providerLabel,
                  modelUsed: appState.activeModel,
                  localOnly: false,
                },
              },
            ]);
          }}
          onCancelPending={async (actionId) => {
            await invoke('cancel_pending_action', { actionId });
            setPendingAction(null);
          }}
          onRequestPermission={handleRequestPermission}
          onGrantComputerUse={() => handleSetComputerUseConsent(true)}
          onResumeMouseTakeover={handleResumeMouseTakeover}
          onInspectScreen={handleInspectScreen}
        />
      )}

      {mode === 'settings' && (
        <SettingsPanel
          initialTab={settingsTab}
          appState={appState}
          appEnabled={appEnabled}
          appConfig={appConfig}
          permissions={permissions}
          mouseState={mouseState}
          providers={providers}
          acpAgents={acpAgents}
          memoryEntries={memoryEntries}
          doctorReport={doctorReport}
          speakReplies={speakReplies}
          onToggleSpeakReplies={() => setSpeakReplies((s) => !s)}
          onConnectProvider={async (kind: ProviderKind, apiKey: string, model: string) => {
            const detail = await invoke<string>('connect_api_provider', {
              kind,
              apiKey,
              model,
            });
            await refreshAll();
            return detail;
          }}
          onRemoveProvider={async (kind: ProviderKind) => {
            await invoke('remove_api_provider', { kind });
            await refreshAll();
          }}
          onSelectProvider={async (
            kind: ProviderKind,
            model: string,
            customAcpCmd?: string,
          ) => {
            await invoke('select_provider', {
              kind,
              model,
              customAcpCmd: customAcpCmd ?? null,
            });
            await refreshAll();
          }}
          onFetchModels={async (kind: ProviderKind) => {
            const models = await invoke<string[]>('fetch_provider_models', { kind });
            await refreshAll();
            return models;
          }}
          onTestCliProvider={async (kind: ProviderKind, customCmd?: string) => {
            return invoke<string>('test_cli_provider', {
              kind,
              customCmd: customCmd ?? null,
            });
          }}
          onSaveVoiceSettings={async (
            sttMode: SttMode,
            sttModel: string,
            localSttPath: string,
          ) => {
            await invoke('save_voice_settings', {
              mode: sttMode,
              sttModel,
              localSttPath,
            });
            await refreshAll();
          }}
          onToggleHandsFree={handleToggleHandsFree}
          onTestMic={async () => {
            return invoke<string>('test_mic');
          }}
          onStartVoiceTest={async () => {
            await invoke('start_voice_recording');
          }}
          onStopVoiceTest={async () => {
            return invoke<string>('stop_voice_and_transcribe');
          }}
          onRefreshMemory={async () => {
            const mem = await invoke<MemoryEntry[]>('get_memory_entries', { limit: 25 });
            setMemoryEntries(mem);
          }}
          onClearMemory={async () => {
            await invoke('clear_memory_entries');
            setMemoryEntries([]);
            setFeed((prev) => prev.filter((item) => !item.isHistorical));
          }}
          onRunDoctor={async () => {
            const report = await invoke<DoctorReport>('run_doctor');
            setDoctorReport(report);
          }}
          onRefreshPermissions={refreshPermissions}
          onRequestPermission={handleRequestPermission}
          onSetComputerUseConsent={handleSetComputerUseConsent}
          onResumeMouseTakeover={handleResumeMouseTakeover}
          onUpdateSafetySettings={async (safety: SafetyPrivacyConfig) => {
            const updatedCfg = await invoke<WinDiveConfig>('update_safety_settings', { safety });
            setAppConfig(updatedCfg);
          }}
          onToggleAppEnabled={handleToggleAppEnabled}
          onQuitApp={handleQuitApp}
          onClose={() => setMode('pill')}
        />
      )}
    </div>
  );
}
