import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { Modal } from '../ui';
import {
  ackDesktopClose,
  listenDesktopEvent,
  respondDesktopClose,
} from './desktopBridge';

export type DesktopCloseOwnership = 'owned' | 'attached';
export type DesktopCloseAction = 'tray' | 'quit' | 'cancel';

export type DesktopCloseRequestPayload = {
  requestId: string;
  ownership: DesktopCloseOwnership;
  activeAgents?: number;
  trayAvailable?: boolean;
};

export type DesktopCloseRequestReply = {
  accepted: boolean;
};

export type DesktopCloseStatusReply =
  | { state: 'pending' }
  | { state: 'decided'; action: DesktopCloseAction; remember: boolean }
  | { state: 'idle' };

export type DesktopCloseBridge = {
  request(payload: DesktopCloseRequestPayload): DesktopCloseRequestReply;
  status(requestId: string): DesktopCloseStatusReply;
  cancel(requestId?: string): void;
};

declare global {
  interface Window {
    __PRISMLAB_DESKTOP_CLOSE__?: DesktopCloseBridge;
  }
}

type NormalizedCloseRequest = {
  requestId: string;
  ownership: DesktopCloseOwnership;
  activeAgents: number;
  trayAvailable: boolean;
};

type CloseDecision = {
  state: 'decided';
  action: DesktopCloseAction;
  remember: boolean;
};

const MAX_REQUEST_ID_LENGTH = 128;
const MAX_DECISIONS = 64;

const OWNED_DESCRIPTION =
  '最小化到系统托盘会保持本地服务、通知与后台 Agent 继续运行，随时可从托盘图标重新打开；直接退出会安全保存会话并停止本地协作服务（工作区修改与记录保留）。';

const ATTACHED_DESCRIPTION =
  '最小化到系统托盘会保持通知与快捷入口，随时可从托盘图标重新打开；直接退出仅关闭桌面窗口，后台运行中的 Agent 不受影响。';

function normalizeRequest(input: unknown): NormalizedCloseRequest | null {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return null;
  let requestId: unknown;
  let ownership: unknown;
  let activeAgents: unknown;
  let trayAvailable: unknown;
  try {
    const record = input as Record<string, unknown>;
    requestId = record.requestId;
    ownership = record.ownership;
    activeAgents = record.activeAgents;
    trayAvailable = record.trayAvailable;
  } catch {
    return null;
  }
  if (typeof requestId !== 'string') return null;
  const trimmedId = requestId.trim();
  if (!trimmedId || trimmedId.length > MAX_REQUEST_ID_LENGTH) return null;
  if (ownership !== 'owned' && ownership !== 'attached') return null;
  const count =
    typeof activeAgents === 'number' && Number.isFinite(activeAgents) && activeAgents > 0
      ? Math.floor(activeAgents)
      : 0;
  return {
    requestId: trimmedId,
    ownership,
    activeAgents: count,
    trayAvailable: trayAvailable !== false,
  };
}

export type DesktopCloseDialogProps = {
  open: boolean;
  ownership: DesktopCloseOwnership;
  activeAgents?: number;
  trayAvailable?: boolean;
  onSelect: (action: DesktopCloseAction, remember: boolean) => void;
};

/**
 * Clean Antumi-style desktop close dialog: lets the user choose between minimizing to tray,
 * quitting directly, or cancelling, with an optional "记住我的选择" checkbox.
 * Never blocks direct exit on unsaved drafts, open dialogs, or running agents.
 */
export function DesktopCloseDialog({
  open,
  ownership,
  activeAgents = 0,
  trayAvailable = true,
  onSelect,
}: DesktopCloseDialogProps) {
  const [remember, setRemember] = useState(false);
  const descriptionId = useId();
  const canMinimizeToTray = trayAvailable !== false;
  const runningAgents =
    typeof activeAgents === 'number' && Number.isFinite(activeAgents) && activeAgents > 0
      ? Math.floor(activeAgents)
      : 0;

  useEffect(() => {
    if (!open) setRemember(false);
  }, [open]);

  if (!open) return null;

  const description = ownership === 'attached' ? ATTACHED_DESCRIPTION : OWNED_DESCRIPTION;

  const submit = (action: DesktopCloseAction) => {
    onSelect(action, action === 'cancel' ? false : remember);
  };

  return (
    <Modal
      title="关闭 PrismLab"
      onClose={() => submit('cancel')}
      trackWork={false}
      dismissButton={false}
      className="desktop-close-dialog"
    >
      <form
        className="desktop-close-form"
        aria-describedby={descriptionId}
        onSubmit={event => {
          event.preventDefault();
          if (canMinimizeToTray) submit('tray');
        }}
      >
        <div className="modal-body desktop-close-body">
          <p id={descriptionId} className="desktop-close-description">
            {description}
          </p>
          {runningAgents > 0 && (
            <p className="desktop-close-agents">
              {`当前有 ${runningAgents} 个协作助手正在后台推进，最小化到托盘可继续运行。`}
            </p>
          )}
          <label className="desktop-close-remember">
            <input
              type="checkbox"
              checked={remember}
              onChange={event => setRemember(event.target.checked)}
            />
            <span>记住我的选择</span>
          </label>
        </div>

        <footer className="modal-footer desktop-close-footer">
          <button
            type="button"
            className="button secondary"
            data-autofocus={!canMinimizeToTray ? 'true' : undefined}
            onClick={() => submit('cancel')}
          >
            取消
          </button>
          <button
            type="button"
            className={canMinimizeToTray ? 'button secondary' : 'button primary'}
            onClick={() => submit('quit')}
          >
            直接退出
          </button>
          {canMinimizeToTray && (
            <button
              type="submit"
              className="button primary"
              data-autofocus="true"
            >
              最小化到托盘
            </button>
          )}
        </footer>
      </form>
    </Modal>
  );
}

export type DesktopCloseDialogHostProps = {
  /** Notifies the lifecycle owner when a new close prompt opens. */
  onRequest?: (requestId: string) => void;
  /** Notifies the lifecycle owner whenever the user resolves a desktop close prompt. */
  onDecision?: (decision: {
    requestId: string;
    action: DesktopCloseAction;
    remember: boolean;
  }) => void;
};

/**
 * Registers the narrow `window.__PRISMLAB_DESKTOP_CLOSE__` bridge and hosts the
 * desktop close confirmation dialog without polluting browser-mode UI.
 */
export function DesktopCloseDialogHost({ onRequest, onDecision }: DesktopCloseDialogHostProps) {
  const [activeRequest, setActiveRequest] = useState<NormalizedCloseRequest | null>(null);
  const activeRef = useRef<NormalizedCloseRequest | null>(null);
  const decisionsRef = useRef<Map<string, CloseDecision>>(new Map());
  const ipcRequestIdsRef = useRef<Set<string>>(new Set());
  const ackedRequestIdsRef = useRef<Set<string>>(new Set());
  const onRequestRef = useRef(onRequest);
  onRequestRef.current = onRequest;
  const onDecisionRef = useRef(onDecision);
  onDecisionRef.current = onDecision;

  useEffect(() => {
    const currentId = activeRequest?.requestId;
    if (!currentId || !ipcRequestIdsRef.current.has(currentId) || ackedRequestIdsRef.current.has(currentId)) {
      return;
    }
    ackedRequestIdsRef.current.add(currentId);
    void ackDesktopClose(currentId).catch(() => undefined);
  }, [activeRequest]);

  const handleSelect = useCallback((action: DesktopCloseAction, remember: boolean) => {
    const current = activeRef.current;
    if (!current) return;
    const normalizedRemember = action === 'cancel' ? false : Boolean(remember);
    const decisions = decisionsRef.current;
    if (decisions.size >= MAX_DECISIONS) {
      const oldest = decisions.keys().next().value;
      if (oldest !== undefined) decisions.delete(oldest);
    }
    decisions.set(current.requestId, {
      state: 'decided',
      action,
      remember: normalizedRemember,
    });
    const isIpcRequest = ipcRequestIdsRef.current.delete(current.requestId);
    ackedRequestIdsRef.current.delete(current.requestId);
    activeRef.current = null;
    setActiveRequest(null);
    onDecisionRef.current?.({
      requestId: current.requestId,
      action,
      remember: normalizedRemember,
    });
    if (isIpcRequest) {
      void respondDesktopClose({
        requestId: current.requestId,
        action,
        remember: normalizedRemember,
      }).catch(() => undefined);
    }
  }, []);

  useEffect(() => {
    if (typeof window === 'undefined') return;
    let live = true;
    const decisions = decisionsRef.current;

    const cancelActive = (requestId?: unknown) => {
      if (!live) return;
      const current = activeRef.current;
      if (!current) return;
      if (requestId === undefined || requestId === null || requestId === '') {
        ipcRequestIdsRef.current.delete(current.requestId);
        ackedRequestIdsRef.current.delete(current.requestId);
        activeRef.current = null;
        setActiveRequest(null);
        return;
      }
      if (typeof requestId === 'string' && current.requestId === requestId.trim()) {
        ipcRequestIdsRef.current.delete(current.requestId);
        ackedRequestIdsRef.current.delete(current.requestId);
        activeRef.current = null;
        setActiveRequest(null);
      }
    };

    const unsubRequested = listenDesktopEvent('desktop:close-requested', payload => {
      if (!live) return;
      const parsed = normalizeRequest(payload);
      if (!parsed || decisions.has(parsed.requestId)) return;
      ipcRequestIdsRef.current.add(parsed.requestId);
      activeRef.current = parsed;
      setActiveRequest(parsed);
      onRequestRef.current?.(parsed.requestId);
    });

    const unsubCancelled = listenDesktopEvent('desktop:close-cancelled', payload => {
      const id =
        typeof payload === 'string'
          ? payload
          : payload && typeof payload === 'object'
            ? (payload as { requestId?: unknown }).requestId
            : undefined;
      cancelActive(id);
    });

    let bridge: DesktopCloseBridge | null = null;
    if (!window.__PRISMLAB_DESKTOP_CLOSE__) {
      bridge = Object.freeze({
        request(payload: DesktopCloseRequestPayload): DesktopCloseRequestReply {
          if (!live) return { accepted: false };
          const parsed = normalizeRequest(payload);
          if (!parsed) return { accepted: false };
          if (decisions.has(parsed.requestId)) return { accepted: false };
          activeRef.current = parsed;
          setActiveRequest(parsed);
          onRequestRef.current?.(parsed.requestId);
          return { accepted: true };
        },
        status(requestId: string): DesktopCloseStatusReply {
          if (!live || typeof requestId !== 'string') return { state: 'idle' };
          const trimmedId = requestId.trim();
          if (!trimmedId) return { state: 'idle' };
          if (activeRef.current?.requestId === trimmedId) return { state: 'pending' };
          const decided = decisions.get(trimmedId);
          return decided ? { ...decided } : { state: 'idle' };
        },
        cancel(requestId?: string): void {
          cancelActive(requestId);
        },
      });

      Object.defineProperty(window, '__PRISMLAB_DESKTOP_CLOSE__', {
        configurable: true,
        enumerable: false,
        value: bridge,
      });
    }

    return () => {
      live = false;
      unsubRequested();
      unsubCancelled();
      activeRef.current = null;
      decisions.clear();
      ipcRequestIdsRef.current.clear();
      ackedRequestIdsRef.current.clear();
      if (bridge && window.__PRISMLAB_DESKTOP_CLOSE__ === bridge) {
        delete window.__PRISMLAB_DESKTOP_CLOSE__;
      }
    };
  }, []);

  if (!activeRequest) return null;

  return (
    <DesktopCloseDialog
      key={activeRequest.requestId}
      open
      ownership={activeRequest.ownership}
      activeAgents={activeRequest.activeAgents}
      trayAvailable={activeRequest.trayAvailable}
      onSelect={handleSelect}
    />
  );
}

export default DesktopCloseDialog;
