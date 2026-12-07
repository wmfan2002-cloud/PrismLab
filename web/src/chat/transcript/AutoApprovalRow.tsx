import { useId } from 'react';
import { ChevronRight, ShieldCheck } from 'lucide-react';
import type { FeedMessage } from '../feed/types';
import { useDisclosure } from './context';

/** The fixed opening of the Lab record for a native approval request that Automatic mode approved once. */
const OPENING = '自动模式自动批准';

/** Whether the message is such a record: kept in full by the Lab, but routine reading for the user. */
export function isAutoApproval(message: FeedMessage) {
  return message.author === 'lab' && message.kind === 'status' && message.text.startsWith(OPENING);
}

/** What was approved: the record without its fixed first line. */
function request(message: FeedMessage) {
  const cut = message.text.indexOf('\n');
  return cut < 0 ? '' : message.text.slice(cut + 1).trim();
}

/** One line for the automatic approvals of a stretch of work; the requests themselves open on demand. */
export default function AutoApprovalRow({ messages }: { messages: FeedMessage[] }) {
  const [open, toggle] = useDisclosure(`auto-approval:${messages[0].id}`); const panel = useId();
  return <div className="activity-row auto-approvals tone-success" data-transcript-anchor={`message:${messages[0].id}`}>
    <button type="button" className="activity-trigger" aria-expanded={open} aria-controls={open ? panel : undefined} onClick={toggle}>
      <ShieldCheck className="activity-icon" size={14} aria-hidden/>
      <span className="activity-verb">自动批准</span>
      <span className="activity-object">{messages.length} 次原生审批请求</span>
      <span className="activity-meta">自动模式 · 未询问</span>
      <ChevronRight className="activity-chevron" size={14} aria-hidden/>
    </button>
    {open && <div className="activity-panel" id={panel}>
      <p className="activity-status-help">Lab 逐次批准并记录这些原生请求，不建立持续允许规则；要逐项确认请改用精细模式。</p>
      <ol className="auto-approval-list">{messages.map(message => <li key={message.id}>{request(message) || '未记录详情'}</li>)}</ol>
    </div>}
  </div>;
}
