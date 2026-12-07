import { ChevronRight, type LucideIcon } from 'lucide-react';
import type { ReactNode } from 'react';
import AgentAvatar from './AgentAvatar';

/**
 * One collaboration event as a single line of the conversation: an icon for its kind, the assistant it concerns, and
 * the goal, result or question. The line itself does the main thing (`onMain`: open the task, or unfold `detail`);
 * `secondary` is the other one and shows on hover unless `always`. `notes` carry only what is not the normal case.
 */
export default function TaskLine({ icon: Icon, label, runtime, name, text, wrap = false, notes, anchorKey, onMain, expanded, chevron = false, secondary, detail, tone }: {
  icon: LucideIcon; label: string; runtime?: string; name: string; text: string; wrap?: boolean; notes?: ReactNode; anchorKey?: string;
  onMain: () => void; expanded?: boolean; chevron?: boolean;
  secondary?: { label: string; onClick: () => void; expanded?: boolean; always?: boolean };
  detail?: ReactNode; tone?: 'attention';
}) {
  return <article className={`task-line${wrap ? ' wrap' : ''}${tone ? ` ${tone}` : ''}`} data-transcript-anchor={anchorKey} aria-label={label}>
    <div className="task-line-row">
      <button type="button" className="task-line-main" aria-expanded={expanded} aria-label={label} onClick={onMain}>
        <Icon size={14} className="task-line-icon" aria-hidden/><AgentAvatar runtime={runtime} className="task-line-avatar"/>
        <span className="task-line-actor">{name}</span><span className="task-line-text" title={wrap ? undefined : text}>{text}</span>{notes}
        {chevron && <ChevronRight size={14} className="task-line-chevron" aria-hidden/>}
      </button>
      {secondary && <button type="button" className={`task-line-more${secondary.always ? ' always' : ''}`} aria-expanded={secondary.expanded} onClick={secondary.onClick}>{secondary.label}</button>}
    </div>
    {detail && <div className="task-line-detail">{detail}</div>}
  </article>;
}
