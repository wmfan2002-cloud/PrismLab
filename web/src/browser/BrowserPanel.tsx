import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import { AlertCircle, Check, X } from 'lucide-react';
import { ErrorDetail } from '../ui/ErrorDetail';
import { BrowserAgentBanner } from './BrowserAgentBanner';
import { BrowserDiagnosticsDrawer } from './BrowserDiagnosticsDrawer';
import { BrowserReferenceTray } from './BrowserReferenceTray';
import { BrowserStage } from './BrowserStage';
import { BrowserTabBar } from './BrowserTabBar';
import { BrowserToolbar } from './BrowserToolbar';
import { useBrowserSession } from './useBrowserSession';
import type { BrowserPanelProps } from './types';

export function BrowserPanel({
  projectId,
  conversationId,
  visible = true,
  token,
  transport,
  onAttachToChat,
  onCiteToChat,
  onSendErrorToChat,
  onSendActionLedgerToChat,
  onActiveChange,
}: BrowserPanelProps) {
  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);

  const session = useBrowserSession({
    projectId,
    conversationId,
    visible,
    diagnosticsOpen,
    token,
    transport,
  });

  const onActiveChangeRef = useRef(onActiveChange);
  onActiveChangeRef.current = onActiveChange;

  const browserActive = Boolean(session.status?.running && (session.status?.tabs.length ?? 0) > 0);
  useEffect(() => {
    onActiveChangeRef.current?.(browserActive);
  }, [browserActive]);

  // Capture-phase Escape guard while pickMode is active so Esc exits pickMode instead of closing the sidebar.
  useEffect(() => {
    if (!visible || !session.pickMode) return;
    const onCaptureKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
      if (document.querySelector('dialog[open], [role="dialog"][aria-modal="true"]')) return;
      event.preventDefault();
      event.stopPropagation();
      session.setPickMode(false);
    };
    window.addEventListener('keydown', onCaptureKeyDown, true);
    return () => window.removeEventListener('keydown', onCaptureKeyDown, true);
  }, [visible, session.pickMode, session.setPickMode]);

  const handlePanelKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLElement>) => {
      if (event.key === 'Escape' && session.pickMode && !event.nativeEvent.isComposing) {
        event.preventDefault();
        event.stopPropagation();
        session.setPickMode(false);
      }
    },
    [session.pickMode, session.setPickMode],
  );

  const handleCaptureScreenshot = useCallback(async () => {
    const result = await session.captureScreenshot({ fullPage: false });
    if (result && result.path && onAttachToChat) {
      onAttachToChat({
        path: result.path,
        title: result.title,
        url: result.url,
        width: result.width,
        height: result.height,
        bytes: result.bytes,
      });
    }
  }, [session, onAttachToChat]);

  const handleCiteAll = useCallback(
    (text: string, attachmentPaths: string[]) => {
      onCiteToChat?.(text, attachmentPaths);
      session.clearReferences();
      session.setPickMode(false);
    },
    [onCiteToChat, session],
  );

  const handleCiteOne = useCallback(
    (id: string, text: string, attachmentPaths: string[]) => {
      onCiteToChat?.(text, attachmentPaths);
      session.removeReference(id);
    },
    [onCiteToChat, session],
  );

  const handleSendActionLedger = useCallback(
    (markdown: string) => {
      if (onSendActionLedgerToChat) {
        onSendActionLedgerToChat(markdown);
      } else if (onSendErrorToChat) {
        onSendErrorToChat(markdown);
      } else if (onCiteToChat) {
        onCiteToChat(markdown, []);
      }
    },
    [onSendActionLedgerToChat, onSendErrorToChat, onCiteToChat],
  );
  const canSendActionLedger = Boolean(onSendActionLedgerToChat || onSendErrorToChat || onCiteToChat);

  const available = session.status?.available ?? true;
  const controlMode = session.status?.control_mode ?? 'shared';

  return (
    <section
      className="bp-panel"
      aria-label="内置浏览器"
      hidden={!visible}
      data-visible={visible ? 'true' : 'false'}
      onKeyDown={handlePanelKeyDown}
    >
      <BrowserTabBar
        tabs={session.status?.tabs ?? []}
        activeTabId={session.activeTabId}
        agentAction={session.agentAction}
        streamState={session.streamState}
        available={available}
        busy={session.busyNavigation}
        onSelectTab={session.selectTab}
        onCloseTab={session.closeTab}
        onCreateTab={() => void session.openTab()}
      />

      <BrowserToolbar
        activeTab={session.activeTab}
        available={available}
        running={Boolean(session.status?.running)}
        shuttingDown={session.shuttingDown}
        controlMode={controlMode}
        viewportPreset={session.viewportPreset}
        pickMode={session.pickMode}
        capturing={session.capturing}
        busyNavigation={session.busyNavigation}
        diagnosticsOpen={diagnosticsOpen}
        errorCount={session.errorCount}
        onNavigate={url => void session.navigate(url)}
        onHistory={action => void session.goHistory(action)}
        onControlMode={mode => void session.setControlMode(mode)}
        onViewportPreset={preset => void session.changeViewport(preset)}
        onTogglePickMode={session.togglePickMode}
        onCaptureScreenshot={() => void handleCaptureScreenshot()}
        onToggleDiagnostics={() => {
          setDiagnosticsOpen(prev => {
            const next = !prev;
            if (next) void session.refreshDiagnostics();
            return next;
          });
        }}
        onShutdown={() => void session.shutdownSession()}
      />

      <BrowserAgentBanner
        agentAction={session.agentAction}
        activeTabId={session.activeTabId}
        controlMode={controlMode}
        pendingDialog={session.pendingDialog}
        onTakeover={() => void session.setControlMode('human_takeover')}
        onResumeShared={() => void session.setControlMode('shared')}
        onRespondDialog={(accept, promptText) => void session.respondDialog(accept, promptText)}
      />

      {session.error ? (
        <div className="bp-feedback-bar bp-feedback-error" role="alert">
          <AlertCircle size={12} className="bp-feedback-icon" aria-hidden="true" />
          <div className="bp-feedback-text">
            {session.error.summary}
            <ErrorDetail text={session.error.detail} summary={session.error.summary} />
          </div>
          <button
            type="button"
            className="bp-feedback-dismiss"
            aria-label="关闭错误信息"
            title="关闭"
            onClick={session.dismissError}
          >
            <X size={16} aria-hidden="true" />
          </button>
        </div>
      ) : null}

      {session.notice ? (
        <div className="bp-feedback-bar bp-feedback-notice" role="status" aria-live="polite">
          <Check size={12} className="bp-feedback-icon" aria-hidden="true" />
          <span className="bp-feedback-text">{session.notice}</span>
        </div>
      ) : null}

      <BrowserStage
        status={session.status}
        loadingStatus={session.loadingStatus}
        activeTab={session.activeTab}
        frame={session.activeFrame}
        agentAction={session.agentAction}
        controlMode={controlMode}
        viewportPreset={session.viewportPreset}
        pickMode={session.pickMode}
        picking={session.picking}
        busyNavigation={session.busyNavigation}
        references={session.references}
        highlightedReferenceId={session.highlightedReferenceId}
        recentUrls={session.recentUrls}
        onOpenUrl={url => void session.navigate(url)}
        onRefreshStatus={() => void session.refreshStatus()}
        onClearRecentUrls={session.clearRecentUrls}
        onSendInput={session.sendInput}
        onPickAt={(x, y, crop) => void session.pickAt(x, y, crop)}
        onExitPickMode={() => session.setPickMode(false)}
      />

      <BrowserReferenceTray
        references={session.references}
        highlightedId={session.highlightedReferenceId}
        onHighlight={session.setHighlightedReferenceId}
        onUpdateNote={session.updateReferenceNote}
        onRemove={session.removeReference}
        onClear={session.clearReferences}
        onCiteAll={handleCiteAll}
        onCiteOne={handleCiteOne}
      />

      <BrowserDiagnosticsDrawer
        open={diagnosticsOpen}
        pageUrl={session.activeTab?.url ?? ''}
        consoleEntries={session.consoleEntries}
        networkEntries={session.networkEntries}
        actionLedger={session.actionLedger}
        onRefresh={() => void session.refreshDiagnostics()}
        onClear={session.clearDiagnostics}
        onClearActionLedger={session.clearActionLedger}
        onHoverActionRect={session.setHighlightedActionRect}
        onClose={() => setDiagnosticsOpen(false)}
        onSendErrorToChat={onSendErrorToChat}
        onSendActionLedgerToChat={canSendActionLedger ? handleSendActionLedger : undefined}
      />
    </section>
  );
}

export default BrowserPanel;
