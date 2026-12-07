import { ArrowRight } from 'lucide-react';
import TechnicalDetails from './TechnicalDetails';

// Presentation input. The API consumer supplies authoritative task/state facts.
export type HandoffReviewTask = { id: string; title: string; revision: number; statusLabel: string; effects?: string[] };
export type HandoffReviewBlocker = { message: string; detail?: string; identifiers?: Record<string, string | null | undefined> };

export default function CoordinatorHandoffReview({ previousCoordinator, nextCoordinator, selectionSummary, tasks, blockers, summary, note, onNoteChange, disabled = false }: {
  previousCoordinator: string; nextCoordinator: string; tasks: HandoffReviewTask[]; blockers: HandoffReviewBlocker[];
  summary: string; note: string; onNoteChange: (value: string) => void; disabled?: boolean; selectionSummary?: string;
}) {
  return <section className="coordinator-handoff-review" aria-label="主控交接预览">
    <div className="coordinator-handoff-route"><div><span>当前主控</span><strong>{previousCoordinator}</strong></div><ArrowRight size={16} aria-hidden="true"/><div><span>本次选择</span><strong>{nextCoordinator}</strong></div></div>
    {selectionSummary && <p className="handoff-selection-summary">{selectionSummary}</p>}
    {blockers.length > 0 && <section className="notice warning handoff-blockers" aria-label="交接阻断事项"><div><h3>暂时不能更换主控</h3><ul>{blockers.map((blocker, index) => <li key={index}><p>{blocker.message}</p>{blocker.detail && <p className="choice-help">{blocker.detail}</p>}{blocker.identifiers && <TechnicalDetails values={blocker.identifiers}/>}</li>)}</ul></div></section>}
    {tasks.length > 0 && <section className="handoff-tasks"><h3>将交接的未开始任务 · {tasks.length}</h3><ul>{tasks.map(task => <li key={task.id}><strong>{task.title}</strong><p>当前要求 r{task.revision} · {task.statusLabel}</p>{task.effects?.map(effect => <p key={effect}>{effect}</p>)}<details><summary>任务标识</summary><code>{task.id}</code></details></li>)}</ul></section>}
    <details className="handoff-summary"><summary>系统生成的完整交接记录</summary><p>{summary}</p></details>
    <label className="field">交接补充 <span className="field-hint">可选，不替代任务要求或系统记录</span><textarea rows={4} value={note} onChange={event => onNoteChange(event.target.value)} disabled={disabled}/></label>
    <p className="choice-help">确认后只更换主控，不会自动启动 Agent；历史运行与消息保留原归属。</p>
  </section>;
}
