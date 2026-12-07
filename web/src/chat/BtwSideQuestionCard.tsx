import { useEffect, useId, useRef, useState } from 'react';
import { ArrowUp, MessageCircle, X } from 'lucide-react';
import type { SideQuestionExchangeView } from './types';

/**
 * One `/btw` exchange. The question and answer live only in this side list: they never enter the main
 * conversation transcript, never dispatch a task and never reach a tool.
 */
export type BtwExchange = {
  id: string;
  question: string;
  answer: string | null;
  status: 'asking' | 'answered' | 'error';
  error?: string | null;
  askedAtMs: number | null;
};

export type BtwSideQuestionCardProps = {
  open: boolean;
  supported?: boolean;
  coordinatorBusy?: boolean;
  exchanges: readonly BtwExchange[];
  onAsk: (question: string) => void | Promise<void>;
  onClear?: () => void;
  onClose: () => void;
  disabled?: boolean;
  disabledReason?: string | null;
};

/**
 * Maps snapshot `side_questions` records (snake_case) to `BtwExchange` items while preserving order.
 */
export function sideQuestionsToBtwExchanges(
  items?: readonly SideQuestionExchangeView[] | null,
): BtwExchange[] {
  if (!items || items.length === 0) return [];
  return items.map(item => ({
    id: item.id,
    question: item.question,
    answer: item.answer,
    status: item.status,
    error: item.error,
    askedAtMs: item.asked_at_ms,
  }));
}

/**
 * Matches a bare `/btw` command (case-insensitive, surrounding whitespace allowed) with no question text.
 */
export function isBareBtwCommand(input: string): boolean {
  return /^\s*\/btw\s*$/i.test(input);
}

/**
 * Reads `/btw <question>` at the start of the input. The command word is case-insensitive and leading whitespace
 * is allowed; the question is trimmed. Plain text, a bare `/btw` and `/btwfoo` all return null.
 */
export function parseBtwCommand(input: string): string | null {
  const match = /^\s*\/btw(?:\s+([\s\S]*))?$/i.exec(input);
  if (!match) return null;
  const question = (match[1] ?? '').trim();
  return question.length > 0 ? question : null;
}

function formatAskedAt(value: number | null): string {
  if (value === null || !Number.isFinite(value)) return '';
  return new Date(value).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });
}

/**
 * Read-only side question surfaced as a floating glass-hairline drawer above the composer (OMP Studio `/btw`
 * mechanism, PrismLab studio language). Asking here does not interrupt an active coordinator turn and does not
 * write to the main conversation transcript.
 */
export default function BtwSideQuestionCard({
  open,
  supported = true,
  coordinatorBusy = false,
  exchanges,
  onAsk,
  onClear,
  onClose,
  disabled = false,
  disabledReason = null,
}: BtwSideQuestionCardProps) {
  const hintId = useId();
  const [draft, setDraft] = useState('');
  const [pending, setPending] = useState(false);
  const composing = useRef(false);
  const mountedRef = useRef(true);
  const listRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!open) return;
    function handleEscape(event: KeyboardEvent) {
      if (event.key !== 'Escape') return;
      if (event.defaultPrevented) return;
      if (event.isComposing || composing.current || event.keyCode === 229) return;
      // An open modal owns Escape; closing the side card underneath it would be a second, unwanted dismissal.
      if (document.querySelector('[role="dialog"][aria-modal="true"]:not([hidden]):not([inert]), dialog[open]')) return;
      event.preventDefault();
      onClose();
    }
    window.addEventListener('keydown', handleEscape);
    return () => window.removeEventListener('keydown', handleEscape);
  }, [open, onClose]);

  useEffect(() => {
    if (!open || exchanges.length === 0) return;
    const node = listRef.current;
    if (node) {
      node.scrollTop = node.scrollHeight;
    }
  }, [open, exchanges.length]);

  if (!open || !supported) return null;

  async function submit() {
    const submittedDraft = draft;
    const question = submittedDraft.trim();
    if (question.length === 0 || disabled || pending) return;
    setDraft('');
    setPending(true);
    try {
      await onAsk(question);
    } catch {
      // The exchange list carries the failure; give the draft back unless the user already started a new one.
      if (mountedRef.current) {
        setDraft(current => (current.trim().length === 0 ? submittedDraft : current));
      }
    } finally {
      if (mountedRef.current) {
        setPending(false);
      }
    }
  }

  const normalizedDisabledReason = disabledReason?.trim() || null;
  const canSend = !disabled && !pending && draft.trim().length > 0;

  return (
    <section
      className="btw-side-question"
      role="region"
      aria-label="旁路提问"
      data-busy={coordinatorBusy ? 'true' : undefined}
    >
      <header className="btw-side-question-head">
        <div className="btw-side-question-heading">
          <div className="btw-side-question-title-row">
            <span className="btw-side-question-emblem" aria-hidden="true">
              <MessageCircle size={14} />
            </span>
            <h3 className="btw-side-question-title">旁路提问 (/btw)</h3>
            {exchanges.length > 0 && (
              <span className="btw-side-question-exchange-count">{exchanges.length}</span>
            )}
          </div>
          <p className="btw-side-question-badge">只读 · 不调用工具 · 不写入主对话</p>
        </div>
        <div className="btw-side-question-actions">
          {onClear && exchanges.length > 0 ? (
            <button
              type="button"
              className="btw-side-question-action"
              onClick={onClear}
              disabled={pending}
            >
              清空
            </button>
          ) : null}
          <button
            type="button"
            className="btw-side-question-action btw-side-question-action--icon"
            aria-label="关闭旁路提问"
            title="关闭旁路提问 (Esc)"
            onClick={onClose}
          >
            <X size={14} strokeWidth={1.75} aria-hidden />
          </button>
        </div>
      </header>

      <div className="btw-side-question-body">
        {coordinatorBusy ? (
          <p className="btw-side-question-note" role="status">
            主控仍在后台推进，旁路提问不会打断当前轮次
          </p>
        ) : null}

        <div ref={listRef} className="btw-side-question-list">
          {exchanges.length === 0 ? (
            <p className="btw-side-question-empty">
              还没有旁路提问。回答只显示在这里，不进入主对话记录，也不会触发工具或任务。
            </p>
          ) : (
            <ol className="btw-side-question-exchanges">
              {exchanges.map(exchange => {
                const askedAtText = formatAskedAt(exchange.askedAtMs);
                return (
                  <li key={exchange.id} className="btw-side-question-exchange" data-status={exchange.status}>
                    <p className="btw-side-question-question">
                      {askedAtText ? <span className="btw-side-question-time">{askedAtText}</span> : null}
                      <span className="btw-side-question-question-text">{exchange.question}</span>
                    </p>
                    {exchange.status === 'answered' ? (
                      <p className="btw-side-question-answer">{exchange.answer?.trim() || '（未返回正文）'}</p>
                    ) : exchange.status === 'error' ? (
                      <p className="btw-side-question-error">
                        {exchange.error && exchange.error.trim().length > 0
                          ? exchange.error
                          : '本次旁路提问没有拿到回答。'}
                      </p>
                    ) : (
                      <p className="btw-side-question-pending">等待回答…</p>
                    )}
                  </li>
                );
              })}
            </ol>
          )}
        </div>

        <form
          className="btw-side-question-composer"
          data-disabled={disabled ? 'true' : undefined}
          onSubmit={event => {
            event.preventDefault();
            void submit();
          }}
        >
          <textarea
            className="btw-side-question-input"
            value={draft}
            rows={2}
            disabled={disabled}
            aria-describedby={disabled ? hintId : undefined}
            placeholder="问一个旁路问题，Enter 发送，Shift+Enter 换行"
            aria-label="旁路提问内容"
            onChange={event => setDraft(event.target.value)}
            onCompositionStart={() => {
              composing.current = true;
            }}
            onCompositionEnd={() => {
              composing.current = false;
            }}
            onKeyDown={event => {
              if (event.key !== 'Enter' || event.shiftKey) return;
              if (event.nativeEvent.isComposing || composing.current || event.keyCode === 229) return;
              event.preventDefault();
              void submit();
            }}
          />
          <div className="btw-side-question-composer-foot">
            <span
              id={hintId}
              className="btw-side-question-hint"
              data-disabled={disabled ? 'true' : undefined}
            >
              {disabled ? (normalizedDisabledReason ?? '当前不可提问') : 'Enter 发送 · Shift+Enter 换行 · Esc 关闭'}
            </span>
            <button type="submit" className="btw-side-question-send" disabled={!canSend}>
              <ArrowUp size={12} aria-hidden="true" />
              <span>{pending ? '发送中…' : '发送'}</span>
            </button>
          </div>
        </form>
      </div>
    </section>
  );
}
