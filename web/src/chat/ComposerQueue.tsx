import { ArrowUp, Pause, Pencil, Play, X } from 'lucide-react';
import type { QueuedDraft } from './useComposerQueue';

export default function ComposerQueue({
  items,
  hold,
  waitingReason,
  disabled,
  editing,
  canRelease,
  canSteerNow = false,
  canResume,
  waitingForTurn,
  onEdit,
  onRemove,
  onResume,
  onPause,
  onSend,
  onSteerNow,
}: {
  items: QueuedDraft[];
  hold: string | null;
  disabled: boolean;
  editing?: string;
  canRelease: boolean;
  canSteerNow?: boolean;
  canResume: boolean;
  waitingForTurn: boolean;
  waitingReason?: string | null;
  onEdit: (item: QueuedDraft) => void;
  onRemove: (id: string) => void;
  onResume: () => void;
  onPause?: () => void;
  onSend: (item: QueuedDraft) => void;
  onSteerNow?: (item: QueuedDraft) => void;
}) {
  if (!items.length) return null;

  return (
    <section className="composer-queue" aria-label="待发送草稿">
      <header className="composer-queue-header">
        <strong className="composer-queue-title">{items.length} 条待发送</strong>
        <span className="composer-queue-subtitle" role="status">
          {hold
            ?? waitingReason
            ?? (waitingForTurn
              ? (canSteerNow ? '本轮正常结束后自动发送。可点「立即发送」插入当前轮。' : '本轮正常结束后自动发送。')
              : '等待发送')}
        </span>
        {hold
          ? (
            <button
              type="button"
              className="composer-queue-control"
              onClick={onResume}
              disabled={disabled || !!editing || !canResume}
            >
              <Play size={12} strokeWidth={1.75} aria-hidden/>
              {waitingForTurn ? '恢复自动发送' : '继续队列'}
            </button>
          )
          : onPause && (
            <button
              type="button"
              className="composer-queue-control"
              onClick={onPause}
              disabled={disabled || !!editing}
            >
              <Pause size={12} strokeWidth={1.75} aria-hidden/>
              暂停队列
            </button>
          )}
      </header>
      <ol>
        {items.map((item, index) => {
          const refCount = item.references
            ? item.references.evidence.length + item.references.resources.length + (item.references.files?.length ?? 0)
            : 0;
          const canSendImmediately = canRelease || (canSteerNow && !!onSteerNow && !item.request);
          const sendTitle = canRelease
            ? (item.request ? '继续提交' : '立即发送')
            : canSteerNow && !item.request
              ? '立即插入当前轮发送'
              : '当前运行时不支持中途插入，本轮结束后将自动发送';
          return (
            <li key={item.id} className={editing === item.id ? 'editing' : ''}>
              <span className="queue-position">{index + 1}</span>
              <button
                type="button"
                className="queue-text"
                onClick={() => onEdit(item)}
                disabled={disabled || !!editing || !!item.request}
                title={item.text}
              >
                {item.text || (item.references?.files?.length ? '文件引用' : item.references?.resources.length ? item.references.evidence.length ? '资料与资源引用' : '资源使用提议' : '资料引用')}
                {refCount > 0 && <small> · {refCount} 个引用</small>}
                {item.request && <small> · 发送请求已保留</small>}
              </button>
              <span className="queue-actions">
                <button
                  type="button"
                  className="queue-send-now"
                  aria-label={`${item.request ? '继续提交原请求，第' : '发送第'} ${index + 1} 条待发送草稿`}
                  title={sendTitle}
                  onClick={() => {
                    if (canRelease) onSend(item);
                    else if (canSteerNow && onSteerNow && !item.request) onSteerNow(item);
                  }}
                  disabled={disabled || !!editing || !canSendImmediately}
                >
                  <ArrowUp size={12} strokeWidth={2.1} aria-hidden/>
                  <span>{item.request ? '继续提交' : '立即发送'}</span>
                </button>
                <button
                  type="button"
                  aria-label={`编辑第 ${index + 1} 条待发送草稿`}
                  title="编辑"
                  onClick={() => onEdit(item)}
                  disabled={disabled || !!editing || !!item.request}
                >
                  <Pencil size={13} strokeWidth={1.75} aria-hidden/>
                </button>
                <button
                  type="button"
                  aria-label={`移除第 ${index + 1} 条待发送草稿`}
                  title="移除"
                  onClick={() => onRemove(item.id)}
                  disabled={disabled || !!editing || !!item.request}
                >
                  <X size={14} strokeWidth={1.85} aria-hidden/>
                </button>
              </span>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
