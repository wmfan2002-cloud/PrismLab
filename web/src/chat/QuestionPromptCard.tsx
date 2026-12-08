import { Check, CircleHelp, Clock, MessageSquareText } from 'lucide-react';
import { Button, StatusChip } from '../ui';
import AgentAvatar from './AgentAvatar';
import MessageRecord from './MessageRecord';
import { nativeQuestionStatus } from './nativeQuestion';
import { readableQuestionAnswer } from './nativeQuestionForm';
import type { AgentInstance, Message, ProjectSnapshot, QuestionOption, QuestionRecord } from './types';

export type QuestionPromptPayload = {
  questionId: string;
  question: string;
  options: QuestionOption[];
  allowCustom: boolean;
  dependentWork: string | null;
  hasStructuredFields: boolean;
};

const ALLOWED_KEYS = new Set([
  'question_id',
  'question',
  'options',
  'allow_custom',
  'dependent_work',
  'input',
  'answer_format',
]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function parseOption(value: unknown): QuestionOption | null {
  if (!isRecord(value)) return null;
  for (const key of Object.keys(value)) {
    if (key !== 'label' && key !== 'description') return null;
  }
  if (typeof value.label !== 'string' || !value.label.trim()) return null;
  if (value.description !== undefined && value.description !== null && typeof value.description !== 'string') return null;
  return {
    label: value.label,
    description: typeof value.description === 'string' && value.description.trim() ? value.description : undefined,
  };
}

function nativeOptionsFromInput(input: unknown): QuestionOption[] {
  if (!isRecord(input) || typeof input.kind !== 'string') return [];
  if (input.kind === 'select' && Array.isArray(input.options)) {
    return input.options
      .filter((item): item is string => typeof item === 'string' && item.trim().length > 0)
      .map(label => ({ label }));
  }
  if (input.kind === 'confirm') {
    return [{ label: '确认' }, { label: '取消' }];
  }
  return [];
}

/**
 * Strictly validates a persisted Lab/native question JSON envelope (`MessageKind::Question`)
 * whose `question_id` matches `message.id`. Unrecognized/future JSON shapes return `null` so
 * unknown payloads remain untouched.
 */
export function questionPromptMessage(message: Message): QuestionPromptPayload | null {
  if (message.kind !== 'question' || (message.author !== 'coordinator' && message.author !== 'executor')) {
    return null;
  }
  try {
    const parsed: unknown = JSON.parse(message.text);
    if (!isRecord(parsed)) return null;
    for (const key of Object.keys(parsed)) {
      if (!ALLOWED_KEYS.has(key)) return null;
    }
    if (parsed.question_id !== message.id || typeof parsed.question !== 'string' || !parsed.question.trim()) {
      return null;
    }
    let options: QuestionOption[] = [];
    if (parsed.options !== undefined) {
      if (!Array.isArray(parsed.options)) return null;
      const valid: QuestionOption[] = [];
      for (const item of parsed.options) {
        const option = parseOption(item);
        if (!option) return null;
        valid.push(option);
      }
      options = valid;
    } else if (parsed.input !== undefined) {
      options = nativeOptionsFromInput(parsed.input);
    }
    if (parsed.allow_custom !== undefined && typeof parsed.allow_custom !== 'boolean') return null;
    if (parsed.dependent_work !== undefined && parsed.dependent_work !== null && typeof parsed.dependent_work !== 'string') {
      return null;
    }
    const dependentWork = typeof parsed.dependent_work === 'string' && parsed.dependent_work.trim()
      ? parsed.dependent_work.trim()
      : null;
    const allowCustom = parsed.allow_custom ?? true;
    const hasStructuredFields = options.length > 0
      || dependentWork !== null
      || parsed.allow_custom !== undefined
      || parsed.options !== undefined
      || parsed.input !== undefined;
    return {
      questionId: parsed.question_id,
      question: parsed.question,
      options,
      allowCustom,
      dependentWork,
      hasStructuredFields,
    };
  } catch {
    return null;
  }
}

export type QuestionPromptState = ProjectSnapshot['pending_questions'][number] | QuestionRecord;

export type QuestionPromptCardProps = {
  message: Message;
  prompt: QuestionPromptPayload;
  instances: AgentInstance[];
  questionRecord?: QuestionPromptState;
  taskLabel?: string;
  onOpenQuestion?: (id: string) => void;
  onOpenTask?: () => void;
};

/**
 * Renders a structured Agent ask-user question in the chat transcript as an inset card with
 * readable option rows, live answered/open status, and direct answer navigation.
 */
export default function QuestionPromptCard({
  message,
  prompt,
  instances,
  questionRecord,
  taskLabel,
  onOpenQuestion,
  onOpenTask,
}: QuestionPromptCardProps) {
  const instance = instances.find(item => item.instance_id === message.instance_id);
  const author = instance?.label ?? (message.author === 'coordinator' ? '主控' : '执行者');
  const options = questionRecord?.options?.length ? questionRecord.options : prompt.options;
  const allowCustom = questionRecord?.allow_custom ?? prompt.allowCustom;
  const dependentWork = (questionRecord && 'dependent_work' in questionRecord ? questionRecord.dependent_work : null)
    ?? prompt.dependentWork;
  const questionText = questionRecord?.question || prompt.question;
  const answerRaw = questionRecord?.answer ?? null;
  const closedReason = questionRecord?.closed_reason ?? null;
  const native = questionRecord?.native ?? null;
  const isOpen = questionRecord ? (answerRaw === null && !closedReason) : false;
  const isAnswered = answerRaw !== null;
  const isCancelled = Boolean(native?.cancelled && isAnswered);
  const stateKey: 'open' | 'answered' | 'closed' = isOpen
    ? 'open'
    : isAnswered && !isCancelled
      ? 'answered'
      : 'closed';
  const readableAnswer = isAnswered && !isCancelled
    ? readableQuestionAnswer(answerRaw, native?.input)
    : '';
  const matchedOptionLabel = readableAnswer
    ? options.find(option => option.label.trim() === readableAnswer.trim())?.label
    : undefined;
  const nativeStatus = questionRecord ? nativeQuestionStatus(questionRecord) : undefined;
  const canOpenAction = Boolean(onOpenQuestion && questionRecord && (isOpen || native));
  const actionLabel = isOpen
    ? (questionRecord?.task_id ? '代答这个问题' : '回答这个问题')
    : '查看答复状态';
  const showCardStatus = Boolean(questionRecord);

  return (
    <article
      className="chat-message question-prompt-entry"
      data-transcript-anchor={`message:${message.id}`}
      aria-label={`${author}的提问`}
    >
      <AgentAvatar runtime={instance?.runtime} className="message-avatar" />
      <div className="message-main">
        <div className="question-prompt-card" data-state={stateKey}>
          <header className="question-prompt-header">
            <div className="question-prompt-lead">
              <strong>{author}</strong>
              <span className="question-prompt-role">向你提问</span>
            </div>
            {showCardStatus && (
              isOpen ? (
                <StatusChip tone="amber" dot>等待回答</StatusChip>
              ) : isCancelled ? (
                <StatusChip tone="muted">已跳过</StatusChip>
              ) : isAnswered ? (
                <StatusChip tone="green" dot>已回答</StatusChip>
              ) : (
                <StatusChip tone="muted">已关闭</StatusChip>
              )
            )}
          </header>

          <div className="question-prompt-body">
            <CircleHelp size={16} className="question-prompt-icon" aria-hidden />
            <p className="question-prompt-text">{questionText}</p>
          </div>

          {dependentWork && (
            <div className="question-prompt-dependent">
              <Clock size={13} aria-hidden />
              <span>等待中：{dependentWork}</span>
            </div>
          )}

          {options.length > 0 && (
            <ol className="question-prompt-options" aria-label="可选项">
              {options.map((option, index) => {
                const selected = matchedOptionLabel === option.label;
                return (
                  <li
                    key={`${option.label}-${index}`}
                    className="question-prompt-option"
                    data-selected={selected ? 'true' : undefined}
                  >
                    <span className="question-prompt-option-index" aria-hidden>
                      {selected ? <Check size={12} strokeWidth={2.4} /> : index + 1}
                    </span>
                    <div className="question-prompt-option-copy">
                      <div className="question-prompt-option-head">
                        <span className="question-prompt-option-label">{option.label}</span>
                        {selected && <span className="question-prompt-option-picked">已选</span>}
                      </div>
                      {option.description && (
                        <p className="question-prompt-option-desc">{option.description}</p>
                      )}
                    </div>
                  </li>
                );
              })}
            </ol>
          )}

          {isAnswered && (
            <div className="question-prompt-answer" data-cancelled={isCancelled ? 'true' : undefined}>
              <MessageSquareText size={14} aria-hidden />
              <div className="question-prompt-answer-copy">
                <span className="question-prompt-answer-label">
                  {isCancelled ? '处理结果' : '已答复'}
                </span>
                <p>{isCancelled ? '已选择不回答并继续。' : (readableAnswer || '（空答复）')}</p>
              </div>
            </div>
          )}

          {!isAnswered && closedReason && (
            <p className="question-prompt-closed">{closedReason}</p>
          )}

          {nativeStatus && (
            <p className="choice-help question-prompt-native-status" role="status">{nativeStatus}</p>
          )}

          <footer className="question-prompt-footer">
            <div className="question-prompt-footer-meta">
              {isOpen && allowCustom && options.length > 0 && (
                <span className="question-prompt-hint">支持自定义回复</span>
              )}
              {onOpenTask && (
                <button
                  type="button"
                  className="text-button"
                  title={taskLabel}
                  aria-label={taskLabel ? `查看任务 · ${taskLabel}` : '查看相关任务'}
                  onClick={onOpenTask}
                >
                  查看任务
                </button>
              )}
              <MessageRecord message={message} questionId={prompt.questionId} />
            </div>
            {canOpenAction && (
              <Button
                size="sm"
                variant={isOpen ? 'primary' : 'secondary'}
                onClick={() => onOpenQuestion!(questionRecord!.id)}
              >
                {actionLabel}
              </Button>
            )}
          </footer>
        </div>
      </div>
    </article>
  );
}
