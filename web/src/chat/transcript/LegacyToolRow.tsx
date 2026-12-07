import { useId } from 'react';
import { ChevronRight, Terminal } from 'lucide-react';
import type { Message } from '../types';
import { useDisclosure } from './context';

/**
 * Pre-upgrade `kind:"tool"` text record. Its status is embedded in server-rendered text, so the row does not infer
 * one; the full text is shown verbatim (no Markdown), exactly as the old event line did.
 */
export default function LegacyToolRow({ message }: { message: Pick<Message, 'id' | 'text'> }) {
  const [open, toggle] = useDisclosure(`legacy:${message.id}`); const panel = useId();
  const [first, ...rest] = message.text.split('\n');
  return <div className="activity-row legacy tone-muted" data-transcript-anchor={`legacy:${message.id}`}>
    <button type="button" className="activity-trigger" aria-expanded={open} aria-controls={open ? panel : undefined} onClick={toggle} disabled={!rest.length}>
      <Terminal className="activity-icon" size={14} aria-hidden/>
      <span className="activity-verb">工具记录</span>
      <span className="activity-object" title={first}>{first}</span>
      <span className="activity-status">旧格式记录</span>
      {rest.length > 0 && <ChevronRight className="activity-chevron" size={14} aria-hidden/>}
    </button>
    {open && <pre className="activity-output legacy-text" id={panel}>{message.text}</pre>}
  </div>;
}
