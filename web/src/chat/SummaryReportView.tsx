import { CircleAlert, CircleCheck, CircleDot, Clock3 } from 'lucide-react';
import ChatMessage from './ChatMessage';
import type { AgentInstance, ProjectSnapshot, SummaryDecision, SummaryReport, WorkerCard } from './types';

type ResultState = { label: string; tone: 'neutral' | 'green' | 'amber' };
const REPORT_STATE: Record<SummaryReport['status'], ResultState> = {
  awaiting_result: { label: '正在汇总已送达材料', tone: 'neutral' },
  pending: { label: '决定已保存 · 等待恢复', tone: 'amber' },
  applied: { label: '本轮事项已处理', tone: 'green' },
  partial: { label: '部分决定已生效', tone: 'amber' },
  invalid: { label: '回报无效 · 未应用', tone: 'amber' },
  failed: { label: '汇总失败', tone: 'amber' },
  incomplete: { label: '本轮事项尚未落实', tone: 'amber' },
};

function decisionState(decision: SummaryDecision): ResultState {
  switch (decision.state) {
    case 'pending': return { label: '已保存 · 等待处理', tone: 'neutral' };
    case 'superseded': return { label: decision.kind === 'answer' ? '未覆盖先到答复' : '未覆盖已有决定', tone: 'neutral' };
    case 'stale': return { label: '关联已过期 · 未应用', tone: 'amber' };
    case 'rejected': return { label: '未应用 · 需核对', tone: 'amber' };
    case 'unanswered': return { label: decision.kind === 'answer' ? '未答复' : '未作验收判断', tone: 'amber' };
    case 'applied':
      if (decision.kind === 'answer') return { label: '答复已生效', tone: 'green' };
      if (decision.outcome === 'accepted') return { label: '已登记验收通过', tone: 'green' };
      if (decision.outcome === 'needs_evidence') return { label: '已要求补充证据', tone: 'amber' };
      if (decision.outcome === 'rework') return { label: '已退回返工', tone: 'amber' };
      return { label: '验收判断已登记', tone: 'neutral' };
  }
}

export default function SummaryReportView({ report, instances, workers, questions, paused, disabled, onOpenQuestion, onOpenTask }: {
  report: SummaryReport; instances: AgentInstance[]; workers: WorkerCard[];
  questions: ProjectSnapshot['pending_questions']; paused: boolean; disabled: boolean;
  onOpenQuestion: (id: string) => void; onOpenTask: (id: string) => void;
}) {
  const state = REPORT_STATE[report.status];
  const invalid = report.status === 'invalid' || report.status === 'failed';
  const Icon = report.status === 'awaiting_result' || report.status === 'pending' ? Clock3 : state.tone === 'green' ? CircleCheck : CircleAlert;
  const author = instances.find(instance => instance.instance_id === report.coordinator_id)?.label ?? '主控';
  return <ChatMessage anchorKey={`summary:${report.turn_id}`} author={author} role="coordinator" content={invalid ? '' : report.summary} plainText statusLabel="自动汇总">
    <section className="summary-report" data-transcript-anchor={`summary-details:${report.turn_id}`} aria-label="自动汇总处理结果">
      <h3 className={`summary-report-state ${state.tone}`}><Icon size={16}/>{state.label}</h3>
      {report.detail && <p className="summary-report-detail">{report.detail}</p>}
      {report.status === 'pending' && <p className="summary-report-help">{paused ? '项目已暂停。恢复推进后，服务会继续处理已保存的决定。' : '服务会继续处理已保存的决定，无需再次批准。'}</p>}
      {!invalid && report.decisions.length > 0 && <ul className="summary-decisions">{report.decisions.map(decision => {
        const result = decisionState(decision); const ResultIcon = result.tone === 'green' ? CircleCheck : result.tone === 'amber' ? CircleAlert : CircleDot;
        const question = questions.find(item => item.id === decision.question_id);
        const task = workers.find(item => item.task_id === decision.task_id);
        const title = decision.kind === 'answer' ? question?.question ?? '问题记录暂不可用' : task?.current_goal ?? '相关任务';
        return <li key={decision.id}>
          <div className="summary-decision-kind">{decision.kind === 'answer' ? '问题答复' : '任务验收'}{decision.revision !== null && <span>r{decision.revision}</span>}</div>
          <strong className="summary-decision-title">{title}</strong>
          <p className={`summary-decision-state ${result.tone}`}><ResultIcon size={15}/>{result.label}</p>
          {decision.detail && decision.detail !== result.label && decision.detail !== `${result.label}。` && <p className="summary-decision-detail">{decision.detail}</p>}
          <div className="summary-decision-links">
            {decision.kind === 'answer' && question && <button className="text-button" disabled={disabled} onClick={() => onOpenQuestion(question.id)}>查看问题与答复</button>}
            {decision.task_id && <button className="text-button" disabled={disabled} onClick={() => onOpenTask(decision.task_id!)}>查看任务{decision.kind === 'answer' && task ? ` · ${task.current_goal}` : ''}</button>}
          </div>
        </li>;
      })}</ul>}
    </section>
  </ChatMessage>;
}
