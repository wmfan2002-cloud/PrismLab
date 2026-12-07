import { useEffect, useRef, useState } from 'react';
import { ChevronDown, FilePenLine } from 'lucide-react';
import { Button, Modal } from '../../../ui';
import DiffView from './DiffView';
import { useDiffNoteChannel } from './DiffNoteContext';

/** Kept beside the Run transcript so a draft from older history is reachable before that page is loaded again. */
export default function RunNoteDrafts({ taskId, runId }: { taskId: string; runId: string }) {
  const channel = useDiffNoteChannel({ role: 'executor', task_id: taskId, run_id: runId });
  const [selected, setSelected] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);
  const note = selected ? channel?.drafts[selected] : undefined;
  useEffect(() => {
    if (!selected || note) return;
    setSelected(null);
    window.requestAnimationFrame(() => {
      if (document.activeElement === document.body) root.current?.closest<HTMLElement>('.conversation-viewport')?.focus({ preventScroll: true });
    });
  }, [selected, note]);
  if (!channel) return null;
  const drafts = Object.entries(channel.drafts).filter(([, note]) => note.source && note.text.trim());
  return <div ref={root}>
    {!!drafts.length && <details className="run-note-drafts"><summary><FilePenLine size={14}/>行意见草稿 · {drafts.length}{channel.command.locked && <span>{channel.command.busy ? '提交中' : '提交待确认'}</span>}<ChevronDown size={14}/></summary><div>{drafts.map(([key, draft]) => <button type="button" key={key} onClick={() => setSelected(key)}><span><strong title={draft.source!.path}>{draft.source!.path}</strong><small>{draft.text}</small></span><span>{channel.commandKey === key && channel.command.locked ? '查看提交' : '继续编辑'}</span></button>)}</div></details>}
    {note?.source && <Modal title={`行意见草稿 · ${note.source.path}`} wide onClose={() => setSelected(null)}>
      <div className="modal-body"><DiffView text={note.source.text} truncated={note.source.truncated} label={note.source.path} notes={{ channel, activityId: note.source.activityId, path: note.source.path }} focusDraft/></div>
      <footer className="modal-footer"><Button onClick={() => setSelected(null)}>返回运行记录</Button></footer>
    </Modal>}
  </div>;
}
