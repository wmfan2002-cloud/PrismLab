import { HelpCircle, ShieldAlert } from 'lucide-react';
import { projectQuestions } from '../progress/presentation';
import type { FeedState } from './feed/feedStore';
import type { ProjectSnapshot } from './types';

/** Only records tied to this exact Run can open an action here; task-only approval metadata is insufficient. */
export function workerRunAttention(project: ProjectSnapshot, feed: FeedState, taskId: string, runId: string) {
  const { unanswered, delivery } = projectQuestions(project);
  const belongs = (id: string) => project.question_history.some(item => item.id === id && item.task_id === taskId && item.run_id === runId)
    || Object.values(feed.messages).some(item => item.id === id && item.task_id === taskId && item.run_id === runId && item.kind === 'question');
  const questions = [...unanswered, ...delivery].filter(item => belongs(item.id));
  const ids = new Set(Object.values(feed.activities).filter(item => item.task_id === taskId && item.run_id === runId && item.status === 'awaiting_approval').map(item => item.approval_id));
  const approvals = project.pending_approvals.filter(item => ids.has(item.id));
  return { questions, approvals };
}

export default function WorkerRunAttention({ project, feed, taskId, runId, disabled, onQuestion, onApproval }: {
  project: ProjectSnapshot; feed: FeedState; taskId: string; runId: string; disabled: boolean;
  onQuestion?: (id: string) => void; onApproval?: (id: string) => void;
}) {
  const { questions, approvals } = workerRunAttention(project, feed, taskId, runId);
  if (!questions.length && !approvals.length) return null;
  return <section className="worker-run-attention" aria-label="此运行待处理事项">
    {questions.map(item => <div key={item.id}><HelpCircle size={16} aria-hidden/><span><strong>{item.answer === null ? '待回答' : '答复投递待处理'}</strong><span>{item.question}</span></span>{onQuestion && <button type="button" className="button small secondary" disabled={disabled} onClick={() => onQuestion(item.id)}>{item.answer === null ? '代答' : '查看答复'}</button>}</div>)}
    {approvals.map(item => <div key={item.id}><ShieldAlert size={16} aria-hidden/><span><strong>{item.recorded_decision === 'deny' ? '拒绝通知待重试' : '待批准'}</strong><span>{item.summary}</span></span>{onApproval && <button type="button" className="button small secondary" disabled={disabled} onClick={() => onApproval(item.id)}>查看并决定</button>}</div>)}
  </section>;
}
