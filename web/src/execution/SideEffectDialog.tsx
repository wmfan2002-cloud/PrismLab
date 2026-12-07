import { useState } from 'react';
import { ApiClient, asApiError, newId, type ApiError, type CommandResponse, type TaskDetail } from '../api';
import { Modal, splitLines } from '../ui';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import { useCommand, useLatest } from '../chat/useCommand';
import RunRevisionFacts from '../RunRevisionFacts';
import type { RunSideEffectCheck } from './types';
import { SideEffectCheckFacts, TERMINAL_LABELS, terminalState } from './ExecutionFacts';
import type { AgentInstance } from '../chat/types';

export default function SideEffectDialog({ api, task, runId, instances = [], connected, onClose, onSaved, onFailure }: {
  api: ApiClient; task: TaskDetail; runId: string; instances?: AgentInstance[]; connected: boolean;
  onClose: () => void; onSaved: (response: CommandResponse) => void; onFailure: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const [base, setBase] = useState(task); const [latest, setLatest] = useState<TaskDetail | null>(null);
  const [conclusion, setConclusion] = useState<RunSideEffectCheck['conclusion'] | ''>(''); const [evidence, setEvidence] = useState('');
  const run = base.runs.find(item => item.id === runId); const terminal = terminalState(run);
  const isLatest = base.runs.at(-1)?.id === runId; const check = run?.side_effect_checks?.at(-1);
  const valid = !!terminal && isLatest && !!conclusion && splitLines(evidence).length > 0;
  function save() {
    if (!connected || command.locked || command.conflict || latest || !valid || !terminal || !conclusion) return;
    const body = { command_id: newId('command'), expected_version: base.version, check_id: newId('side-effect-check'), observed_terminal_state: terminal, conclusion, evidence: splitLines(evidence) };
    command.execute(() => apiRef.current.recordRunSideEffectCheck(base.id, runId, body), onSaved);
  }
  async function readLatest() { setLatest(await apiRef.current.task(base.id)); }
  return <Modal title="核对上次运行影响" className="execution-dialog" onClose={onClose} closeDisabled={command.locked} wide><form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}><div className="modal-body">
    <p>第 {base.runs.findIndex(item => item.id === runId) + 1} 次运行 · {terminal ? TERMINAL_LABELS[terminal] : '尚未确认结束'}</p>
    {run && <RunRevisionFacts run={run} instances={instances}/>}
    {!terminal && <p className="notice warning">运行尚未结束，不能记录可重试结论，请等原生进程退出。</p>}
    {!isLatest && <p className="notice warning">任务已有更新的运行，需先核对最新一次运行。</p>}
    {check && <details><summary>上次核对结论</summary><SideEffectCheckFacts check={check}/></details>}
    <fieldset className="form-fields" disabled={command.locked}><label className="field">核对结论<select required value={conclusion} onChange={event => setConclusion(event.target.value as typeof conclusion)}><option value="">请选择核对结论</option><option value="safe_to_retry">可以申请重试</option><option value="needs_reconciliation">仍有影响待处理</option></select></label>
      <label className="field">核对依据<textarea required rows={5} value={evidence} onChange={event => setEvidence(event.target.value)} placeholder="每行一条：已检查的文件、外部操作、处理结果或仍待确认的影响"/></label>
    </fieldset>
    <p className="choice-help">记录绑定此运行的当前终态与输入状态；保存核对不启动新运行。</p>
    <CommandNotice command={command} connected={connected || command.uncertain} onReview={readLatest}/><CommandAuthentication error={command.error}/>
    {command.error && !command.uncertain && !command.conflict && !latest && <button type="button" className="button secondary" onClick={() => void readLatest().catch(error => onFailure(asApiError(error)))} disabled={!connected}>重新读取</button>}
    {latest && <section className="conflict-review panel sunken"><h3>当前运行记录 · 任务版本 {latest.version}</h3><p>{terminalState(latest.runs.find(item => item.id === runId)) ? TERMINAL_LABELS[terminalState(latest.runs.find(item => item.id === runId))!] : '尚未确认结束'}</p>{latest.runs.find(item => item.id === runId) && <RunRevisionFacts run={latest.runs.find(item => item.id === runId)!} instances={instances}/>}<button type="button" className="button secondary" onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前编辑</button></section>}
    </div><footer className="modal-footer"><button type="button" className="button secondary" disabled={command.locked} onClick={onClose}>返回</button><button className="button primary" disabled={!connected || command.locked || command.conflict || !!latest || !valid}>{command.busy ? '正在保存…' : '保存核对记录'}</button></footer></form></Modal>;
}
