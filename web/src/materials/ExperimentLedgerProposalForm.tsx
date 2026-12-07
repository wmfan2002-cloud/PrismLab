import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ApiClient, newId, type ApiError } from '../api';
import { Button, Field, Notice } from '../ui';
import CommandNotice from '../chat/CommandNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import { useLabWork } from '../labActivity';
import type { AgentInstance, WorkerCard } from '../chat/types';
import type { EditorState } from './MaterialEditor';
import MaterialSelection from './MaterialSelection';
import { EMPTY_LEDGER_VALUES, experimentLedgerIssue, type ExperimentLedgerChange, type ExperimentLedgerProposal, type ExperimentLedgerPropose, type ExperimentLedgerValues, type ExperimentLedgerView } from './ExperimentLedgerTypes';
import ExperimentLedgerReader from './ExperimentLedgerReader';
import type { MaterialOrigin, MaterialRef, MaterialView } from './types';

export type LedgerFormSeed = { entryId: string | null; current?: ExperimentLedgerChange; proposal?: ExperimentLedgerProposal };

export default function ExperimentLedgerProposalForm({ api, projectId, ledger, seed, materials, workers, instances, connected, disabled, onClose, onSaved, onFailure, onStateChange, hasMore = false, loadingMore = false, onLoadMore }: {
  api: ApiClient; projectId: string; ledger: ExperimentLedgerView; seed: LedgerFormSeed; materials: MaterialView[];
  workers: WorkerCard[]; instances: AgentInstance[]; connected: boolean; disabled: boolean; onClose: () => void;
  onSaved: (proposal: ExperimentLedgerProposal) => void; onFailure: (error: ApiError) => void; onStateChange: (value: EditorState) => void;
  hasMore?: boolean; loadingMore?: boolean; onLoadMore?: () => void;
}) {
  const initial = useRef({ values: seed.proposal?.request.values ?? seed.current?.values ?? EMPTY_LEDGER_VALUES, note: seed.proposal?.request.change_note ?? '', sources: seed.proposal?.request.sources ?? [], origin: seed.proposal?.request.origin ?? null });
  const [values, setValues] = useState(initial.current.values); const [note, setNote] = useState(initial.current.note);
  const [sources, setSources] = useState<MaterialRef[]>(initial.current.sources); const [origin, setOrigin] = useState<MaterialOrigin | null>(initial.current.origin);
  const [base, setBase] = useState(seed.proposal?.request.base_version ?? ledger.material.version);
  const [latest, setLatest] = useState<ExperimentLedgerView | null>(seed.proposal && seed.proposal.request.base_version !== ledger.material.version ? ledger : null);
  const [issue, setIssue] = useState(''); const command = useCommand(onFailure); const apiRef = useLatest(api);
  const composing = useRef(false); const form = useRef<HTMLFormElement>(null);
  useLayoutEffect(() => { const input = form.current?.querySelector<HTMLInputElement>('[data-autofocus]'); input?.focus({ preventScroll: true }); form.current?.scrollIntoView({ block: 'nearest' }); }, []);
  const dirty = JSON.stringify({ values, note, sources, origin }) !== JSON.stringify(initial.current);
  useLayoutEffect(() => { if (issue) form.current?.querySelector<HTMLElement>('[role="alert"]')?.focus(); }, [issue]);
  useLabWork('实验台账提案编辑', 'draft', dirty);
  useEffect(() => { onStateChange({ dirty, locked: command.locked }); return () => onStateChange({ dirty: false, locked: false }); }, [dirty, command.locked, onStateChange]);
  function field<K extends keyof ExperimentLedgerValues>(key: K, value: ExperimentLedgerValues[K]) { setValues(current => ({ ...current, [key]: value })); setIssue(''); }
  function save() {
    if (!connected || disabled || command.locked || command.conflict || latest || composing.current) return;
    const invalid = experimentLedgerIssue(values, note, sources); setIssue(invalid ?? '');
    if (invalid) { form.current?.querySelector<HTMLElement>('[role="alert"]')?.focus(); return; }
    const body: ExperimentLedgerPropose & { command_id: string } = { command_id: newId('ledger-proposal-command'), material_id: ledger.material.material_id, base_version: base, entry_id: seed.entryId, values, change_note: note, sources, origin, revises_proposal_id: seed.proposal?.proposal_id ?? null };
    const client = apiRef.current.experimentLedger(projectId);
    command.execute(() => client.propose(body), onSaved);
  }
  const latestEntry = seed.entryId ? latest?.document.entries.find(entry => entry.entry_id === seed.entryId)?.history.at(-1) : null;
  return <form ref={form} className="experiment-ledger-form" noValidate onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onSubmit={event => { event.preventDefault(); save(); }}>
    <h4>{seed.entryId ? '更正结果提案' : '追加结果提案'} · 基于 v{base}</h4>
    <p>保存后等待项目助手或用户采纳。数值、单位和统计口径沿实验原记录填写。</p>
    <fieldset className="form-fields" disabled={disabled || command.locked}>
      <div className="field-columns"><Field label="实验名称"><input data-autofocus value={values.experiment} onChange={event => field('experiment', event.target.value)} placeholder="例如：检索基线，第3次运行"/></Field><Field label="指标"><input value={values.metric} onChange={event => field('metric', event.target.value)} placeholder="例如：命中率"/></Field></div>
      <Field label="数值原文"><textarea rows={2} value={values.value} onChange={event => field('value', event.target.value)} placeholder="例如：83.33；保留原记录的精度和文字"/></Field>
      <div className="field-columns"><Field label="单位" hint="原记录未声明时留空。"><input value={values.unit ?? ''} onChange={event => field('unit', event.target.value || null)} placeholder="例如：%、ms"/></Field><Field label="统计口径" hint="原记录未声明时留空。"><input value={values.statistic ?? ''} onChange={event => field('statistic', event.target.value || null)} placeholder="例如：3次均值、12条问题中命中10条"/></Field></div>
      <Field label="实验条件"><textarea rows={3} value={values.conditions} onChange={event => field('conditions', event.target.value)} placeholder="数据、方法、运行配置及本行适用条件"/></Field>
      <Field label="结论"><textarea rows={2} value={values.conclusion} onChange={event => field('conclusion', event.target.value)}/></Field>
      <Field label="追加／更正理由"><textarea rows={2} value={note} onChange={event => { setNote(event.target.value); setIssue(''); }}/></Field>
      <Field label="本次提案关联的任务／运行"><select value={origin ? `${origin.task_id}:${origin.run_id ?? ''}` : ''} onChange={event => {
        const worker = workers.find(item => `${item.task_id}:${item.run_id ?? ''}` === event.target.value);
        setOrigin(worker ? { task_id: worker.task_id, run_id: worker.run_id ?? null, revision: worker.revision } : null);
      }}><option value="">由用户记录，不绑定新执行</option>{origin && !workers.some(worker => worker.task_id === origin.task_id && worker.run_id === origin.run_id) && <option value={`${origin.task_id}:${origin.run_id ?? ''}`}>已记录任务来源 · r{origin.revision}</option>}{workers.map(worker => <option key={worker.run_id ?? worker.task_id} value={`${worker.task_id}:${worker.run_id ?? ''}`}>{worker.label || worker.task_id} · {worker.run_id ? '运行' : '任务'} r{worker.revision}</option>)}</select></Field>
      <h5>确切材料依据</h5><MaterialSelection api={api} projectId={projectId} items={materials} selected={sources} onChange={setSources} connected={connected} disabled={disabled || command.locked} onFailure={onFailure} hasMore={hasMore} loadingMore={loadingMore} onLoadMore={onLoadMore}/>
    </fieldset>
    {issue && <div role="alert" tabIndex={-1}><Notice compact tone="error">{issue}</Notice></div>}
    <CommandNotice command={command} connected={connected} onReview={async () => setLatest(await apiRef.current.experimentLedger(projectId).read(ledger.material.material_id))}/>
    {latest && <section className="experiment-ledger-rebase"><h5>台账当前为 v{latest.material.version}</h5><ExperimentLedgerReader material={latest.material} document={latest.document} projectId={projectId} conversationId={api.conversationId} instances={instances}/><Button size="sm" disabled={disabled || command.locked || !!latest.pending_command_id || !!seed.entryId && !latestEntry} onClick={() => { setBase(latest.material.version); setLatest(null); command.clear(); }}>保留当前编辑</Button>{seed.entryId && !latestEntry && <Notice compact tone="error">当前版本没有这条记录，请返回台账选择要更正的条目。</Notice>}</section>}
    <div className="experiment-ledger-actions"><Button size="sm" onClick={onClose} disabled={command.locked}>取消提案</Button><Button size="sm" type="submit" variant="primary" busy={command.busy} disabled={!connected || disabled || command.locked || command.conflict || !!latest}>保存提案</Button></div>
  </form>;
}
