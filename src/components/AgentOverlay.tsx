import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import type {
  CursorConfig,
  MouseMonitorState,
  OverlayActivePayload,
  OverlayAnnotationsPayload,
  OverlayCursorPayload,
  OverlayOrigin,
  OverlayRipplePayload,
  OverlayTrailPayload,
  OverlayTrailPoint,
  ScreenAnnotation,
  StepStatusPayload,
  WinDiveConfig,
} from '../types';

interface RippleItem {
  id: string;
  x: number;
  y: number;
  button: string;
  doubleClick: boolean;
}

interface TimedAnnotation {
  id: string;
  ann: ScreenAnnotation;
  fading: boolean;
}

const DEFAULT_CURSOR_CONFIG: CursorConfig = {
  visible: true,
  showTrail: true,
  showKeyBadge: true,
  idleHideMs: 15000,
};

function normalizeAnnotationKind(kind: string): string {
  return kind.trim().toLowerCase().replace(/[_-]/g, '');
}

function hexToRgba(hex: string, alpha: number): string {
  const cleaned = hex.replace('#', '').trim();
  if (cleaned.length === 3) {
    const r = parseInt(cleaned[0] + cleaned[0], 16);
    const g = parseInt(cleaned[1] + cleaned[1], 16);
    const b = parseInt(cleaned[2] + cleaned[2], 16);
    if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) {
      return `rgba(${r}, ${g}, ${b}, ${alpha})`;
    }
  } else if (cleaned.length === 6) {
    const r = parseInt(cleaned.slice(0, 2), 16);
    const g = parseInt(cleaned.slice(2, 4), 16);
    const b = parseInt(cleaned.slice(4, 6), 16);
    if (!Number.isNaN(r) && !Number.isNaN(g) && !Number.isNaN(b)) {
      return `rgba(${r}, ${g}, ${b}, ${alpha})`;
    }
  }
  return `rgba(56, 189, 248, ${alpha})`;
}

function getRippleColors(button: string, doubleClick: boolean) {
  const norm = button.trim().toLowerCase();
  if (norm === 'right') {
    return {
      outerBorder: 'border-amber-300/90',
      innerBorder: 'border-orange-400/85',
      shadow: '0 0 18px rgba(251, 191, 36, 0.7), inset 0 0 10px rgba(249, 115, 22, 0.45)',
    };
  }
  if (norm === 'middle') {
    return {
      outerBorder: 'border-emerald-300/90',
      innerBorder: 'border-teal-400/85',
      shadow: '0 0 18px rgba(52, 211, 153, 0.7), inset 0 0 10px rgba(20, 184, 166, 0.45)',
    };
  }
  if (doubleClick) {
    return {
      outerBorder: 'border-indigo-300/95',
      innerBorder: 'border-violet-400/85',
      shadow: '0 0 20px rgba(129, 140, 248, 0.75), inset 0 0 12px rgba(167, 139, 250, 0.5)',
    };
  }
  return {
    outerBorder: 'border-cyan-300/90',
    innerBorder: 'border-indigo-400/80',
    shadow: '0 0 16px rgba(34, 211, 238, 0.65), inset 0 0 10px rgba(99, 102, 241, 0.45)',
  };
}

function formatKeyName(raw: string): string {
  const k = raw.trim();
  const lower = k.toLowerCase();
  if (lower === 'ctrl' || lower === 'control' || lower === 'lctrl' || lower === 'rctrl') {
    return 'Ctrl';
  }
  if (lower === 'alt' || lower === 'lalt' || lower === 'ralt') return 'Alt';
  if (lower === 'shift' || lower === 'lshift' || lower === 'rshift') return 'Shift';
  if (lower === 'win' || lower === 'lwin' || lower === 'rwin' || lower === 'meta') return 'Win';
  if (lower === 'esc' || lower === 'escape') return 'Esc';
  if (lower === 'enter' || lower === 'return') return 'Enter';
  if (lower === 'backspace') return 'Backspace';
  if (lower === 'pageup') return 'PgUp';
  if (lower === 'pagedown') return 'PgDn';
  if (k.length === 1) return k.toUpperCase();
  return k.charAt(0).toUpperCase() + k.slice(1);
}

export function AgentOverlay() {
  const [active, setActive] = useState(false);
  const [stepNumber, setStepNumber] = useState(0);
  const [statusLabel, setStatusLabel] = useState<string | null>(null);
  const [cursor, setCursor] = useState<OverlayCursorPayload | null>(null);
  const [cursorVisible, setCursorVisible] = useState(false);
  const [cursorOpacity, setCursorOpacity] = useState(false);
  const [trailPoints, setTrailPoints] = useState<OverlayTrailPoint[]>([]);
  const [keyCombo, setKeyCombo] = useState<string[]>([]);
  const [mouseState, setMouseState] = useState<MouseMonitorState | null>(null);
  const [ripples, setRipples] = useState<RippleItem[]>([]);
  const [annotations, setAnnotations] = useState<TimedAnnotation[]>([]);
  const [cursorConfig, setCursorConfig] = useState<CursorConfig>(DEFAULT_CURSOR_CONFIG);
  const [origin, setOrigin] = useState<OverlayOrigin>(() => ({
    originX: 0,
    originY: 0,
    width: typeof window !== 'undefined' ? window.screen.width : 1920,
    height: typeof window !== 'undefined' ? window.screen.height : 1080,
    scaleFactor: typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1,
  }));
  const [dpr, setDpr] = useState<number>(() =>
    typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1,
  );

  const timersRef = useRef<number[]>([]);
  const idleTimerRef = useRef<number | null>(null);
  const hideCleanupTimerRef = useRef<number | null>(null);
  const keyComboTimerRef = useRef<number | null>(null);
  const cursorConfigRef = useRef<CursorConfig>(DEFAULT_CURSOR_CONFIG);

  useEffect(() => {
    cursorConfigRef.current = cursorConfig;
  }, [cursorConfig]);

  useEffect(() => {
    const updateDpr = () => {
      setDpr(window.devicePixelRatio || 1);
    };
    window.addEventListener('resize', updateDpr);
    return () => window.removeEventListener('resize', updateDpr);
  }, []);

  useEffect(() => {
    invoke<WinDiveConfig>('get_app_config')
      .then((cfg) => {
        if (cfg?.cursor) {
          setCursorConfig(cfg.cursor);
        }
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    const unlisteners: Array<() => void> = [];

    const registerTimer = (fn: () => void, ms: number) => {
      const id = window.setTimeout(fn, ms);
      timersRef.current.push(id);
      return id;
    };

    const scheduleIdleHide = () => {
      if (idleTimerRef.current !== null) {
        window.clearTimeout(idleTimerRef.current);
        idleTimerRef.current = null;
      }
      if (hideCleanupTimerRef.current !== null) {
        window.clearTimeout(hideCleanupTimerRef.current);
        hideCleanupTimerRef.current = null;
      }
      const hideAfter = Math.max(1000, cursorConfigRef.current.idleHideMs || 15000);
      idleTimerRef.current = window.setTimeout(() => {
        setCursorOpacity(false);
        setTrailPoints([]);
        hideCleanupTimerRef.current = window.setTimeout(() => {
          setCursorVisible(false);
        }, 190);
      }, hideAfter);
    };

    const fadeOutCursorNow = () => {
      if (idleTimerRef.current !== null) {
        window.clearTimeout(idleTimerRef.current);
        idleTimerRef.current = null;
      }
      setCursorOpacity(false);
      setTrailPoints([]);
      if (hideCleanupTimerRef.current !== null) {
        window.clearTimeout(hideCleanupTimerRef.current);
      }
      hideCleanupTimerRef.current = window.setTimeout(() => {
        setCursorVisible(false);
      }, 190);
    };

    listen<OverlayOrigin>('windive://overlay-origin', (event) => {
      if (event.payload) {
        setOrigin(event.payload);
      }
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayActivePayload>('windive://overlay-active', (event) => {
      const payload = event.payload;
      setActive(Boolean(payload.active));
      if (payload.active) {
        if (payload.status) {
          setStatusLabel(payload.status);
        }
      } else {
        fadeOutCursorNow();
        setStepNumber(0);
        setStatusLabel(null);
      }
    }).then((fn) => unlisteners.push(fn));

    listen<StepStatusPayload>('windive://step-status', (event) => {
      const { step, label } = event.payload;
      setStepNumber(step);
      setStatusLabel(label || null);
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayCursorPayload>('windive://overlay-cursor', (event) => {
      const payload = event.payload;
      setCursor(payload);
      setCursorVisible(true);
      setCursorOpacity(true);
      setTrailPoints((prev) => {
        const last = prev[prev.length - 1];
        if (last && last.x === payload.x && last.y === payload.y) {
          return prev;
        }
        return [...prev.slice(-9), { x: payload.x, y: payload.y }];
      });
      scheduleIdleHide();
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayTrailPayload>('windive://overlay-trail', (event) => {
      const payload = event.payload;
      if (Array.isArray(payload.points) && payload.points.length > 0) {
        setTrailPoints(payload.points.slice(-10));
        setCursorVisible(true);
        setCursorOpacity(true);
        scheduleIdleHide();
      }
      if (Array.isArray(payload.keyCombo) && payload.keyCombo.length > 0) {
        setKeyCombo(payload.keyCombo);
        if (keyComboTimerRef.current !== null) {
          window.clearTimeout(keyComboTimerRef.current);
        }
        keyComboTimerRef.current = window.setTimeout(() => {
          setKeyCombo([]);
        }, 1800);
        scheduleIdleHide();
      }
    }).then((fn) => unlisteners.push(fn));

    listen<MouseMonitorState>('windive://mouse-state', (event) => {
      setMouseState(event.payload);
    }).then((fn) => unlisteners.push(fn));

    listen('windive://overlay-hide-cursor', () => {
      fadeOutCursorNow();
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayRipplePayload>('windive://overlay-ripple', (event) => {
      const id = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const item: RippleItem = {
        id,
        x: event.payload.x,
        y: event.payload.y,
        button: event.payload.button || 'left',
        doubleClick: Boolean(event.payload.doubleClick),
      };
      setRipples((prev) => [...prev.slice(-8), item]);
      registerTimer(() => {
        setRipples((prev) => prev.filter((r) => r.id !== id));
      }, 650);
    }).then((fn) => unlisteners.push(fn));

    listen<OverlayAnnotationsPayload>('windive://overlay-annotations', (event) => {
      const payload = event.payload;
      if (payload.clear) {
        setAnnotations([]);
        return;
      }
      const incoming = payload.annotations ?? [];
      if (incoming.length === 0) {
        return;
      }

      const batchIds: string[] = [];
      const created: TimedAnnotation[] = incoming.map((ann, idx) => {
        const id = `${Date.now()}-${idx}-${Math.random().toString(36).slice(2, 7)}`;
        batchIds.push(id);
        return { id, ann, fading: false };
      });

      setAnnotations((prev) => [...prev, ...created]);

      registerTimer(() => {
        setAnnotations((prev) =>
          prev.map((item) => (batchIds.includes(item.id) ? { ...item, fading: true } : item)),
        );
      }, 4400);

      registerTimer(() => {
        setAnnotations((prev) => prev.filter((item) => !batchIds.includes(item.id)));
      }, 5000);
    }).then((fn) => unlisteners.push(fn));

    return () => {
      unlisteners.forEach((fn) => fn());
      timersRef.current.forEach((id) => window.clearTimeout(id));
      timersRef.current = [];
      if (idleTimerRef.current !== null) window.clearTimeout(idleTimerRef.current);
      if (hideCleanupTimerRef.current !== null) window.clearTimeout(hideCleanupTimerRef.current);
      if (keyComboTimerRef.current !== null) window.clearTimeout(keyComboTimerRef.current);
    };
  }, []);

  const effectiveDpr = origin.scaleFactor > 0 ? origin.scaleFactor : dpr;
  const toCssX = (px: number) => (px - origin.originX) / effectiveDpr;
  const toCssY = (px: number) => (px - origin.originY) / effectiveDpr;
  const toCssLen = (len: number) => len / effectiveDpr;

  const leanDeg = cursor
    ? Math.max(-22, Math.min(22, (cursor.lean * 180) / Math.PI))
    : 0;

  const userPaused = Boolean(mouseState?.userOverrideActive);
  const hudText = userPaused
    ? 'Paused — User control'
    : stepNumber > 0 && statusLabel
      ? `Step ${stepNumber} · ${statusLabel}`
      : statusLabel || 'Observing screen...';

  const cursorBadgeText = userPaused
    ? 'Paused — User control'
    : cursor?.label || statusLabel || 'AI Control';

  const showCursorLayer = cursorConfig.visible && cursorVisible && cursor;
  const showTrailLayer = cursorConfig.visible && cursorConfig.showTrail && trailPoints.length > 1;

  return (
    <div className="fixed inset-0 w-screen h-screen pointer-events-none select-none overflow-hidden bg-transparent">
      {/* Subtle pulsing edge vignette glow when active or paused by user override */}
      <div
        className={`fixed inset-0 pointer-events-none transition-opacity duration-300 ${
          active || userPaused ? 'opacity-100 windive-vignette' : 'opacity-0'
        }`}
        style={
          userPaused
            ? {
                boxShadow:
                  'inset 0 0 46px 8px rgba(245, 158, 11, 0.28), inset 0 0 18px 2px rgba(251, 191, 36, 0.22)',
                border: '1px solid rgba(251, 191, 36, 0.4)',
              }
            : {
                boxShadow:
                  'inset 0 0 46px 8px rgba(99, 102, 241, 0.28), inset 0 0 18px 2px rgba(34, 211, 238, 0.24)',
                border: '1px solid rgba(129, 140, 248, 0.3)',
              }
        }
      />

      {/* Compact floating HUD badge at top-right */}
      {(active || userPaused) && (
        <div
          className={`fixed top-4 right-5 flex items-center gap-2.5 rounded-full px-3.5 py-1.5 border shadow-[0_8px_30px_rgba(0,0,0,0.45)] backdrop-blur-xl ${
            userPaused ? 'border-amber-400/50' : 'border-indigo-400/35'
          }`}
          style={{ backgroundColor: 'rgba(15, 16, 24, 0.88)' }}
        >
          <span className="relative flex h-2.5 w-2.5 shrink-0">
            <span
              className={`animate-ping absolute inline-flex h-full w-full rounded-full opacity-75 ${
                userPaused ? 'bg-amber-400' : 'bg-cyan-400'
              }`}
            />
            <span
              className={`relative inline-flex rounded-full h-2.5 w-2.5 ${
                userPaused ? 'bg-amber-400' : 'bg-indigo-400'
              }`}
            />
          </span>
          <span className="text-xs font-medium text-zinc-100 tracking-tight max-w-[300px] truncate">
            {hudText}
          </span>
          <span className="text-[10px] font-medium px-1.5 py-0.5 rounded-full bg-white/8 text-zinc-300 border border-white/10">
            {userPaused ? 'User Mouse Active' : 'Esc to stop'}
          </span>
        </div>
      )}

      {/* Motion trail SVG layer (fading 10-point breadcrumb trail) */}
      {showTrailLayer && (
        <svg className="fixed inset-0 w-full h-full pointer-events-none overflow-visible">
          <defs>
            <linearGradient id="windive-trail-grad" x1="0%" y1="0%" x2="100%" y2="0%">
              <stop offset="0%" stopColor="rgba(56, 189, 248, 0.05)" />
              <stop offset="100%" stopColor="rgba(129, 140, 248, 0.72)" />
            </linearGradient>
          </defs>
          <polyline
            fill="none"
            stroke="url(#windive-trail-grad)"
            strokeWidth="2.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            points={trailPoints
              .map((pt) => `${toCssX(pt.x).toFixed(1)},${toCssY(pt.y).toFixed(1)}`)
              .join(' ')}
          />
          {trailPoints.map((pt, idx) => {
            const ratio = (idx + 1) / trailPoints.length;
            return (
              <circle
                key={`${idx}-${pt.x}-${pt.y}`}
                cx={toCssX(pt.x)}
                cy={toCssY(pt.y)}
                r={1.5 + ratio * 2.5}
                fill={userPaused ? '#fbbf24' : '#67e8f9'}
                opacity={0.12 + ratio * 0.65}
              />
            );
          })}
        </svg>
      )}

      {/* Spatial Ink SVG layer for arrows */}
      <svg className="fixed inset-0 w-full h-full pointer-events-none overflow-visible">
        <defs>
          {annotations
            .filter((item) => normalizeAnnotationKind(item.ann.kind) === 'arrow')
            .map((item) => {
              const color = item.ann.colorHex || '#38bdf8';
              return (
                <marker
                  key={`marker-${item.id}`}
                  id={`arrow-head-${item.id}`}
                  markerWidth="10"
                  markerHeight="10"
                  refX="8"
                  refY="3.5"
                  orient="auto"
                >
                  <polygon points="0 0, 10 3.5, 0 7" fill={color} />
                </marker>
              );
            })}
        </defs>

        {annotations.map((item) => {
          const kind = normalizeAnnotationKind(item.ann.kind);
          if (kind !== 'arrow') return null;
          const color = item.ann.colorHex || '#38bdf8';
          const x1 = toCssX(item.ann.x);
          const y1 = toCssY(item.ann.y);
          const x2 = toCssX(item.ann.toX ?? item.ann.x + 80);
          const y2 = toCssY(item.ann.toY ?? item.ann.y + 40);
          return (
            <g
              key={item.id}
              className={`transition-opacity duration-500 ${
                item.fading ? 'opacity-0' : 'opacity-100'
              }`}
            >
              <line
                x1={x1}
                y1={y1}
                x2={x2}
                y2={y2}
                stroke={color}
                strokeWidth="3"
                strokeLinecap="round"
                markerEnd={`url(#arrow-head-${item.id})`}
                style={{
                  filter: `drop-shadow(0 0 8px ${hexToRgba(color, 0.7)})`,
                }}
              />
            </g>
          );
        })}
      </svg>

      {/* Spatial Ink HTML overlay annotations */}
      {annotations.map((item) => {
        const { ann, fading, id } = item;
        const kind = normalizeAnnotationKind(ann.kind);
        const color = ann.colorHex || '#38bdf8';
        const cx = toCssX(ann.x);
        const cy = toCssY(ann.y);
        const opacityCls = fading ? 'opacity-0' : 'opacity-100';

        if (kind === 'targetring' || kind === 'ring') {
          const diameter = Math.max(44, toCssLen(ann.width ?? 56));
          return (
            <div
              key={id}
              className={`fixed pointer-events-none transition-opacity duration-500 ${opacityCls}`}
              style={{ left: cx, top: cy }}
            >
              <div
                className="windive-target-ring rounded-full"
                style={{
                  width: diameter,
                  height: diameter,
                  border: `2.5px solid ${color}`,
                  backgroundColor: hexToRgba(color, 0.1),
                  boxShadow: `0 0 18px ${hexToRgba(color, 0.55)}, inset 0 0 10px ${hexToRgba(color, 0.3)}`,
                }}
              />
              {ann.label && (
                <div
                  className="absolute left-1/2 -translate-x-1/2 px-2.5 py-0.5 rounded-full text-[11px] font-medium text-white whitespace-nowrap shadow-lg backdrop-blur-md"
                  style={{
                    top: diameter / 2 + 6,
                    backgroundColor: 'rgba(15, 16, 24, 0.9)',
                    border: `1px solid ${hexToRgba(color, 0.65)}`,
                  }}
                >
                  {ann.label}
                </div>
              )}
            </div>
          );
        }

        if (kind === 'highlightbox' || kind === 'box' || kind === 'rect') {
          const w = Math.max(32, toCssLen(ann.width ?? 140));
          const h = Math.max(24, toCssLen(ann.height ?? 56));
          return (
            <div
              key={id}
              className={`fixed pointer-events-none rounded-xl transition-opacity duration-500 ${opacityCls}`}
              style={{
                left: cx,
                top: cy,
                width: w,
                height: h,
                border: `2px solid ${color}`,
                backgroundColor: hexToRgba(color, 0.12),
                boxShadow: `0 0 22px ${hexToRgba(color, 0.45)}`,
              }}
            >
              {ann.label && (
                <div
                  className="absolute -top-6 left-0 px-2 py-0.5 rounded-md text-[11px] font-medium text-white whitespace-nowrap shadow-md backdrop-blur-md"
                  style={{
                    backgroundColor: 'rgba(15, 16, 24, 0.92)',
                    border: `1px solid ${hexToRgba(color, 0.7)}`,
                  }}
                >
                  {ann.label}
                </div>
              )}
            </div>
          );
        }

        if (kind === 'arrow') {
          if (!ann.label) return null;
          const mx = (cx + toCssX(ann.toX ?? ann.x + 80)) / 2;
          const my = (cy + toCssY(ann.toY ?? ann.y + 40)) / 2;
          return (
            <div
              key={id}
              className={`fixed pointer-events-none -translate-x-1/2 -translate-y-1/2 px-2.5 py-0.5 rounded-full text-[11px] font-medium text-white whitespace-nowrap shadow-lg backdrop-blur-md transition-opacity duration-500 ${opacityCls}`}
              style={{
                left: mx,
                top: my - 12,
                backgroundColor: 'rgba(15, 16, 24, 0.92)',
                border: `1px solid ${hexToRgba(color, 0.7)}`,
              }}
            >
              {ann.label}
            </div>
          );
        }

        // Default / callout badge
        return (
          <div
            key={id}
            className={`fixed pointer-events-none -translate-y-1/2 inline-flex items-center gap-1.5 px-3 py-1 rounded-full text-xs font-medium text-white whitespace-nowrap shadow-[0_8px_24px_rgba(0,0,0,0.5)] backdrop-blur-md transition-opacity duration-500 ${opacityCls}`}
            style={{
              left: cx,
              top: cy,
              backgroundColor: 'rgba(15, 16, 24, 0.92)',
              border: `1px solid ${hexToRgba(color, 0.7)}`,
              boxShadow: `0 0 18px ${hexToRgba(color, 0.35)}`,
            }}
          >
            <span
              className="h-2 w-2 rounded-full shrink-0"
              style={{ backgroundColor: color }}
            />
            <span>{ann.label || 'Note'}</span>
          </div>
        );
      })}

      {/* Color-coded expanding click ripple rings */}
      {ripples.map((r) => {
        const colors = getRippleColors(r.button, r.doubleClick);
        return (
          <div
            key={r.id}
            className="fixed pointer-events-none"
            style={{ left: toCssX(r.x), top: toCssY(r.y) }}
          >
            <div
              className={`windive-ripple rounded-full border-2 ${colors.outerBorder}`}
              style={{
                width: 36,
                height: 36,
                boxShadow: colors.shadow,
              }}
            />
            <div
              className={`windive-ripple rounded-full border ${colors.innerBorder}`}
              style={{
                width: 22,
                height: 22,
                animationDelay: '60ms',
              }}
            />
          </div>
        );
      })}

      {/* Key-Combo Pill (bottom-center or near cursor when typing shortcuts) */}
      {cursorConfig.showKeyBadge && keyCombo.length > 0 && (
        <div
          className="windive-keypill fixed bottom-8 left-1/2 -translate-x-1/2 flex items-center gap-1.5 rounded-full px-3.5 py-1.5 border border-cyan-400/45 shadow-[0_10px_28px_rgba(0,0,0,0.6)] backdrop-blur-xl"
          style={{ backgroundColor: 'rgba(12, 16, 28, 0.92)' }}
        >
          <span className="text-[10px] font-semibold uppercase tracking-wider text-cyan-300 mr-0.5">
            AI Keys
          </span>
          {keyCombo.map((k, idx) => (
            <span key={`${k}-${idx}`} className="inline-flex items-center gap-1">
              <kbd className="px-2 py-0.5 rounded-md bg-white/12 border border-white/20 text-[11px] font-semibold text-white shadow-sm">
                {formatKeyName(k)}
              </kbd>
              {idx < keyCombo.length - 1 && <span className="text-zinc-400 text-[11px]">+</span>}
            </span>
          ))}
        </div>
      )}

      {/* Dedicated Glowing AI Cursor SVG with AI badge & action label */}
      {showCursorLayer && (
        <div
          className={`fixed top-0 left-0 pointer-events-none will-change-transform windive-cursor-fade ${
            cursorOpacity ? 'opacity-100' : 'opacity-0'
          }`}
          style={{
            transform: `translate3d(${toCssX(cursor.x)}px, ${toCssY(cursor.y)}px, 0)`,
          }}
        >
          <div
            className="relative"
            style={{
              transformOrigin: '2px 2px',
              transform: `rotate(${leanDeg.toFixed(2)}deg) scale(${cursor.clicking ? 0.84 : 1})`,
              transition: 'transform 70ms cubic-bezier(0.22, 1, 0.36, 1)',
            }}
          >
            <svg
              width="30"
              height="34"
              viewBox="0 0 28 32"
              fill="none"
              xmlns="http://www.w3.org/2000/svg"
              style={{
                filter: userPaused
                  ? 'drop-shadow(0 0 8px rgba(245, 158, 11, 0.85)) drop-shadow(0 0 16px rgba(251, 191, 36, 0.45))'
                  : 'drop-shadow(0 0 9px rgba(99, 102, 241, 0.85)) drop-shadow(0 0 18px rgba(34, 211, 238, 0.55))',
              }}
            >
              <defs>
                <linearGradient
                  id="windive-cursor-fill"
                  x1="2"
                  y1="2"
                  x2="22"
                  y2="28"
                  gradientUnits="userSpaceOnUse"
                >
                  <stop offset="0%" stopColor={userPaused ? '#78350f' : '#083344'} />
                  <stop offset="55%" stopColor={userPaused ? '#92400e' : '#1e1b4b'} />
                  <stop offset="100%" stopColor={userPaused ? '#b45309' : '#312e81'} />
                </linearGradient>
                <linearGradient
                  id="windive-cursor-accent"
                  x1="2"
                  y1="2"
                  x2="20"
                  y2="22"
                  gradientUnits="userSpaceOnUse"
                >
                  <stop offset="0%" stopColor={userPaused ? '#fde68a' : '#67e8f9'} />
                  <stop offset="100%" stopColor={userPaused ? '#f59e0b' : '#818cf8'} />
                </linearGradient>
              </defs>
              <path
                d="M2.5 2.5L23.5 14.2L13.6 16.9L9.8 26.8L2.5 2.5Z"
                fill="url(#windive-cursor-fill)"
                stroke="#FFFFFF"
                strokeWidth="2"
                strokeLinejoin="round"
              />
              <path
                d="M5.2 6.4L18.4 13.7L12.1 15.4L9.7 21.7L5.2 6.4Z"
                stroke="url(#windive-cursor-accent)"
                strokeWidth="1.1"
                strokeOpacity="0.8"
                strokeLinejoin="round"
              />
            </svg>

            {/* Distinct "AI" chip attached to pointer */}
            <span
              className={`absolute -top-2 left-5 px-1.5 py-0.2 rounded-full text-[9px] font-bold tracking-wider uppercase border shadow-md ${
                userPaused
                  ? 'bg-amber-500 text-zinc-950 border-amber-200'
                  : 'bg-cyan-400 text-slate-950 border-white/80'
              }`}
            >
              AI
            </span>
          </div>

          {cursorBadgeText && (
            <div
              className={`absolute left-6 top-6 inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11px] font-medium text-zinc-100 border shadow-[0_6px_20px_rgba(0,0,0,0.55)] whitespace-nowrap backdrop-blur-md ${
                userPaused ? 'border-amber-400/55' : 'border-indigo-400/45'
              }`}
              style={{ backgroundColor: 'rgba(15, 16, 26, 0.92)' }}
            >
              <span
                className={`h-1.5 w-1.5 rounded-full animate-pulse shrink-0 ${
                  userPaused ? 'bg-amber-400' : 'bg-cyan-400'
                }`}
              />
              <span>{cursorBadgeText}</span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
