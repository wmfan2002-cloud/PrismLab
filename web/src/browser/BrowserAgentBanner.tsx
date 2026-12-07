import { useEffect, useState } from 'react';
import { AlertCircle, CheckCircle2, Eye, Hand, MessageSquareWarning } from 'lucide-react';
import type { BrowserAgentAction, BrowserControlMode, BrowserDialog } from './types';

export type BrowserAgentBannerProps = {
  agentAction: BrowserAgentAction | null;
  activeTabId: string | null;
  controlMode: BrowserControlMode;
  pendingDialog: BrowserDialog | null;
  onTakeover: () => void;
  onResumeShared: () => void;
  onRespondDialog: (accept: boolean, promptText?: string) => void;
};

function dialogKindLabel(kind: string): string {
  switch (kind) {
    case 'alert':
      return '页面提醒';
    case 'confirm':
      return '页面确认';
    case 'prompt':
      return '页面输入';
    case 'beforeunload':
      return '离开确认';
    default:
      return '页面弹窗';
  }
}

export function BrowserAgentBanner({
  agentAction,
  activeTabId,
  controlMode,
  pendingDialog,
  onTakeover,
  onResumeShared,
  onRespondDialog,
}: BrowserAgentBannerProps) {
  const [promptValue, setPromptValue] = useState(pendingDialog?.default_prompt ?? '');

  useEffect(() => {
    setPromptValue(pendingDialog?.default_prompt ?? '');
  }, [pendingDialog]);

  const agentPhase = agentAction?.phase ?? 'done';
  const showAgentBanner =
    agentAction !== null && (!activeTabId || !agentAction.tab_id || agentAction.tab_id === activeTabId);
  const showTakeoverBanner = controlMode === 'human_takeover';
  const showDialogBanner = pendingDialog !== null;

  if (!showAgentBanner && !showTakeoverBanner && !showDialogBanner) {
    return null;
  }

  return (
    <div className="bp-banners">
      {showAgentBanner && agentAction ? (
        <div
          className="bp-agent-banner"
          data-phase={agentPhase}
          role="status"
          aria-live="polite"
        >
          <div className="bp-agent-banner-main">
            {agentPhase === 'running' ? (
              <span className="bp-live-dot bp-live-dot-pulse" aria-hidden="true" />
            ) : agentPhase === 'done' ? (
              <CheckCircle2 size={12} className="bp-banner-icon-done" aria-hidden="true" />
            ) : (
              <AlertCircle size={12} className="bp-banner-icon-error" aria-hidden="true" />
            )}

            <span className="bp-agent-banner-text">
              <strong className="bp-agent-actor">{agentAction.actor_label}</strong>
              {agentPhase === 'running'
                ? ' 正在执行 '
                : agentPhase === 'done'
                  ? ' 已完成 '
                  : ' 执行失败 '}
              <code className="bp-agent-tool">{agentAction.tool}</code>
              {agentAction.summary ? (
                <span className="bp-agent-summary"> · {agentAction.summary}</span>
              ) : null}
            </span>
          </div>

          {agentPhase === 'running' && controlMode !== 'human_takeover' ? (
            <button
              type="button"
              className="bp-banner-btn bp-banner-btn-takeover"
              onClick={onTakeover}
            >
              <Hand size={12} aria-hidden="true" />
              <span>人工接管</span>
            </button>
          ) : null}
        </div>
      ) : null}

      {showTakeoverBanner ? (
        <div className="bp-takeover-banner" role="status" aria-live="polite">
          <div className="bp-takeover-main">
            <Hand size={12} aria-hidden="true" />
            <span>人工接管中，Agent 已暂停操作</span>
          </div>
          <button
            type="button"
            className="bp-banner-btn"
            onClick={onResumeShared}
          >
            <Eye size={12} aria-hidden="true" />
            <span>恢复共享</span>
          </button>
        </div>
      ) : null}

      {showDialogBanner && pendingDialog ? (
        <div className="bp-dialog-banner" role="alertdialog" aria-label={dialogKindLabel(pendingDialog.kind)}>
          <div className="bp-dialog-header">
            <MessageSquareWarning size={12} className="bp-dialog-icon" aria-hidden="true" />
            <span className="bp-dialog-kind">{dialogKindLabel(pendingDialog.kind)}</span>
            <p className="bp-dialog-message">{pendingDialog.message || '页面弹窗等待处理'}</p>
          </div>

          <form
            className="bp-dialog-controls"
            onSubmit={event => {
              event.preventDefault();
              onRespondDialog(true, pendingDialog.kind === 'prompt' ? promptValue : undefined);
            }}
          >
            {pendingDialog.kind === 'prompt' ? (
              <input
                type="text"
                className="bp-dialog-input"
                aria-label="弹窗回复内容"
                value={promptValue}
                placeholder="输入回复"
                onChange={event => setPromptValue(event.target.value)}
              />
            ) : null}
            <div className="bp-dialog-actions">
              {pendingDialog.kind !== 'alert' ? (
                <button
                  type="button"
                  className="bp-banner-btn"
                  onClick={() => onRespondDialog(false)}
                >
                  取消
                </button>
              ) : null}
              <button
                type="submit"
                className="bp-banner-btn bp-banner-btn-primary"
              >
                确定
              </button>
            </div>
          </form>
        </div>
      ) : null}
    </div>
  );
}
