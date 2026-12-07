import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Clock,
  Compass,
  Crosshair,
  Globe,
  LoaderCircle,
  RefreshCw,
  Server,
  ShieldAlert,
  Sparkles,
  Trash2,
} from 'lucide-react';
import { normalizeBrowserRect } from './browserApi';
import { QUICK_BROWSER_CHIPS } from './useBrowserSession';
import type {
  BrowserAgentAction,
  BrowserControlMode,
  BrowserFrame,
  BrowserInputPayload,
  BrowserMouseButton,
  BrowserPickedReference,
  BrowserRect,
  BrowserStatus,
  BrowserTabSummary,
  BrowserViewportPreset,
} from './types';

export type BrowserStageProps = {
  status: BrowserStatus | null;
  loadingStatus: boolean;
  activeTab: BrowserTabSummary | null;
  frame: BrowserFrame | null;
  agentAction: BrowserAgentAction | null;
  controlMode: BrowserControlMode;
  viewportPreset: BrowserViewportPreset;
  pickMode: boolean;
  picking: boolean;
  busyNavigation: boolean;
  references: BrowserPickedReference[];
  highlightedReferenceId: string | null;
  recentUrls: string[];
  onOpenUrl: (url: string) => void;
  onRefreshStatus: () => void;
  onClearRecentUrls: () => void;
  onSendInput: (payload: BrowserInputPayload) => void;
  onPickAt: (x: number, y: number, cropRect: (rect: BrowserRect) => string | null) => void;
  onExitPickMode: () => void;
};

type ContentRect = {
  offsetX: number;
  offsetY: number;
  drawWidth: number;
  drawHeight: number;
};

type HoverPoint = {
  canvasX: number;
  canvasY: number;
  viewportX: number;
  viewportY: number;
};

const MODIFIER_ONLY_KEYS = new Set(['Control', 'Alt', 'Meta', 'Shift', 'AltGraph']);

const SPECIAL_KEYS = new Set([
  'Enter',
  'Backspace',
  'Delete',
  'Tab',
  'Escape',
  'ArrowUp',
  'ArrowDown',
  'ArrowLeft',
  'ArrowRight',
  'Home',
  'End',
  'PageUp',
  'PageDown',
  'Insert',
  'F1',
  'F2',
  'F3',
  'F4',
  'F5',
  'F6',
  'F7',
  'F8',
  'F9',
  'F10',
  'F11',
  'F12',
]);

function computeContentRect(
  boxWidth: number,
  boxHeight: number,
  frameWidth: number,
  frameHeight: number,
): ContentRect {
  if (boxWidth <= 0 || boxHeight <= 0 || frameWidth <= 0 || frameHeight <= 0) {
    return { offsetX: 0, offsetY: 0, drawWidth: Math.max(0, boxWidth), drawHeight: Math.max(0, boxHeight) };
  }
  const boxRatio = boxWidth / boxHeight;
  const frameRatio = frameWidth / frameHeight;
  if (frameRatio > boxRatio) {
    const drawWidth = boxWidth;
    const drawHeight = boxWidth / frameRatio;
    return { offsetX: 0, offsetY: (boxHeight - drawHeight) / 2, drawWidth, drawHeight };
  }
  const drawHeight = boxHeight;
  const drawWidth = boxHeight * frameRatio;
  return { offsetX: (boxWidth - drawWidth) / 2, offsetY: 0, drawWidth, drawHeight };
}

function mapMouseButton(button: number): BrowserMouseButton {
  if (button === 1) return 'middle';
  if (button === 2) return 'right';
  return 'left';
}

function mapModifiers(event: {
  altKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
}): number {
  return (
    (event.altKey ? 1 : 0) |
    (event.ctrlKey ? 2 : 0) |
    (event.metaKey ? 4 : 0) |
    (event.shiftKey ? 8 : 0)
  );
}

function drawRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  radius: number,
) {
  const r = Math.max(0, Math.min(radius, w / 2, h / 2));
  ctx.beginPath();
  ctx.moveTo(x + r, y);
  ctx.arcTo(x + w, y, x + w, y + h, r);
  ctx.arcTo(x + w, y + h, x, y + h, r);
  ctx.arcTo(x, y + h, x, y, r);
  ctx.arcTo(x, y, x + w, y, r);
  ctx.closePath();
}

function drawAgentCursor(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  label: string,
  color: string,
  canvasWidth: number,
  canvasHeight: number,
) {
  ctx.save();
  // Pointer arrow anchored at (x, y).
  ctx.beginPath();
  ctx.moveTo(x, y);
  ctx.lineTo(x + 13, y + 6);
  ctx.lineTo(x + 7.5, y + 8.5);
  ctx.lineTo(x + 5, y + 14.5);
  ctx.closePath();
  ctx.fillStyle = color;
  ctx.fill();
  ctx.lineWidth = 1.5;
  ctx.strokeStyle = '#ffffff';
  ctx.stroke();

  // Compact cursor pill label.
  ctx.font = '500 11px -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';
  const paddingX = 7;
  const pillH = 20;
  const textW = ctx.measureText(label).width;
  const pillW = Math.min(Math.max(40, textW + paddingX * 2), Math.max(80, canvasWidth - 16));
  const pillX = Math.max(6, Math.min(x + 14, canvasWidth - pillW - 6));
  const pillY = Math.max(6, Math.min(y + 12, canvasHeight - pillH - 6));

  drawRoundedRect(ctx, pillX, pillY, pillW, pillH, 999);
  ctx.fillStyle = color;
  ctx.fill();
  ctx.strokeStyle = 'rgba(255, 255, 255, 0.85)';
  ctx.lineWidth = 1;
  ctx.stroke();

  ctx.fillStyle = '#ffffff';
  ctx.textBaseline = 'middle';
  ctx.fillText(label, pillX + paddingX, pillY + pillH / 2 + 0.5, pillW - paddingX * 2);
  ctx.restore();
}

export function BrowserStage({
  status,
  loadingStatus,
  activeTab,
  frame,
  agentAction,
  controlMode,
  viewportPreset,
  pickMode,
  picking,
  busyNavigation,
  references,
  highlightedReferenceId,
  recentUrls,
  onOpenUrl,
  onRefreshStatus,
  onClearRecentUrls,
  onSendInput,
  onPickAt,
  onExitPickMode,
}: BrowserStageProps) {
  const [startUrl, setStartUrl] = useState('');
  const [stageBox, setStageBox] = useState({ width: 0, height: 0 });
  const [hoverPoint, setHoverPoint] = useState<HoverPoint | null>(null);
  const [stageFocused, setStageFocused] = useState(false);

  const frameBoxRef = useRef<HTMLDivElement>(null);
  const imgRef = useRef<HTMLImageElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const imeSinkRef = useRef<HTMLTextAreaElement>(null);

  const isComposingRef = useRef(false);
  const compositionJustEndedRef = useRef(false);
  const compositionEndTimerRef = useRef<number | null>(null);
  const pendingMoveRef = useRef<{ x: number; y: number; modifiers: number } | null>(null);
  const moveRafRef = useRef<number | null>(null);
  const lastMoveSentRef = useRef(0);
  const wheelAccumRef = useRef<{ x: number; y: number; dx: number; dy: number; modifiers: number } | null>(null);
  const wheelRafRef = useRef<number | null>(null);
  const cursorPosRef = useRef<{ x: number; y: number } | null>(null);
  const clickTrackRef = useRef<{ time: number; x: number; y: number; button: number; count: number } | null>(null);
  const activePressCountRef = useRef<number>(1);

  const tabReferences = useMemo(
    () => (activeTab ? references.filter(item => item.tab_id === activeTab.id) : []),
    [references, activeTab],
  );

  const activeAgentForTab = useMemo(() => {
    if (!activeTab || !agentAction) return null;
    return !agentAction.tab_id || agentAction.tab_id === activeTab.id ? agentAction : null;
  }, [activeTab, agentAction]);

  // Synchronize container dimensions via ResizeObserver for crisp 2x DPR canvas drawing.
  useEffect(() => {
    const node = frameBoxRef.current;
    if (!node) return;
    const measure = () => {
      const rect = node.getBoundingClientRect();
      setStageBox(previous =>
        previous.width === rect.width && previous.height === rect.height
          ? previous
          : { width: rect.width, height: rect.height },
      );
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [activeTab?.id, viewportPreset]);

  // Cleanup pending animation frames and timers on unmount.
  useEffect(() => {
    return () => {
      if (moveRafRef.current !== null) window.cancelAnimationFrame(moveRafRef.current);
      if (wheelRafRef.current !== null) window.cancelAnimationFrame(wheelRafRef.current);
      if (compositionEndTimerRef.current !== null) {
        window.clearTimeout(compositionEndTimerRef.current);
        compositionEndTimerRef.current = null;
      }
    };
  }, []);

  // Capture-phase Escape handler while pickMode is active so Esc exits pickMode before closing the sidebar.
  useEffect(() => {
    if (!pickMode) return;
    const handleKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
      if (frameBoxRef.current?.closest('[hidden], [inert]')) return;
      if (document.querySelector('dialog[open], [role="dialog"][aria-modal="true"]')) return;
      event.preventDefault();
      event.stopPropagation();
      onExitPickMode();
    };
    window.addEventListener('keydown', handleKey, true);
    return () => window.removeEventListener('keydown', handleKey, true);
  }, [pickMode, onExitPickMode]);

  const getFrameGeometry = useCallback(() => {
    if (!frame || !frameBoxRef.current) return null;
    const boxRect = frameBoxRef.current.getBoundingClientRect();
    const img = imgRef.current;
    const natW = img?.naturalWidth || frame.width || frame.device_width;
    const natH = img?.naturalHeight || frame.height || frame.device_height;
    const cssW = frame.device_width > 0 ? frame.device_width : frame.width;
    const cssH = frame.device_height > 0 ? frame.device_height : frame.height;
    if (natW <= 0 || natH <= 0 || cssW <= 0 || cssH <= 0 || boxRect.width <= 0 || boxRect.height <= 0) {
      return null;
    }
    const content = computeContentRect(boxRect.width, boxRect.height, natW, natH);
    return { boxRect, content, natW, natH, cssW, cssH };
  }, [frame]);

  const mapClientPoint = useCallback(
    (clientX: number, clientY: number): HoverPoint | null => {
      const geo = getFrameGeometry();
      if (!geo) return null;
      const canvasX = clientX - geo.boxRect.left;
      const canvasY = clientY - geo.boxRect.top;
      const rx = (canvasX - geo.content.offsetX) / geo.content.drawWidth;
      const ry = (canvasY - geo.content.offsetY) / geo.content.drawHeight;
      if (rx < 0 || rx > 1 || ry < 0 || ry > 1) return null;
      return {
        canvasX,
        canvasY,
        viewportX: Math.round(rx * geo.cssW),
        viewportY: Math.round(ry * geo.cssH),
      };
    },
    [getFrameGeometry],
  );

  const cropElementThumbnail = useCallback(
    (rect: BrowserRect): string | null => {
      const img = imgRef.current;
      if (!img || !frame || !img.complete || img.naturalWidth === 0 || img.naturalHeight === 0) {
        return null;
      }
      const cssW = frame.device_width > 0 ? frame.device_width : frame.width;
      const cssH = frame.device_height > 0 ? frame.device_height : frame.height;
      if (cssW <= 0 || cssH <= 0) return null;

      const scaleX = img.naturalWidth / cssW;
      const scaleY = img.naturalHeight / cssH;
      const pad = 10;
      const sx = Math.max(0, Math.floor(rect.x * scaleX - pad));
      const sy = Math.max(0, Math.floor(rect.y * scaleY - pad));
      const sw = Math.min(img.naturalWidth - sx, Math.max(24, Math.ceil(rect.width * scaleX + pad * 2)));
      const sh = Math.min(img.naturalHeight - sy, Math.max(20, Math.ceil(rect.height * scaleY + pad * 2)));
      if (sw <= 0 || sh <= 0) return null;

      const maxOutW = 240;
      const maxOutH = 140;
      const ratio = Math.min(1, maxOutW / sw, maxOutH / sh);
      const outW = Math.max(1, Math.round(sw * ratio));
      const outH = Math.max(1, Math.round(sh * ratio));

      const offscreen = document.createElement('canvas');
      offscreen.width = outW;
      offscreen.height = outH;
      const ctx = offscreen.getContext('2d');
      if (!ctx) return null;
      ctx.drawImage(img, sx, sy, sw, sh, 0, 0, outW, outH);
      try {
        return offscreen.toDataURL('image/jpeg', 0.84);
      } catch {
        return null;
      }
    },
    [frame],
  );

  // Non-passive wheel listener so remote page scrolling never scrolls the parent PrismLab pane.
  useEffect(() => {
    const node = frameBoxRef.current;
    if (!node || !activeTab || !frame) return;

    const handleWheel = (event: WheelEvent) => {
      const point = mapClientPoint(event.clientX, event.clientY);
      if (!point) return;
      event.preventDefault();
      if (pickMode) return;

      const factor = event.deltaMode === 1 ? 32 : event.deltaMode === 2 ? 400 : 1;
      const dx = event.deltaX * factor;
      const dy = event.deltaY * factor;
      const modifiers = mapModifiers(event);

      if (wheelAccumRef.current) {
        wheelAccumRef.current.x = point.viewportX;
        wheelAccumRef.current.y = point.viewportY;
        wheelAccumRef.current.dx += dx;
        wheelAccumRef.current.dy += dy;
        wheelAccumRef.current.modifiers = modifiers;
      } else {
        wheelAccumRef.current = {
          x: point.viewportX,
          y: point.viewportY,
          dx,
          dy,
          modifiers,
        };
      }

      if (wheelRafRef.current === null) {
        wheelRafRef.current = window.requestAnimationFrame(() => {
          wheelRafRef.current = null;
          const acc = wheelAccumRef.current;
          wheelAccumRef.current = null;
          if (!acc) return;
          onSendInput({
            kind: 'wheel',
            x: acc.x,
            y: acc.y,
            delta_x: Math.round(acc.dx),
            delta_y: Math.round(acc.dy),
            modifiers: acc.modifiers,
          });
        });
      }
    };

    node.addEventListener('wheel', handleWheel, { passive: false });
    return () => node.removeEventListener('wheel', handleWheel);
  }, [activeTab, frame, pickMode, mapClientPoint, onSendInput]);

  // Draw crisp 2x DPR overlay canvas (Agent target rect + animated cursor + element picker + reference highlights).
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || stageBox.width <= 0 || stageBox.height <= 0) return;

    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const pixelW = Math.max(1, Math.round(stageBox.width * dpr));
    const pixelH = Math.max(1, Math.round(stageBox.height * dpr));
    if (canvas.width !== pixelW || canvas.height !== pixelH) {
      canvas.width = pixelW;
      canvas.height = pixelH;
    }

    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    let animId: number | null = null;
    const agentRect = normalizeBrowserRect(activeAgentForTab?.rect);
    const agentPhase = activeAgentForTab?.phase ?? 'done';
    const isAgentRunning = agentPhase === 'running' && Boolean(agentRect);

    const render = (now: number) => {
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      ctx.clearRect(0, 0, stageBox.width, stageBox.height);

      if (!frame) return;
      const img = imgRef.current;
      const natW = img?.naturalWidth || frame.width || frame.device_width;
      const natH = img?.naturalHeight || frame.height || frame.device_height;
      const cssW = frame.device_width > 0 ? frame.device_width : frame.width;
      const cssH = frame.device_height > 0 ? frame.device_height : frame.height;
      if (natW <= 0 || natH <= 0 || cssW <= 0 || cssH <= 0) return;

      const content = computeContentRect(stageBox.width, stageBox.height, natW, natH);
      const toCanvasRect = (rect: BrowserRect) => ({
        x: content.offsetX + (rect.x / cssW) * content.drawWidth,
        y: content.offsetY + (rect.y / cssH) * content.drawHeight,
        width: (rect.width / cssW) * content.drawWidth,
        height: (rect.height / cssH) * content.drawHeight,
      });

      // 1. Saved / highlighted reference bounding boxes.
      for (const ref of tabReferences) {
        const isHighlighted = ref.id === highlightedReferenceId;
        if (!pickMode && !isHighlighted) continue;
        const box = toCanvasRect(ref.result.rect);
        ctx.save();
        drawRoundedRect(ctx, box.x, box.y, Math.max(4, box.width), Math.max(4, box.height), 4);
        ctx.fillStyle = isHighlighted ? 'rgba(59, 130, 246, 0.16)' : 'rgba(59, 130, 246, 0.08)';
        ctx.fill();
        ctx.lineWidth = isHighlighted ? 2 : 1.25;
        ctx.strokeStyle = isHighlighted ? '#2563eb' : 'rgba(59, 130, 246, 0.7)';
        if (!isHighlighted) ctx.setLineDash([4, 3]);
        ctx.stroke();

        if (isHighlighted) {
          const tagLabel = `<${ref.result.tag.toLowerCase()}>`;
          ctx.font = '500 11px ui-monospace, SFMono-Regular, Menlo, monospace';
          const tw = ctx.measureText(tagLabel).width + 10;
          const th = 18;
          const lx = Math.max(4, Math.min(box.x, stageBox.width - tw - 4));
          const ly = box.y >= th + 4 ? box.y - th - 4 : Math.min(box.y + 4, stageBox.height - th - 4);
          drawRoundedRect(ctx, lx, ly, tw, th, 4);
          ctx.fillStyle = '#1d4ed8';
          ctx.fill();
          ctx.fillStyle = '#ffffff';
          ctx.textBaseline = 'middle';
          ctx.fillText(tagLabel, lx + 5, ly + th / 2 + 0.5);
        }
        ctx.restore();
      }

      // 2. Live Agent target bounding box & animated cursor pill.
      let needsAnotherFrame = false;
      if (activeAgentForTab && agentRect) {
        const box = toCanvasRect(agentRect);
        const targetX = box.x + box.width / 2;
        const targetY = box.y + box.height / 2;
        if (!cursorPosRef.current) {
          cursorPosRef.current = { x: targetX, y: targetY };
        } else {
          const dx = targetX - cursorPosRef.current.x;
          const dy = targetY - cursorPosRef.current.y;
          if (Math.hypot(dx, dy) > 0.75) {
            cursorPosRef.current.x += dx * 0.28;
            cursorPosRef.current.y += dy * 0.28;
            needsAnotherFrame = true;
          } else {
            cursorPosRef.current.x = targetX;
            cursorPosRef.current.y = targetY;
          }
        }

        const accentColor =
          agentPhase === 'error'
            ? '#dc2626'
            : agentPhase === 'done'
              ? '#16a34a'
              : '#3b82f6';
        const fillTint =
          agentPhase === 'error'
            ? 'rgba(220, 38, 38, 0.14)'
            : agentPhase === 'done'
              ? 'rgba(22, 163, 74, 0.14)'
              : 'rgba(59, 130, 246, 0.14)';

        ctx.save();
        drawRoundedRect(ctx, box.x, box.y, Math.max(6, box.width), Math.max(6, box.height), 5);
        ctx.fillStyle = fillTint;
        ctx.fill();
        ctx.lineWidth = 2;
        ctx.strokeStyle = accentColor;
        ctx.stroke();

        // Subtle pulse ring while running.
        if (isAgentRunning) {
          const pulse = (Math.sin(now / 260) + 1) / 2;
          const spread = 2 + pulse * 4;
          drawRoundedRect(
            ctx,
            box.x - spread,
            box.y - spread,
            Math.max(6, box.width) + spread * 2,
            Math.max(6, box.height) + spread * 2,
            7,
          );
          ctx.lineWidth = 1.25;
          ctx.strokeStyle = `rgba(59, 130, 246, ${(0.45 - pulse * 0.35).toFixed(2)})`;
          ctx.stroke();
          needsAnotherFrame = true;
        }
        ctx.restore();

        const shortTool = activeAgentForTab.tool.replace(/^lab_browser_/, '');
        const pillText = `${activeAgentForTab.actor_label} · ${shortTool}`;
        drawAgentCursor(
          ctx,
          cursorPosRef.current.x,
          cursorPosRef.current.y,
          pillText,
          accentColor,
          stageBox.width,
          stageBox.height,
        );
      } else {
        cursorPosRef.current = null;
      }

      // 3. Pick mode crosshair + coordinate readout.
      if (pickMode && hoverPoint) {
        ctx.save();
        ctx.strokeStyle = 'rgba(59, 130, 246, 0.72)';
        ctx.lineWidth = 1;
        ctx.setLineDash([3, 3]);

        ctx.beginPath();
        ctx.moveTo(content.offsetX, hoverPoint.canvasY);
        ctx.lineTo(content.offsetX + content.drawWidth, hoverPoint.canvasY);
        ctx.moveTo(hoverPoint.canvasX, content.offsetY);
        ctx.lineTo(hoverPoint.canvasX, content.offsetY + content.drawHeight);
        ctx.stroke();
        ctx.setLineDash([]);

        ctx.beginPath();
        ctx.arc(hoverPoint.canvasX, hoverPoint.canvasY, 4, 0, Math.PI * 2);
        ctx.fillStyle = '#3b82f6';
        ctx.fill();
        ctx.lineWidth = 1.5;
        ctx.strokeStyle = '#ffffff';
        ctx.stroke();

        const coordText = `${hoverPoint.viewportX}, ${hoverPoint.viewportY}`;
        ctx.font = '500 11px ui-monospace, SFMono-Regular, Menlo, monospace';
        const tw = ctx.measureText(coordText).width + 10;
        const th = 18;
        const bx = Math.max(4, Math.min(hoverPoint.canvasX + 10, stageBox.width - tw - 4));
        const by = Math.max(4, Math.min(hoverPoint.canvasY + 10, stageBox.height - th - 4));
        drawRoundedRect(ctx, bx, by, tw, th, 4);
        ctx.fillStyle = 'rgba(15, 20, 32, 0.86)';
        ctx.fill();
        ctx.fillStyle = '#ffffff';
        ctx.textBaseline = 'middle';
        ctx.fillText(coordText, bx + 5, by + th / 2 + 0.5);
        ctx.restore();
      }

      if (needsAnotherFrame) {
        animId = window.requestAnimationFrame(render);
      }
    };

    animId = window.requestAnimationFrame(render);
    return () => {
      if (animId !== null) window.cancelAnimationFrame(animId);
    };
  }, [stageBox, frame, activeAgentForTab, pickMode, hoverPoint, tabReferences, highlightedReferenceId]);

  const scheduleMouseMove = useCallback(
    (x: number, y: number, modifiers: number) => {
      pendingMoveRef.current = { x, y, modifiers };
      if (moveRafRef.current !== null) return;
      moveRafRef.current = window.requestAnimationFrame(() => {
        moveRafRef.current = null;
        const pending = pendingMoveRef.current;
        if (!pending) return;
        const now = performance.now();
        if (now - lastMoveSentRef.current < 32) {
          // Reschedule once to ensure final resting position is delivered.
          moveRafRef.current = window.requestAnimationFrame(() => {
            moveRafRef.current = null;
            const latest = pendingMoveRef.current;
            pendingMoveRef.current = null;
            if (!latest) return;
            lastMoveSentRef.current = performance.now();
            onSendInput({ kind: 'move', x: latest.x, y: latest.y, modifiers: latest.modifiers });
          });
          return;
        }
        pendingMoveRef.current = null;
        lastMoveSentRef.current = now;
        onSendInput({ kind: 'move', x: pending.x, y: pending.y, modifiers: pending.modifiers });
      });
    },
    [onSendInput],
  );

  // Unavailable local browser state.
  if (status && !status.available) {
    return (
      <div className="bp-stage bp-stage-empty" data-viewport-preset={viewportPreset}>
        <div className="bp-empty-card bp-unavailable-card">
          <div className="bp-empty-icon bp-empty-icon-warn" aria-hidden="true">
            <ShieldAlert size={22} />
          </div>
          <h3 className="bp-empty-title">未检测到 Chrome、Edge 或 Chromium</h3>
          <div className="bp-empty-actions">
            <button
              type="button"
              className="bp-primary-btn"
              disabled={loadingStatus}
              aria-busy={loadingStatus || undefined}
              onClick={onRefreshStatus}
            >
              <RefreshCw size={14} className={loadingStatus ? 'spin' : undefined} aria-hidden="true" />
              <span>{loadingStatus ? '正在检测…' : '重新检测'}</span>
            </button>
          </div>
        </div>
      </div>
    );
  }

  // Start / Empty state when no tab is open yet.
  if (!activeTab) {
    return (
      <div className="bp-stage bp-stage-empty" data-viewport-preset={viewportPreset}>
        <div className="bp-empty-card">
          <div className="bp-empty-icon" aria-hidden="true">
            <Compass size={22} />
          </div>
          <h3 className="bp-empty-title">还没有打开网页</h3>

          <form
            className="bp-start-form"
            onSubmit={event => {
              event.preventDefault();
              const trimmed = startUrl.trim();
              if (!trimmed) return;
              onOpenUrl(trimmed);
              setStartUrl('');
            }}
          >
            <input
              type="text"
              className="bp-start-input"
              aria-label="要打开的网址"
              placeholder="输入网址"
              value={startUrl}
              disabled={busyNavigation}
              spellCheck={false}
              autoComplete="off"
              onChange={event => setStartUrl(event.target.value)}
            />
            <button
              type="submit"
              className="bp-primary-btn"
              disabled={!startUrl.trim() || busyNavigation}
              aria-busy={busyNavigation || undefined}
            >
              {busyNavigation ? (
                <LoaderCircle size={14} className="spin" aria-hidden="true" />
              ) : (
                <Sparkles size={14} aria-hidden="true" />
              )}
              <span>打开</span>
            </button>
          </form>

          <div className="bp-quick-section">
            <span className="bp-quick-heading">常用入口</span>
            <div className="bp-chip-grid">
              {QUICK_BROWSER_CHIPS.map(chip => (
                <button
                  key={chip.url}
                  type="button"
                  className="bp-quick-chip"
                  disabled={busyNavigation}
                  onClick={() => onOpenUrl(chip.url)}
                >
                  {chip.kind === 'local' ? (
                    <Server size={12} className="bp-chip-icon-local" aria-hidden="true" />
                  ) : (
                    <Globe size={12} className="bp-chip-icon-remote" aria-hidden="true" />
                  )}
                  <span>{chip.label}</span>
                </button>
              ))}
            </div>
          </div>

          {recentUrls.length > 0 ? (
            <div className="bp-quick-section">
              <div className="bp-quick-row-head">
                <span className="bp-quick-heading">最近访问</span>
                <button
                  type="button"
                  className="bp-link-quiet"
                  onClick={onClearRecentUrls}
                >
                  <Trash2 size={12} aria-hidden="true" />
                  <span>清空</span>
                </button>
              </div>
              <div className="bp-recent-list">
                {recentUrls.map(url => (
                  <button
                    key={url}
                    type="button"
                    className="bp-recent-item"
                    title={url}
                    disabled={busyNavigation}
                    onClick={() => onOpenUrl(url)}
                  >
                    <Clock size={12} aria-hidden="true" />
                    <span className="bp-recent-url">{url}</span>
                  </button>
                ))}
              </div>
            </div>
          ) : null}
        </div>
      </div>
    );
  }

  return (
    <div
      className="bp-stage"
      data-viewport-preset={viewportPreset}
      data-pick-mode={pickMode ? 'true' : undefined}
      data-control-mode={controlMode}
      data-agent-active={activeAgentForTab?.phase === 'running' ? 'true' : undefined}
      data-focused={stageFocused ? 'true' : undefined}
    >
      <div
        ref={frameBoxRef}
        className="bp-viewport-frame"
        onContextMenu={event => {
          if (!event.shiftKey) event.preventDefault();
        }}
        onPointerDown={event => {
          const point = mapClientPoint(event.clientX, event.clientY);
          if (!point) return;

          if (pickMode) {
            event.preventDefault();
            if (event.button === 0 && !picking) {
              onPickAt(point.viewportX, point.viewportY, cropElementThumbnail);
            }
            return;
          }

          let clickCount: number;
          if (event.detail > 0) {
            clickCount = Math.max(1, Math.min(3, event.detail));
          } else {
            const now = performance.now();
            const prev = clickTrackRef.current;
            const isSequential =
              prev !== null &&
              prev.button === event.button &&
              now - prev.time <= 450 &&
              Math.hypot(event.clientX - prev.x, event.clientY - prev.y) <= 8;
            clickCount = isSequential ? Math.min(3, prev.count + 1) : 1;
            clickTrackRef.current = {
              time: now,
              x: event.clientX,
              y: event.clientY,
              button: event.button,
              count: clickCount,
            };
          }
          activePressCountRef.current = clickCount;

          imeSinkRef.current?.focus({ preventScroll: true });
          onSendInput({
            kind: 'down',
            x: point.viewportX,
            y: point.viewportY,
            button: mapMouseButton(event.button),
            click_count: clickCount,
            modifiers: mapModifiers(event),
          });
        }}
        onPointerMove={event => {
          const point = mapClientPoint(event.clientX, event.clientY);
          if (pickMode) {
            setHoverPoint(point);
            return;
          }
          if (!point) return;
          scheduleMouseMove(point.viewportX, point.viewportY, mapModifiers(event));
        }}
        onPointerUp={event => {
          if (pickMode) return;
          const point = mapClientPoint(event.clientX, event.clientY);
          if (!point) return;
          const clickCount =
            event.detail > 0
              ? Math.max(1, Math.min(3, event.detail))
              : Math.max(1, Math.min(3, activePressCountRef.current || 1));
          onSendInput({
            kind: 'up',
            x: point.viewportX,
            y: point.viewportY,
            button: mapMouseButton(event.button),
            click_count: clickCount,
            modifiers: mapModifiers(event),
          });
        }}
        onPointerLeave={() => {
          if (pickMode) setHoverPoint(null);
        }}
      >
        {frame ? (
          <img
            ref={imgRef}
            className="bp-screencast-img"
            src={`data:image/jpeg;base64,${frame.jpeg_base64}`}
            alt={activeTab.title || activeTab.url || '内置浏览器实时画面'}
            draggable={false}
          />
        ) : (
          <div className="bp-frame-loading">
            <LoaderCircle size={20} className="spin" aria-hidden="true" />
            <span className="bp-frame-loading-title">正在接收实时画面…</span>
            {activeTab.url ? <span className="bp-frame-loading-url">{activeTab.url}</span> : null}
          </div>
        )}

        <canvas ref={canvasRef} className="bp-overlay-canvas" aria-hidden="true" />

        {/* Hidden IME sink textarea: captures full CJK/IME composition, paste, and keyboard shortcuts. */}
        <textarea
          ref={imeSinkRef}
          className="bp-ime-sink"
          aria-label="页面键盘输入"
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          onFocus={() => setStageFocused(true)}
          onBlur={() => {
            setStageFocused(false);
            isComposingRef.current = false;
            compositionJustEndedRef.current = false;
            if (compositionEndTimerRef.current !== null) {
              window.clearTimeout(compositionEndTimerRef.current);
              compositionEndTimerRef.current = null;
            }
          }}
          onCompositionStart={() => {
            isComposingRef.current = true;
            compositionJustEndedRef.current = false;
            if (compositionEndTimerRef.current !== null) {
              window.clearTimeout(compositionEndTimerRef.current);
              compositionEndTimerRef.current = null;
            }
          }}
          onCompositionEnd={event => {
            isComposingRef.current = false;
            compositionJustEndedRef.current = true;
            const text = event.data;
            event.currentTarget.value = '';
            if (text) {
              onSendInput({ kind: 'text', text });
            }
            if (compositionEndTimerRef.current !== null) {
              window.clearTimeout(compositionEndTimerRef.current);
            }
            compositionEndTimerRef.current = window.setTimeout(() => {
              compositionEndTimerRef.current = null;
              compositionJustEndedRef.current = false;
            }, 0);
          }}
          onBeforeInput={event => {
            const nativeEvent = event.nativeEvent as InputEvent;
            if (isComposingRef.current || nativeEvent.isComposing) return;
            if (nativeEvent.inputType === 'insertCompositionText') return;
            if (nativeEvent.inputType === 'insertLineBreak') {
              event.preventDefault();
            }
          }}
          onInput={event => {
            if (isComposingRef.current) return;
            const value = event.currentTarget.value;
            event.currentTarget.value = '';
            if (compositionJustEndedRef.current) {
              compositionJustEndedRef.current = false;
              return;
            }
            if (value) {
              onSendInput({ kind: 'text', text: value });
            }
          }}
          onPaste={event => {
            const text = event.clipboardData.getData('text/plain');
            event.preventDefault();
            event.currentTarget.value = '';
            if (text) {
              onSendInput({ kind: 'text', text });
            }
          }}
          onKeyDown={event => {
            if (event.nativeEvent.isComposing || isComposingRef.current || event.key === 'Process') {
              return;
            }
            if (event.key === 'Escape' && pickMode) {
              event.preventDefault();
              event.stopPropagation();
              onExitPickMode();
              return;
            }
            if (MODIFIER_ONLY_KEYS.has(event.key)) {
              return;
            }

            const hasCommandModifier = event.ctrlKey || event.metaKey || event.altKey;
            const isPasteShortcut =
              (event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === 'v';
            if (isPasteShortcut) {
              // Let the browser fire onPaste so clipboard text forwards cleanly via `{ kind: 'text' }`.
              return;
            }

            const isSpaceKey = event.key === ' ' || event.key === 'Spacebar' || event.code === 'Space';
            if (isSpaceKey || SPECIAL_KEYS.has(event.key) || hasCommandModifier) {
              event.preventDefault();
              onSendInput({
                kind: 'key',
                key: isSpaceKey ? ' ' : event.key,
                code: isSpaceKey ? 'Space' : event.code,
                modifiers: mapModifiers(event),
              });
            }
          }}
        />
      </div>

      {pickMode ? (
        <div className="bp-pick-hint" role="status">
          <Crosshair size={12} aria-hidden="true" />
          <span>{picking ? '正在读取元素…' : '点击元素即可框选（Esc 退出）'}</span>
        </div>
      ) : null}
    </div>
  );
}
