import { useEffect, useState } from 'react';
import { Bot, ChevronDown, Info, LockKeyhole, RefreshCw, Settings2 } from 'lucide-react';
import { Button, Callout, IconButton } from '../ui';
import { isNativeRuntime } from './labels';
import type { AgentInstance, ProjectSnapshot } from './types';
import { chatReadiness } from './chatReadiness';
import { canQuickStart } from './quickStart';
import QuestionInbox from './QuestionInbox';
import { useLabServiceEnded } from '../labActivity';
import { coordinatorFaultState } from './workerState';

/**
 * Notices docked above the composer, most actionable first: persistent read failures (hairline strip with
 * spinning RefreshCw icon button), missing coordinator, and compact 1-line readiness bar without raw <details>
 * accordions or underlined text-link chrome.
 */
export default function ChatNotices({ project, coordinator, initializing, connected, locked, refreshError, feedError, refreshing = false, feedRefreshing = false, onRetryRefresh, onRetryFeed, onStart, onProfile, onAuthorize, onOpenQuestion, activeQuestionId, instances, draftQuestionIds }: {
  project: ProjectSnapshot; coordinator?: AgentInstance; initializing: boolean; connected: boolean; locked: boolean;
  refreshError: string; feedError?: string; refreshing?: boolean; feedRefreshing?: boolean;
  onRetryRefresh: () => void; onRetryFeed: () => void; onStart: () => void; onProfile: () => void; onAuthorize: () => void; onOpenQuestion?: (id: string) => void;
  activeQuestionId?: string; instances?: AgentInstance[]; draftQuestionIds?: string[];
}) {
  const serviceEnded = useLabServiceEnded();
  const [errorDetailOpen, setErrorDetailOpen] = useState(false);
  const [readinessDetailOpen, setReadinessDetailOpen] = useState(false);
  const readiness = initializing ? null : chatReadiness(project, coordinator);
  const fault = initializing ? null : coordinatorFaultState(project);
  const sourceLabel = coordinator && isNativeRuntime(coordinator.runtime) ? '配置来源' : '启动程序';
  const disabled = !connected || locked;
  const activeError = refreshError || feedError || '';
  const isRefreshFailure = Boolean(refreshError);
  const errorDetailText = activeError.trim();
  const errorSpinning = isRefreshFailure ? refreshing : feedRefreshing;
  const hasReadinessDetails = Boolean(readiness && readiness.details.length > 0);

  useEffect(() => {
    if (!activeError) setErrorDetailOpen(false);
  }, [activeError]);

  useEffect(() => {
    if (!hasReadinessDetails) setReadinessDetailOpen(false);
  }, [hasReadinessDetails]);

  return <>
    {onOpenQuestion && <QuestionInbox project={project} disabled={!connected || locked} activeId={activeQuestionId} onOpen={onOpenQuestion} instances={instances} draftIds={draftQuestionIds}/>}
    {!serviceEnded && activeError && (
      <div className="chat-status-strip" role="status">
        <div className="chat-status-strip-main">
          <Info size={14} strokeWidth={1.75} aria-hidden="true"/>
          <span className="chat-status-strip-text">
            {isRefreshFailure ? '读取最新状态失败，请重试。' : '读取对话记录失败，稍后自动重试。'}
          </span>
          <span className="chat-status-strip-actions">
            {errorDetailText && (
              <IconButton
                size="xs"
                label={errorDetailOpen ? '收起详情' : '查看详情'}
                title={errorDetailOpen ? '收起详情' : '查看详情'}
                aria-expanded={errorDetailOpen}
                icon={<ChevronDown size={13} strokeWidth={1.75} className={errorDetailOpen ? 'is-rotated' : undefined} aria-hidden="true"/>}
                onClick={() => setErrorDetailOpen(open => !open)}
              />
            )}
            <IconButton
              size="xs"
              label="重新读取"
              title="重新读取"
              aria-busy={errorSpinning || undefined}
              disabled={errorSpinning}
              icon={<RefreshCw size={13} strokeWidth={1.75} className={errorSpinning ? 'spin' : undefined} aria-hidden="true"/>}
              onClick={isRefreshFailure ? onRetryRefresh : onRetryFeed}
            />
          </span>
        </div>
        {errorDetailOpen && errorDetailText && (
          <div className="chat-status-strip-detail">
            <pre className="error-notice-raw">{errorDetailText}</pre>
          </div>
        )}
      </div>
    )}
    {!serviceEnded && fault && <Callout tone="warning" role="status" icon={<Info size={16}/>}><strong>{fault.label}。</strong>{' '}{fault.detail}</Callout>}
    {/* A first message starts the conversation by itself; the choice is asked for only when it cannot. */}
    {!serviceEnded && !coordinator && !initializing && !canQuickStart(project) && (
      <Callout
        tone="accent"
        icon={<Bot size={16}/>}
        actions={<Button size="sm" variant="quiet" onClick={onStart} disabled={disabled}>设置主控</Button>}
      >
        设置主控后即可开始对话。
      </Callout>
    )}
    {!serviceEnded && readiness && (
      <section className="chat-readiness" aria-label="开始前需处理">
        <div className="chat-readiness-main">
          <LockKeyhole size={14} strokeWidth={1.75} aria-hidden="true"/>
          <p role="status" title={readiness.details.length ? readiness.details.join('\n') : undefined}>{readiness.reason}</p>
          <div className="chat-readiness-actions">
            {readiness.details.length > 0 && (
              <IconButton
                size="xs"
                label={readinessDetailOpen ? '收起说明' : '查看说明'}
                title={readinessDetailOpen ? '收起说明' : '查看说明'}
                aria-expanded={readinessDetailOpen}
                icon={<Info size={13} strokeWidth={1.75} aria-hidden="true"/>}
                onClick={() => setReadinessDetailOpen(open => !open)}
              />
            )}
            {coordinator && !project.recovery && (
              <IconButton
                size="xs"
                label={readiness.action === 'profile' ? readiness.authorizationLabel : sourceLabel}
                title={readiness.action === 'profile' ? '打开设置 / 用量设置' : sourceLabel}
                icon={<Settings2 size={13} strokeWidth={1.75} aria-hidden="true"/>}
                onClick={readiness.action === 'profile' ? onAuthorize : onProfile}
                disabled={disabled}
              />
            )}
            <IconButton
              size="xs"
              label="重新核对"
              title="重新核对"
              aria-busy={refreshing || undefined}
              disabled={disabled || refreshing}
              icon={<RefreshCw size={13} strokeWidth={1.75} className={refreshing ? 'spin' : undefined} aria-hidden="true"/>}
              onClick={onRetryRefresh}
            />
            <Button
              size="sm"
              variant="quiet"
              className="chat-readiness-action"
              onClick={readiness.action === 'profile' ? onProfile : onAuthorize}
              disabled={disabled}
            >
              {readiness.action === 'profile' ? sourceLabel : readiness.authorizationLabel}
            </Button>
          </div>
        </div>
        {readinessDetailOpen && readiness.details.length > 0 && (
          <div className="chat-readiness-note">
            {readiness.details.map(detail => <p key={detail}>{detail}</p>)}
          </div>
        )}
      </section>
    )}
  </>;
}
