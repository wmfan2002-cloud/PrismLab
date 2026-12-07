import type { Message, QuestionRecord } from './types';

export type QuestionMessage = { kind: 'answer' | 'sync'; question: QuestionRecord; answer: QuestionRecord['answers'][number] };

/** Joins the answer command and its coordinator copy, not a prefix in human prose. Older unaudited answers stay raw. */
export function questionMessageIndex(questions: readonly QuestionRecord[]) {
  const index = new Map<string, QuestionMessage>();
  for (const question of questions) for (const answer of question.answers) {
    index.set(answer.command_id, { kind: 'answer', question, answer });
    if (answer.effective && answer.answered_by === 'user' && question.task_id) {
      index.set(`${answer.command_id}-coordinator`, { kind: 'sync', question, answer });
    }
  }
  return index;
}

/** The command identity alone is insufficient: retain author, recipient and exact Task/Run boundaries. */
export function questionMessage(message: Message, index: ReadonlyMap<string, QuestionMessage>): QuestionMessage | undefined {
  const source = index.get(message.id);
  if (!source || message.task_id !== source.question.task_id || message.run_id !== source.question.run_id) return;
  const { kind, question, answer } = source;
  const coordinator = answer.answered_by.startsWith('coordinator:') ? answer.answered_by.slice('coordinator:'.length) : null;
  if (message.author !== (coordinator ? 'coordinator' : 'user') || message.instance_id !== coordinator
    || (!coordinator && answer.answered_by !== 'user') || message.kind !== (answer.effective ? 'text' : 'status')) return;
  if (kind === 'sync') return message.target_run == null && message.recipient && message.delivery_applicable ? source : undefined;
  const targetRun = question.native ? null : question.run_id;
  if (message.target_run !== undefined && message.target_run !== targetRun) return;
  const receiver = answer.effective && !question.native ? question.instance_id : null;
  return message.recipient === receiver && message.delivery_applicable === (receiver !== null) ? source : undefined;
}
