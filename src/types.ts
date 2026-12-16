export type ProviderKind =
  | 'groq'
  | 'openRouter'
  | 'openAi'
  | 'anthropic'
  | 'gemini'
  | 'openCodeGo'
  | 'claudeCli'
  | 'codexCli'
  | 'acp';

export type SttMode =
  | 'auto'
  | 'groqWhisper'
  | 'geminiAudio'
  | 'openAiWhisper'
  | 'localCli';

export type RiskLevel = 'safe' | 'requiresConfirmation';

export type DesktopAction =
  | { type: 'respond'; text: string }
  | { type: 'click'; x: number; y: number; button?: string | null; doubleClick?: boolean | null }
  | { type: 'move'; x: number; y: number }
  | { type: 'drag'; fromX: number; fromY: number; toX: number; toY: number }
  | { type: 'typeText'; text: string }
  | { type: 'shortcut'; keys: string[] }
  | { type: 'pressKey'; key: string; modifiers?: string[] | null }
  | { type: 'keyDown'; key: string }
  | { type: 'keyUp'; key: string }
  | { type: 'clickElement'; elementIndex: number; button?: string | null; doubleClick?: boolean | null }
  | { type: 'focusWindow'; titleOrProcess: string }
  | { type: 'scroll'; delta: number }
  | { type: 'openApp'; name: string }
  | { type: 'openUrl'; url: string }
  | { type: 'wait'; durationMs: number }
  | {
      type: 'annotate';
      kind: string;
      x: number;
      y: number;
      width?: number | null;
      height?: number | null;
      toX?: number | null;
      toY?: number | null;
      label?: string | null;
      colorHex?: string | null;
    }
  | { type: 'clearAnnotations' };

export interface ScreenAnnotation {
  kind: string;
  x: number;
  y: number;
  width?: number | null;
  height?: number | null;
  toX?: number | null;
  toY?: number | null;
  label?: string | null;
  colorHex?: string | null;
}

export interface OverlayActivePayload {
  active: boolean;
  status?: string;
}

export interface StepStatusPayload {
  step: number;
  label: string;
}

export interface OverlayCursorPayload {
  x: number;
  y: number;
  lean: number;
  label?: string;
  clicking?: boolean;
  button?: string | null;
}

export interface OverlayRipplePayload {
  x: number;
  y: number;
  button?: string | null;
  doubleClick?: boolean | null;
}

export interface OverlayOrigin {
  originX: number;
  originY: number;
  width: number;
  height: number;
  scaleFactor: number;
}

export interface OverlayTrailPoint {
  x: number;
  y: number;
}

export interface OverlayTrailPayload {
  points: OverlayTrailPoint[];
  keyCombo?: string[];
}

export interface OverlayAnnotationsPayload {
  annotations: ScreenAnnotation[];
  clear?: boolean;
}

export type PermissionKind =
  | 'interactiveSession'
  | 'screenCapture'
  | 'microphone'
  | 'uiAutomationAndUipi'
  | 'computerUseConsent';

export interface PermissionItem {
  kind: PermissionKind;
  label: string;
  granted: boolean;
  required: boolean;
  canRequestInApp: boolean;
  settingsUri?: string | null;
  actionLabel?: string | null;
  detail: string;
}

export interface PermissionReport {
  allRequiredGranted: boolean;
  sessionId?: number | null;
  integrityLevel: string;
  isElevated: boolean;
  targetRequiresElevation: boolean;
  targetWindowLabel?: string | null;
  items: PermissionItem[];
}

export interface MouseMonitorState {
  x: number;
  y: number;
  leftDown: boolean;
  rightDown: boolean;
  middleDown: boolean;
  aiControlling: boolean;
  userOverrideActive: boolean;
  pauseReason?: string | null;
  lastUserEventMs: number;
}

export interface UiElementInfo {
  index: number;
  controlType: string;
  name: string;
  automationId?: string | null;
  valueRedacted?: string | null;
  isPassword: boolean;
  enabled: boolean;
  inWebContent: boolean;
  actions: string[];
  cx: number;
  cy: number;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface BrowserContext {
  isBrowser: boolean;
  browserName?: string | null;
  pageTitle?: string | null;
  url?: string | null;
  interactiveCount: number;
}

export interface ScreenContextPreview {
  activeWindowTitle?: string | null;
  activeProcess?: string | null;
  screenX: number;
  screenY: number;
  screenWidth: number;
  screenHeight: number;
  browserContext?: BrowserContext | null;
  uiElementCount: number;
  topElements: UiElementInfo[];
  captureAvailable: boolean;
  permissions: PermissionReport;
}

export interface SafetyPrivacyConfig {
  confirmSend: boolean;
  confirmDelete: boolean;
  confirmPay: boolean;
  confirmPublish: boolean;
  confirmShell: boolean;
  blockedApps: string[];
  secretRedactionEnabled: boolean;
  uiaFirstZeroScreenshot: boolean;
  localAuditOnly: boolean;
}

export interface PermissionConfig {
  computerUseConsented: boolean;
  lastPromptedAt?: string | null;
}

export interface CursorConfig {
  visible: boolean;
  showTrail: boolean;
  showKeyBadge: boolean;
  idleHideMs: number;
}

export interface WinDiveConfig {
  autonomyMode: string;
  activeProvider?: ProviderKind | null;
  activeModel?: string | null;
  sttMode?: SttMode | null;
  sttModel?: string | null;
  localSttPath?: string | null;
  customAcpCmd?: string | null;
  shareScreen: boolean;
  speakReplies: boolean;
  safetyPrivacy: SafetyPrivacyConfig;
  permissions: PermissionConfig;
  cursor: CursorConfig;
}

export interface PendingAction {
  id: string;
  summary: string;
  action: DesktopAction;
  risk: RiskLevel;
}

export interface TurnResponse {
  id: string;
  message: string;
  actions: DesktopAction[];
  pendingConfirmation?: PendingAction | null;
  providerUsed: string;
  modelUsed: string;
  localOnly: boolean;
  groundTruthSummary?: string | null;
  blockedByPermission?: PermissionReport | null;
}

export interface MemoryEntry {
  id: string;
  timestamp: string;
  prompt: string;
  response: string;
  provider: string;
}

export interface ProviderStatus {
  kind: ProviderKind;
  name: string;
  configured: boolean;
  isDirectApi: boolean;
  defaultModel: string;
  freeModels: string[];
  paidModels: string[];
  availableModels: string[];
  detail?: string | null;
}

export interface AcpAgentInfo {
  id: string;
  name: string;
  command: string;
  detected: boolean;
  detail: string;
}

export interface DoctorCheck {
  name: string;
  ok: boolean;
  detail: string;
}

export interface DoctorReport {
  checks: DoctorCheck[];
}

export interface AppEnabledPayload {
  enabled: boolean;
}

export interface AppStateSnapshot {
  activeProvider: ProviderKind;
  activeModel: string;
  sttMode: SttMode;
  sttModel: string;
  localSttPath: string;
  customAcpCmd: string;
  isRecording: boolean;
  isHandsFree: boolean;
  isRunningTurn?: boolean;
  appEnabled: boolean;
}

export type IslandMode = 'pill' | 'composer' | 'settings';
