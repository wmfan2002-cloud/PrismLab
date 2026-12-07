import type { ReactNode } from 'react';
import { Check, FileText, FileCheck2 } from 'lucide-react';
import type { TaskDetail, TaskReview } from './api';
import type { AgentInstance } from './chat/types';
import { instanceName } from './chat/labels';
import { runName } from './chat/taskPresentation';
import TechnicalDetails from './chat/TechnicalDetails';
import { Notice, RequirementView, StatusChip, Tag } from './ui';

const OUTCOME = { accepted: '验收通过', needs_evidence: '需要补充证据', rework: '退回返工' } as const;
const VERDICT = { satisfied: '已满足', not_satisfied: '未满足', uncertain: '尚不确定' } as const;
const EVIDENCE = { executor_report: '执行者报告', lab_observation: 'Lab 观察', user_confirmation: '用户核实' } as const;

/** Submission identity, not the latest adopted revision, binds the report to its saved review decisions. */
export default function SubmissionHistory({ task, runId, instances = [], reviewAction }: {
  task: TaskDetail; runId?: string | null; instances?: AgentInstance[]; reviewAction?: ReactNode;
}) {
  const submissions = runId ? task.submissions.filter(item => item.run_id === runId) : task.submissions;
  const unbound = runId ? [] : task.reviews?.filter(review => !task.submissions.some(item => item.id === review.submission_id)) ?? [];
  return <section className="submission-history" aria-label="正式提交与验收">
    <header className="submission-history-heading"><div><h3><FileCheck2 size={16} aria-hidden/>正式提交与验收</h3><span>{submissions.length} 份提交{runId ? ' · 此运行' : ' · 全部运行'}</span></div>{reviewAction}</header>
    {!submissions.length && <p className="submission-empty">{runId ? '此运行尚无已保存的正式提交。' : '此任务尚无已保存的正式提交。'}</p>}
    {[...submissions].reverse().map(submission => {
      const number = task.submissions.findIndex(item => item.id === submission.id) + 1;
      const revision = task.revisions.find(item => item.number === submission.revision);
      const reviews = task.reviews?.filter(review => review.submission_id === submission.id) ?? [];
      const accepted = reviews.some(review => review.id === task.current_acceptance_id);
      const candidate = task.current_review_candidate_id === submission.id && !accepted;
      return <article className={`submission-record${candidate || accepted ? ' current' : ''}`} key={submission.id} aria-label={`提交 ${number} · r${submission.revision}`}>
        <header className="submission-record-heading"><strong>提交 {number}</strong><Tag>r{submission.revision}</Tag>{submission.outcome === 'blocked' && <StatusChip dot tone="amber">报告受阻</StatusChip>}{submission.outcome === 'no_change' && <Tag>无需改动</Tag>}{accepted ? <StatusChip dot tone="green">当前验收依据</StatusChip> : candidate ? <StatusChip dot tone="blue">当前待验收</StatusChip> : null}</header>
        {!runId && <p className="submission-run-name">{runName(task.runs, submission.run_id, instances)}</p>}
        <p className="submission-summary">{submission.summary}</p>
        <dl className="submission-evidence"><div><dt><FileText size={12} aria-hidden/>产物引用</dt><dd>{submission.artifacts.length ? <ul>{submission.artifacts.map((item, index) => <li key={index}><code>{item}</code></li>)}</ul> : <span className="submission-evidence-empty">未列出产物</span>}</dd></div><div><dt><Check size={12} aria-hidden/>实际检查</dt><dd>{submission.checks.length ? <ul>{submission.checks.map((item, index) => <li key={index}>{item}</li>)}</ul> : <span className="submission-evidence-empty">未报告检查</span>}</dd></div></dl>
        {!!submission.remaining_work.length && <div className="submission-remaining"><strong>报告的未完成项</strong><ul>{submission.remaining_work.map((item, index) => <li key={index}>{item}</li>)}</ul></div>}
        <details className="technical-details submission-requirements"><summary>提交时要求 · r{submission.revision}</summary>{revision ? <RequirementView value={revision.requirements}/> : <Notice tone="warning" compact>该提交对应的要求尚未载入，不能用当前要求替代。</Notice>}</details>
        {reviews.length ? <div className="submission-reviews" aria-label={`提交 ${number} 的验收记录`}>{[...reviews].reverse().map(review => <ReviewRecord key={review.id} review={review} task={task} instances={instances}/>)}</div> : <p className="submission-review-empty">{task.reviews === undefined ? '未提供验收记录。' : '尚无验收记录。'}</p>}
        <TechnicalDetails values={{ '提交 ID': submission.id, '运行 ID': submission.run_id }}/>
      </article>;
    })}
    {!!unbound.length && <section className="submission-unbound"><h4>待核对来源的验收记录</h4><p>对应提交尚未载入。</p>{unbound.map(review => <ReviewRecord key={review.id} review={review} task={task} instances={instances}/>)}</section>}
  </section>;
}

function ReviewRecord({ review, task, instances }: { review: TaskReview; task: TaskDetail; instances: AgentInstance[] }) {
  const revision = task.revisions.find(item => item.number === review.revision);
  return <article className="submission-review"><div className="submission-review-heading"><h4>r{review.revision} · {OUTCOME[review.outcome]}</h4><span>{review.actor.kind === 'user' ? '用户验收' : `主控验收${review.actor.instance_id ? ` · ${instanceName(instances, review.actor.instance_id)}` : ''}`}</span>{review.outcome === 'accepted' && review.id !== task.current_acceptance_id && <Tag>历史结论</Tag>}</div><p>{review.rationale}</p>
    {!!review.assessments.length && <details className="technical-details submission-review-details"><summary>逐项验收依据 · {review.assessments.length} 条</summary><ol>{review.assessments.map(item => <li key={item.criterion_index}><strong>{revision?.requirements.acceptance_criteria[item.criterion_index] ?? `标准 ${item.criterion_index + 1}（原文未载入）`}：{VERDICT[item.verdict]}</strong><ul>{item.evidence.map((evidence, index) => <li key={index}>{EVIDENCE[evidence.source]}：{evidence.detail}</li>)}</ul></li>)}</ol></details>}
    <TechnicalDetails values={{ '提交 ID': review.submission_id, '验收 ID': review.id }}/>
  </article>;
}
