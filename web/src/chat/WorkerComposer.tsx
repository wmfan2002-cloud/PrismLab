import type { KeyboardEvent } from 'react';
import { ArrowUp, ChevronDown, Gauge, LoaderCircle, Pause, Pencil, Play, Square, X } from 'lucide-react';
import AgentAvatar, { agentBrand } from './AgentAvatar';
import ModelBrandIcon, { resolveModelBrand } from './ModelBrandIcon';
import CommandNotice from './CommandNotice';
import { EffortGlyph } from './EffortGlyph';
import { shortEffortCaption } from './effortHelpers';
import { shortModelName } from './modelPreferences';
import { compactTokens, contextLabel, contextPercent, contextTitle } from './contextUsage';
import type { ContextReading } from './feed/types';
import DraftSyncNotice from '../drafts/DraftSyncNotice';
import { modelDefault } from './runtimeModel';
import type { MessageTiming } from './types';
import type { WorkerQueuedItem } from './useWorkerQueue';

export type WorkerComposerProps = {
  draftScope: string;
  draftKey: string;
  showComposer: boolean;
  canMessage: boolean;
  connected: boolean;
  draftsReady: boolean;
  draft: string;
  onDraftChange: (value: string) => void;
  onFocusChange: (focused: boolean) => void;
  messageTiming?: MessageTiming;
  onMessageTimingChange?: (timing: MessageTiming) => void;
  currentTargetAvailable: boolean;
  onSend: () => void;
  sendBusy: boolean;
  sendLocked: boolean;
  sendConflict: boolean;
  sendCommand: Parameters<typeof CommandNotice>[0]['command'];
  onReview: () => Promise<void>;
  blockedReason: string | null;
  sent: boolean;
  isLiveRunning?: boolean;
  queuedItems?: readonly WorkerQueuedItem[];
  queuePaused?: boolean;
  editingQueuedIndex?: number;
  onCancelEditQueued?: () => void;
  onEditQueued?: (item: WorkerQueuedItem) => void;
  onRemoveQueued?: (id: string) => void;
  onSendQueuedNow?: (item: WorkerQueuedItem) => void;
  onToggleQueuePaused?: () => void;
  canStop?: boolean;
  onStop?: () => void;
  stopDisabled?: boolean;
  stopBusy?: boolean;
  modelLabel?: string | null;
  configuredModel?: string | null;
  canChooseModel?: boolean;
  onChooseModel?: (anchor: HTMLElement | null) => void;
  instanceRuntime?: string;
  reasoningEffort?: string | null;
  contextUsage?: ContextReading | null;
  onReturnToMainChat?: () => void;
  returnDisabled?: boolean;
};

/**
 * Floating studio composer docked at the bottom of an executor thread view, matching the
 * coordinator chat composer:
 * - While the executor is actively running a turn, submitting places the message into a sleek
 *   pending queue tray docked directly above the input card so the user decides per item whether
 *   to send immediately (steer) or wait until the current turn finishes (auto-send).
 * - Inline agent/model selector, effort badge, circular context ring, and unified bottom-right
 *   Running/Stop + Send circular controls.
 */
export default function WorkerComposer({
  draftScope,
  draftKey,
  showComposer,
  canMessage,
  connected,
  draftsReady,
  draft,
  onDraftChange,
  onFocusChange,
  currentTargetAvailable,
  onSend,
  sendBusy,
  sendLocked,
  sendConflict,
  sendCommand,
  onReview,
  blockedReason,
  sent,
  isLiveRunning = false,
  queuedItems = [],
  queuePaused = false,
  editingQueuedIndex,
  onCancelEditQueued,
  onEditQueued,
  onRemoveQueued,
  onSendQueuedNow,
  onToggleQueuePaused,
  canStop = false,
  onStop,
  stopDisabled = false,
  stopBusy = false,
  modelLabel,
  configuredModel,
  canChooseModel = false,
  onChooseModel,
  instanceRuntime,
  reasoningEffort,
  contextUsage,
  onReturnToMainChat,
  returnDisabled = false,
}: WorkerComposerProps) {
  const isEditingQueued = editingQueuedIndex !== undefined;
  const willQueueOnSubmit = !isEditingQueued && isLiveRunning;
  const sendDisabled = isEditingQueued
    ? (!draft.trim() || sendLocked)
    : !connected
      || !canMessage
      || !draftsReady
      || !draft.trim()
      || sendLocked
      || sendConflict;

  const trimmedModel = modelLabel?.trim() || configuredModel?.trim() || null;
  const modelBrand = resolveModelBrand(trimmedModel);
  const showModelBrand = Boolean(modelBrand && modelBrand.asset !== agentBrand(instanceRuntime).asset);
  const fullModelTitle = trimmedModel || modelDefault(instanceRuntime, configuredModel);
  const shortDisplayModel = trimmedModel ? shortModelName(trimmedModel) : modelDefault(instanceRuntime, configuredModel);
  const effortCaption = shortEffortCaption(reasoningEffort);
  const hasContextReading = Boolean(contextUsage && contextUsage.used_tokens !== null);
  const contextPct = contextUsage ? contextPercent(contextUsage) : null;
  const exactContextPct = contextUsage && contextUsage.used_tokens !== null && contextUsage.window_tokens
    ? Math.max(0, Math.min(100, (contextUsage.used_tokens / contextUsage.window_tokens) * 100))
    : null;
  const contextWarnTier: 'mid' | 'high' | undefined = exactContextPct !== null
    ? (exactContextPct >= 90 ? 'high' : exactContextPct >= 75 ? 'mid' : undefined)
    : undefined;
  const hasStopControl = Boolean(canStop && onStop);
  const showSendButton = !(hasStopControl && !draft.trim() && !isEditingQueued);
  const textareaRows = Math.min(6, Math.max(2, draft.split('\n').length));
  const canSendQueuedImmediately = isLiveRunning
    ? (currentTargetAvailable && connected && canMessage && !sendLocked && !sendConflict)
    : (connected && canMessage && !sendLocked && !sendConflict);

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === 'Enter' && (!event.shiftKey || event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      if (!sendDisabled) onSend();
    }
  }

  return (
    <div className="worker-message-dock">
      <DraftSyncNotice scope={draftScope} kinds={['run']} draftKey={draftKey}/>
      {queuedItems.length > 0 && (
        <section className="worker-queue-dock" aria-label="待发送给执行者的消息">
          <header className="worker-queue-header">
            <strong className="worker-queue-title">{queuedItems.length} 条待发送</strong>
            <span className="worker-queue-subtitle" role="status">
              {queuePaused
                ? '已暂停'
                : isLiveRunning
                  ? '本轮结束后自动发送'
                  : '等待发送'}
            </span>
            {onToggleQueuePaused && (
              <button
                type="button"
                className="worker-queue-control"
                disabled={sendLocked || isEditingQueued}
                onClick={onToggleQueuePaused}
              >
                {queuePaused ? (
                  <>
                    <Play size={11} strokeWidth={1.9} aria-hidden="true"/>
                    <span>恢复</span>
                  </>
                ) : (
                  <>
                    <Pause size={11} strokeWidth={1.9} aria-hidden="true"/>
                    <span>暂停</span>
                  </>
                )}
              </button>
            )}
          </header>
          <ol className="worker-queue-list">
            {queuedItems.map((item, index) => {
              const editingThis = editingQueuedIndex === index;
              const sendNowTitle = isLiveRunning
                ? (currentTargetAvailable ? '立即插入当前轮发送' : '当前运行时不支持中途插入，本轮结束后将自动发送')
                : '立即发送给执行者';
              return (
                <li key={item.id} className={`worker-queue-row${editingThis ? ' is-editing' : ''}`}>
                  <span className="worker-queue-pos">{index + 1}</span>
                  <button
                    type="button"
                    className="worker-queue-text"
                    title={item.text}
                    disabled={sendLocked || isEditingQueued || !onEditQueued}
                    onClick={() => onEditQueued?.(item)}
                  >
                    {item.text}
                  </button>
                  <span className="worker-queue-actions">
                    {onSendQueuedNow && (
                      <button
                        type="button"
                        className="worker-queue-send-now"
                        aria-label={`立即发送第 ${index + 1} 条待发送消息`}
                        title={sendNowTitle}
                        disabled={sendLocked || isEditingQueued || !canSendQueuedImmediately}
                        onClick={() => onSendQueuedNow(item)}
                      >
                        <ArrowUp size={12} strokeWidth={2.1} aria-hidden="true"/>
                        <span>立即发送</span>
                      </button>
                    )}
                    {onEditQueued && (
                      <button
                        type="button"
                        className="worker-queue-icon-btn"
                        aria-label={`编辑第 ${index + 1} 条待发送消息`}
                        title="编辑"
                        disabled={sendLocked || isEditingQueued}
                        onClick={() => onEditQueued(item)}
                      >
                        <Pencil size={12} strokeWidth={1.8} aria-hidden="true"/>
                      </button>
                    )}
                    {onRemoveQueued && (
                      <button
                        type="button"
                        className="worker-queue-icon-btn"
                        aria-label={`移除第 ${index + 1} 条待发送消息`}
                        title="移除"
                        disabled={sendLocked || isEditingQueued}
                        onClick={() => onRemoveQueued(item.id)}
                      >
                        <X size={13} strokeWidth={1.9} aria-hidden="true"/>
                      </button>
                    )}
                  </span>
                </li>
              );
            })}
          </ol>
        </section>
      )}
      {showComposer ? (
        <form
          className="worker-message-form"
          onSubmit={event => {
            event.preventDefault();
            onSend();
          }}
        >
          <div
            className="worker-composer-card"
            data-running={canStop ? 'true' : undefined}
            data-locked={!canMessage ? 'true' : undefined}
          >
            {isEditingQueued && (
              <div className="worker-composer-editing" role="status">
                <span>正在编辑第 {editingQueuedIndex + 1} 条待发送消息</span>
                {onCancelEditQueued && (
                  <button type="button" onClick={onCancelEditQueued} disabled={sendLocked}>
                    取消编辑
                  </button>
                )}
              </div>
            )}
            <textarea
              className="worker-composer-textarea"
              rows={textareaRows}
              aria-label={canMessage ? '给执行者补充信息' : '此运行的补充信息草稿'}
              value={draft}
              placeholder={
                isEditingQueued
                  ? '修改待发送消息…（Enter 保存）'
                  : willQueueOnSubmit
                    ? '执行中：输入内容按 Enter 加入待发送区，可再决定立即发送或等待…'
                    : '给此执行者发送补充指令或材料…（Enter 发送）'
              }
              onFocus={() => onFocusChange(true)}
              onBlur={() => onFocusChange(false)}
              onKeyDown={handleKeyDown}
              onChange={event => onDraftChange(event.target.value)}
              disabled={sendLocked}
              maxLength={16000}
            />
            <div className="worker-composer-bar">
              <div className="worker-composer-left">
                {canChooseModel && onChooseModel && (
                  <button
                    type="button"
                    className="worker-composer-model"
                    disabled={!connected || sendLocked}
                    title={`切换此执行者模型（当前：${fullModelTitle}，下次运行/轮次生效）`}
                    aria-label={`切换执行者模型：${shortDisplayModel}`}
                    onClick={event => onChooseModel(event.currentTarget)}
                  >
                    <AgentAvatar runtime={instanceRuntime} className="worker-composer-agent-avatar"/>
                    {showModelBrand && <ModelBrandIcon model={trimmedModel} size={13} fallback="none"/>}
                    <span className="worker-composer-model-label">{shortDisplayModel}</span>
                    <ChevronDown size={12} strokeWidth={1.8} aria-hidden="true"/>
                  </button>
                )}
                {effortCaption && (
                  <span
                    className="worker-composer-effort"
                    title={`思考深度：${reasoningEffort}`}
                  >
                    <EffortGlyph value={reasoningEffort} className="worker-composer-effort-glyph"/>
                    <span>{effortCaption}</span>
                  </span>
                )}
                {hasContextReading && contextUsage && (
                  <span
                    className="worker-composer-context"
                    data-warn={contextWarnTier}
                    title={contextTitle(contextUsage)}
                    aria-label={contextLabel(contextUsage)}
                  >
                    {exactContextPct !== null && contextPct !== null ? (
                      <>
                        <svg className="worker-context-ring-svg" viewBox="0 0 20 20" width={14} height={14} aria-hidden="true">
                          <circle className="worker-context-ring-track" cx={10} cy={10} r={7}/>
                          <circle
                            className="worker-context-ring-fill"
                            cx={10}
                            cy={10}
                            r={7}
                            pathLength={100}
                            strokeDasharray={`${exactContextPct} 100`}
                          />
                        </svg>
                        <span>{contextPct}%</span>
                      </>
                    ) : (
                      <>
                        <Gauge size={12} strokeWidth={1.8} aria-hidden="true"/>
                        <span>{compactTokens(contextUsage.used_tokens!)}</span>
                      </>
                    )}
                  </span>
                )}
              </div>
              <div className="worker-composer-right">
                {hasStopControl && (
                  <button
                    type="button"
                    className="worker-composer-stop"
                    data-running={stopBusy ? undefined : 'true'}
                    aria-label="停止执行"
                    title={stopBusy ? '正在停止' : '停止此运行'}
                    disabled={stopDisabled}
                    aria-busy={stopBusy || undefined}
                    onClick={onStop}
                  >
                    {stopBusy
                      ? <LoaderCircle size={15} strokeWidth={1.85} className="spin" aria-hidden="true"/>
                      : <Square size={11} fill="currentColor" strokeWidth={0} aria-hidden="true"/>}
                  </button>
                )}
                {showSendButton && (
                  <button
                    type="submit"
                    className="worker-composer-send"
                    aria-label="发送补充信息"
                    title={
                      isEditingQueued
                        ? '保存修改（Enter）'
                        : willQueueOnSubmit
                          ? '加入待发送区（Enter）'
                          : '发送补充信息（Enter）'
                    }
                    disabled={sendDisabled}
                    aria-busy={sendBusy || undefined}
                  >
                    {sendBusy
                      ? <LoaderCircle size={15} strokeWidth={1.85} className="spin" aria-hidden="true"/>
                      : <ArrowUp size={16} strokeWidth={1.9} aria-hidden="true"/>}
                  </button>
                )}
              </div>
            </div>
          </div>
        </form>
      ) : blockedReason ? (
        <div className="worker-composer-readonly" role="status">
          <span className="worker-composer-readonly-text">{blockedReason}</span>
          {hasStopControl ? (
            <button
              type="button"
              className="worker-composer-stop"
              data-running={stopBusy ? undefined : 'true'}
              aria-label="停止执行"
              title={stopBusy ? '正在停止' : '停止此运行'}
              disabled={stopDisabled}
              aria-busy={stopBusy || undefined}
              onClick={onStop}
            >
              {stopBusy
                ? <LoaderCircle size={15} strokeWidth={1.85} className="spin" aria-hidden="true"/>
                : <Square size={11} fill="currentColor" strokeWidth={0} aria-hidden="true"/>}
            </button>
          ) : onReturnToMainChat ? (
            <button
              type="button"
              className="worker-composer-return"
              disabled={returnDisabled}
              onClick={onReturnToMainChat}
            >
              回到主对话
            </button>
          ) : null}
        </div>
      ) : null}
      {showComposer && blockedReason && <p className="choice-help worker-composer-status" role="status">{blockedReason}</p>}
      {sent && <p className="choice-help worker-composer-status" role="status">补充信息已保存，投递状态见运行记录。</p>}
      <CommandNotice command={sendCommand} onReview={onReview} connected={connected}/>
    </div>
  );
}
