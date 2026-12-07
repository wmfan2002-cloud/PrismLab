import { CircleCheck, CircleDashed, LoaderCircle } from 'lucide-react';
import type { PlanStep } from '../../feed/types';

const STEP = {
  pending: { label: '待办', icon: CircleDashed },
  in_progress: { label: '进行中', icon: LoaderCircle },
  completed: { label: '已完成', icon: CircleCheck },
};

/** Display only: a native plan never creates or changes Lab tasks. */
export default function PlanView({ plan, title, truncated = false }: { plan: PlanStep[]; title?: string; truncated?: boolean }) {
  if (!plan.length) return <>
    <p className="activity-note">计划为空</p>
    {truncated && <p className="activity-note">计划步骤过多或格式不受支持，只显示了部分步骤</p>}
  </>;
  return <div className="plan-view">
    {title && <h4>{title}</h4>}
    <ol>{plan.map((step, index) => {
      const meta = STEP[step.status] ?? STEP.pending; const Icon = meta.icon;
      return <li key={index} className={`plan-step ${step.status}`}><Icon size={14} aria-hidden/><span className="plan-step-status">{meta.label}</span><span className="plan-step-text">{step.text}</span></li>;
    })}</ol>
    {truncated && <p className="activity-note">计划步骤过多或格式不受支持，只显示了部分步骤</p>}
  </div>;
}
