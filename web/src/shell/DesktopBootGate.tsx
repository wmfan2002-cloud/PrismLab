import { useEffect, useRef, useState, useSyncExternalStore, type MouseEvent, type ReactNode } from 'react';
import { LoaderCircle, Minus, X } from 'lucide-react';
import { Prism } from '../ui';
import {
  useRuntimeConnection,
  type DesktopConnectionState,
} from '../runtimeConnection';
import {
  chooseExistingService,
  getDesktopCapabilities,
  invokeWindowControl,
  subscribeDesktopCapabilities,
} from './desktopBridge';

export interface DesktopBootGateProps {
  /** Optional state override for controlled callers and unit tests. */
  state?: DesktopConnectionState | null;
  /** Optional version tag displayed next to the PrismLab mark. */
  version?: string;
  /** Optional workbench children; remain mounted during `connected`, `recovering`, and `ended`. */
  children?: ReactNode;
}

const DEFAULT_CONNECTING_STATE: DesktopConnectionState = {
  state: 'connecting',
  title: '正在打开工作台',
  message: '正在核对本地服务与工作区。',
};

const DEFAULT_RECOVERING_TEXT = '正在恢复本地服务，当前草稿与标签已保留…';

const STATE_BADGE: Record<'connecting' | 'installation_check' | 'error', { label: string; tone: 'connecting' | 'warning' | 'error' }> = {
  connecting: { label: '连接中', tone: 'connecting' },
  installation_check: { label: '需要核对', tone: 'warning' },
  error: { label: '无法打开', tone: 'error' },
};

/**
 * Native-feeling desktop boot, version-check, error overlay, and non-blocking recovery banner.
 * Browser mode renders children untouched (or null when used as a standalone overlay).
 */
export function DesktopBootGate({ state: stateOverride, version, children }: DesktopBootGateProps) {
  const connection = useRuntimeConnection();
  const capabilities = useSyncExternalStore(
    subscribeDesktopCapabilities,
    getDesktopCapabilities,
    getDesktopCapabilities,
  );
  const [busyPromptId, setBusyPromptId] = useState<string | null>(null);
  const [actionError, setActionError] = useState('');
  const recheckButtonRef = useRef<HTMLButtonElement | null>(null);

  const effectiveState: DesktopConnectionState | null =
    stateOverride !== undefined
      ? stateOverride
      : connection.mode === 'desktop'
        ? connection.desktopState ?? (connection.apiOrigin ? null : DEFAULT_CONNECTING_STATE)
        : null;

  const activePromptId =
    effectiveState?.state === 'installation_check' ? effectiveState.promptId : null;

  useEffect(() => {
    setActionError('');
    setBusyPromptId(prev => (prev && prev === activePromptId ? prev : null));
    if (activePromptId) {
      recheckButtonRef.current?.focus();
    }
  }, [activePromptId]);

  if (
    !effectiveState
    || effectiveState.state === 'connected'
    || effectiveState.state === 'ended'
    || effectiveState.state === 'recovering'
  ) {
    const recovering = effectiveState?.state === 'recovering';
    const detail = recovering ? effectiveState.message?.trim() : '';
    const bannerText =
      detail && detail !== DEFAULT_RECOVERING_TEXT
        ? `${DEFAULT_RECOVERING_TEXT} ${detail}`
        : DEFAULT_RECOVERING_TEXT;
    return (
      <>
        {recovering ? (
          <div className="desktop-boot-recovering-wrap" aria-live="polite">
            <div className="desktop-boot-recovering" role="status">
              <LoaderCircle size={14} strokeWidth={1.75} className="desktop-boot-recovering-spinner" aria-hidden="true" />
              <span className="desktop-boot-recovering-text">{bannerText}</span>
            </div>
          </div>
        ) : null}
        {children ?? null}
      </>
    );
  }

  const badge = STATE_BADGE[effectiveState.state];
  const isBusy = activePromptId !== null && busyPromptId === activePromptId;
  const displayVersion =
    effectiveState.state === 'installation_check' && effectiveState.version
      ? effectiveState.version
      : version;
  const versionLabel = displayVersion && displayVersion.length <= 64 ? `Desktop ${displayVersion}` : 'Desktop';
  const showErrorHelp =
    effectiveState.state === 'error' && !effectiveState.message.includes('重新打开');

  async function handleChoose(useExisting: boolean) {
    if (effectiveState?.state !== 'installation_check' || isBusy) return;
    const promptId = effectiveState.promptId;
    setBusyPromptId(promptId);
    setActionError('');
    try {
      await chooseExistingService(promptId, useExisting);
    } catch {
      setBusyPromptId(current => (current === promptId ? null : current));
      setActionError('无法提交当前选择；此提示可能已失效。可重新检查，或关闭窗口后重新打开。');
    }
  }

  function handleChromeMouseDown(event: MouseEvent<HTMLElement>) {
    if (!capabilities.titlebar || event.button !== 0) return;
    if (event.target instanceof Element && event.target.closest('button')) return;
    void invokeWindowControl('startDragging').catch(() => undefined);
  }

  return (
    <main className="desktop-boot-gate" data-boot-state={badge.tone}>
      {capabilities.titlebar && (
        <header className="desktop-boot-chrome" onMouseDown={handleChromeMouseDown}>
          <div className="desktop-boot-chrome-controls" role="group" aria-label="窗口控制">
            <button
              type="button"
              className="desktop-boot-chrome-btn"
              aria-label="最小化"
              title="最小化"
              onClick={() => void invokeWindowControl('minimize').catch(() => undefined)}
            >
              <Minus size={14} strokeWidth={1.5} aria-hidden="true" />
            </button>
            <button
              type="button"
              className="desktop-boot-chrome-btn is-close"
              aria-label="关闭窗口"
              title="关闭窗口"
              onClick={() => void invokeWindowControl('close').catch(() => undefined)}
            >
              <X size={14} strokeWidth={1.5} aria-hidden="true" />
            </button>
          </div>
        </header>
      )}

      <div className="desktop-boot-shell">
        <div className="desktop-boot-brand">
          <Prism />
          <strong className="desktop-boot-brand-name">PrismLab</strong>
          <span className="desktop-boot-tag">{versionLabel}</span>
        </div>

        <section
          className="desktop-boot-card"
          aria-labelledby="desktop-boot-title"
          aria-busy={effectiveState.state === 'connecting' || isBusy || undefined}
        >
          <p className="desktop-boot-state">
            <span className="desktop-boot-dot" aria-hidden="true" />
            <span>{badge.label}</span>
          </p>

          <h1 id="desktop-boot-title" className="desktop-boot-title">
            {effectiveState.title}
          </h1>

          <p
            className="desktop-boot-message"
            role={effectiveState.state === 'error' ? 'alert' : 'status'}
          >
            {effectiveState.message}
          </p>

          {effectiveState.state === 'connecting' && (
            <div className="desktop-boot-progress" aria-hidden="true">
              <span className="desktop-boot-progress-bar" />
            </div>
          )}

          {showErrorHelp && (
            <p className="desktop-boot-help">
              关闭此窗口后重新打开即可重试；已有项目与任务会保留。
            </p>
          )}

          {effectiveState.state === 'installation_check' && (
            <>
              <div className="desktop-boot-actions">
                <button
                  ref={recheckButtonRef}
                  type="button"
                  className="desktop-boot-button"
                  disabled={isBusy}
                  onClick={() => void handleChoose(false)}
                >
                  重新检查
                </button>
                <button
                  type="button"
                  className="desktop-boot-button is-primary"
                  disabled={isBusy}
                  onClick={() => void handleChoose(true)}
                >
                  打开现有工作台处理退出
                </button>
              </div>
              {actionError && (
                <p className="desktop-boot-action-error" role="alert">
                  {actionError}
                </p>
              )}
            </>
          )}
        </section>
      </div>
    </main>
  );
}

export default DesktopBootGate;
