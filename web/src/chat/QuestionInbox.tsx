import { MessageCircleQuestion, PencilLine } from 'lucide-react';
import { waitsForCoordinator } from '../progress/presentation';
import { instanceName } from './labels';
import type { AgentInstance, ProjectSnapshot } from './types';

export default function QuestionInbox({ project, disabled, activeId, onOpen, instances = [], draftIds = [] }: { project: ProjectSnapshot; disabled: boolean; activeId?: string; onOpen: (id: string) => void; instances?: AgentInstance[]; draftIds?: string[] }) {
  const questions = project.pending_questions.filter(question => question.answer === null && !question.closed_reason);
  const remaining = questions.filter(question => question.id !== activeId);
  // A question the coordinator will answer is shown on its task and run card, with the option to answer for it.
  const required = remaining.filter(question => !waitsForCoordinator(project, question));
  const retained = project.question_history.filter(question => draftIds.includes(question.id) && question.id !== activeId && !questions.some(item => item.id === question.id));
  function group(items: typeof remaining, kind: 'required' | 'draft') {
    if (!items.length) return null;
    const saved = kind === 'draft';
    const title = saved ? '已保留的答复草稿' : '需要你的答复';
    const Icon = saved ? PencilLine : MessageCircleQuestion;
    const row = (question: typeof remaining[number]) => {
      const record = project.question_history.find(item => item.id === question.id);
      const label = instanceName(instances, record?.instance_id ?? (!question.task_id ? project.coordinator?.instance_id : null), question.task_id ? '执行者' : '主控');
      const action = saved ? '查看草稿' : draftIds.includes(question.id) ? '继续回答' : '回答';
      return <button type="button" key={question.id} data-question-id={question.id} aria-label={`${action}：${label}的问题`} onClick={() => onOpen(question.id)} disabled={disabled}><span title={label}>{label}</span><strong>{question.question}</strong><small>{action}</small></button>;
    };
    return <section className={`composer-question-inbox ${kind}`} aria-label={title}><header><Icon size={16}/><strong>{title}</strong><span>{items.length} 个</span></header>
      {items.slice(0, 3).map(row)}
      {items.length > 3 && <details><summary>更多问题 · {items.length - 3}</summary>{items.slice(3).map(row)}</details>}
    </section>;
  }
  return <>{group(required, 'required')}{group(retained, 'draft')}</>;
}
