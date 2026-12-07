import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Plus, RefreshCw } from 'lucide-react';
import { ApiClient, asApiError, newId, type ApiError } from '../api';
import { usePushDrivenRefresh } from '../events/serviceEventStream';
import { Button, Field, InlineLoading, Modal, ModalFooter, Notice, StatusChip } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import TechnicalDetails from '../chat/TechnicalDetails';
import { useCommand, useLatest } from '../chat/useCommand';
import type { AgentInstance, WorkerCard } from '../chat/types';
import type { EditorState } from './MaterialEditor';
import ExperimentLedgerReader, { LedgerSources, LedgerValues } from './ExperimentLedgerReader';
import ExperimentLedgerProposalForm, { type LedgerFormSeed } from './ExperimentLedgerProposalForm';
import type { ExperimentLedgerProposal, ExperimentLedgerView } from './ExperimentLedgerTypes';
import { formatMaterialTime, materialAuthorLabel, materialKey } from './presentation';
import type { MaterialRef, MaterialView } from './types';

export default function ExperimentLedgerPanel({ api, projectId, material, materials, instances = [], workers = [], connected, disabled = false, onOpenMaterial, onSaved, onOpenRun, onFailure, onLockedChange, hasMore, loadingMore, onLoadMore }: {
  api: ApiClient; projectId: string; material: MaterialView; materials: MaterialView[]; instances?: AgentInstance[]; workers?: WorkerCard[]; connected: boolean; disabled?: boolean;
  onOpenMaterial: (reference: MaterialRef) => void; onOpenRun?: (taskId: string, runId: string) => void; onFailure: (error: ApiError) => void; onLockedChange?: (locked: boolean) => void;
  onSaved?: (material: MaterialView) => void;
  hasMore?: boolean; loadingMore?: boolean; onLoadMore?: () => void;
}) {
  const [view, setView] = useState<ExperimentLedgerView | null>(null); const [error, setError] = useState(''); const [loading, setLoading] = useState(false);
  const [loadingMoreProposals, setLoadingMoreProposals] = useState(false); const [moreError, setMoreError] = useState('');
  const [retry, setRetry] = useState(0); const [form, setForm] = useState<LedgerFormSeed | null>(null); const [formState, setFormState] = useState<EditorState>({ dirty: false, locked: false });
  const [decision, setDecision] = useState<{ proposal: ExperimentLedgerProposal; action: 'accept' | 'decline' } | null>(null); const [note, setNote] = useState(''); const [feedback, setFeedback] = useState('');
  const [pendingNavigation, setPendingNavigation] = useState<(() => void) | null>(null);
  const decisionHeading = useRef<HTMLHeadingElement>(null);
  const failure = useLatest(onFailure); const apiRef = useLatest(api); const generation = useRef(0); const command = useCommand(onFailure);
  const viewRef = useLatest(view); const polling = useLatest(!command.locked && !formState.locked && !form && !decision && !loadingMoreProposals);
  const scope = JSON.stringify([projectId, api.conversationId, materialKey(material)]);
  const lock = command.locked || formState.locked || !!form || !!decision;
  const formChanged = useCallback((state: EditorState) => setFormState(state), []);
  useEffect(() => { onLockedChange?.(lock); return () => onLockedChange?.(false); }, [lock, onLockedChange]);
  useLayoutEffect(() => { if (decision) { decisionHeading.current?.focus({ preventScroll: true }); decisionHeading.current?.scrollIntoView({ block: 'nearest' }); } }, [decision]);
  const inFlightRef = useRef(false);
  const failedRef = useRef(false);
  const readLedger = useCallback(async () => {
    if (!connected || inFlightRef.current) return;
    const current = generation.current;
    inFlightRef.current = true; setLoading(true);
    try {
      let value = await api.experimentLedger(projectId).read(material.material_id, material.version);
      const last = viewRef.current?.proposals.at(-1)?.proposal_id;
      while (last && value.proposals_next_after && value.proposals_next_after < last) {
        const page = await api.experimentLedger(projectId).read(material.material_id, material.version, value.proposals_next_after);
        value = { ...page, proposals: [...value.proposals, ...page.proposals] };
      }
      if (current !== generation.current) return;
      if (value.material.material_id !== material.material_id || value.material.version !== material.version) throw new Error('台账返回的保存版本与当前阅读不一致。');
      setView(value); setError(''); failedRef.current = false;
    } catch (error) { failedRef.current = true; if (current === generation.current) { const next = asApiError(error); setError(next.message); failure.current(next); } }
    finally { inFlightRef.current = false; if (current === generation.current) setLoading(false); }
  }, [api, projectId, scope, material.material_id, material.version, connected, retry, failure, viewRef]);
  useEffect(() => {
    ++generation.current;
    inFlightRef.current = false;
    failedRef.current = false;
    if (connected) setLoadingMoreProposals(false);
    return () => { ++generation.current; inFlightRef.current = false; };
  }, [readLedger, connected]);
  usePushDrivenRefresh({
    enabled: connected,
    scopeKey: readLedger,
    onRefresh: readLedger,
    topics: ['conversation', 'projects'],
    match: (topic, payload) => {
      if (topic === 'resync') return true;
      if (topic === 'conversation') return (payload as { project_id: string }).project_id === projectId;
      if (topic === 'projects') {
        const target = (payload as { project_id?: string }).project_id;
        return !target || target === projectId;
      }
      return false;
    },
    debounceMs: 600,
    liveFallbackMs: 45_000,
    fallbackMs: 8_000,
    shouldAutoRefresh: () => !failedRef.current && polling.current,
  });
  const latest = view && view.material.version === view.material.latest_version;
  const canMutate = connected && !!api.conversationId && !disabled && !command.locked && !formState.locked && !!view && !view.pending_command_id && !!latest && !error;
  function navigate(action: () => void) { if (command.locked || formState.locked) return; if (formState.dirty) setPendingNavigation(() => action); else action(); }
  function open(ref: MaterialRef) { if (!form && !decision && !command.locked && !formState.locked) onOpenMaterial(ref); }
  function choose(proposal: ExperimentLedgerProposal, action: 'accept' | 'decline') { if (canMutate) { command.clear(); setDecision({ proposal, action }); setNote(''); } }
  function acceptSaved(value: MaterialView) { setForm(null); setDecision(null); setFormState({ dirty: false, locked: false }); if (onSaved) onSaved(value); else { setFeedback(`已采纳为 v${value.version}，从版本区打开新版本继续。`); setRetry(value => value + 1); } }
  async function reload() { const next = await apiRef.current.experimentLedger(projectId).read(material.material_id, material.version); setView(next); setError(''); }
  async function moreProposals() {
    if (!connected || loadingMoreProposals || !view?.proposals_next_after || command.locked || form || decision) return;
    const after = view.proposals_next_after; const current = generation.current; setLoadingMoreProposals(true); setMoreError('');
    try { const next = await apiRef.current.experimentLedger(projectId).read(material.material_id, material.version, after); if (current === generation.current) setView(value => value ? { ...next, proposals: [...value.proposals, ...next.proposals.filter(proposal => !value.proposals.some(prior => prior.proposal_id === proposal.proposal_id))] } : next); }
    catch (failed) { if (current === generation.current) { const next = asApiError(failed); setMoreError(next.message); failure.current(next); } }
    finally { if (current === generation.current) setLoadingMoreProposals(false); }
  }
  function decide() {
    if (!decision || !canMutate || !note.trim() || !view) return;
    const body = { command_id: newId('ledger-decision'), proposal_id: decision.proposal.proposal_id, change_note: note };
    const client = apiRef.current.experimentLedger(projectId);
    if (decision.action === 'accept') { const request = { ...body, expected_version: view.material.version }; command.execute(() => client.accept(request), acceptSaved); }
    else command.execute(() => client.decline(body), () => { setDecision(null); setFeedback('已记录不采纳决定，提案原文保留。'); setRetry(value => value + 1); });
  }
  function retryPending() {
    if (!view?.pending_command_id || !connected || disabled || command.locked || formState.locked) return;
    const commandId = view.pending_command_id; const client = apiRef.current.experimentLedger(projectId);
    command.execute(() => client.resume(commandId), acceptSaved);
  }
  return <section className="experiment-ledger-panel" aria-label="实验台账与提案"><header><h4>实验台账</h4><div className="experiment-ledger-actions"><Button size="sm" variant="quiet" icon={<RefreshCw size={14}/>} disabled={!connected || loading || command.locked || !!form || !!decision} onClick={() => setRetry(value => value + 1)}>刷新提案</Button><Button size="sm" variant="primary" icon={<Plus size={14}/>} disabled={!canMutate || !!form || !!decision} onClick={() => { setFeedback(''); setForm({ entryId: null }); }}>追加结果提案</Button></div></header>
    {loading && !view && <InlineLoading>正在读取台账与提案…</InlineLoading>}
    {error && <ErrorNotice compact tone="error" role="alert" summary="台账读取失败，请重试。" detail={error}><Button size="sm" icon={<RefreshCw size={14}/>} disabled={!connected || loading || command.locked} onClick={() => setRetry(value => value + 1)}>重新读取</Button></ErrorNotice>}
    {view?.pending_command_id && <Notice compact tone="warning">已有记录的采纳尚未完成，后续提案与采纳等待该回执。<Button size="sm" disabled={!connected || disabled || command.locked} onClick={retryPending}>继续完成原采纳</Button></Notice>}
    {!latest && view && <p className="choice-help">正在读取已保存的 v{view.material.version}。<Button size="sm" variant="quiet" disabled={disabled || command.locked || formState.locked || !!form || !!decision} onClick={() => open({ material_id: material.material_id, version: view.material.latest_version })}>查看当前版本 v{view.material.latest_version}</Button></p>}
    {view && <p className="choice-help">台账及完整更正历史共用 64 KiB 保存范围，数值与统计口径按原文保留。</p>}
    {feedback && <p role="status">{feedback}</p>}
    {view && <ExperimentLedgerReader material={view.material} document={view.document} instances={instances} projectId={projectId} conversationId={api.conversationId} onOpenMaterial={open} onOpenRun={onOpenRun} disabled={disabled || command.locked || formState.locked || !!form || !!decision} onCorrect={canMutate && !form && !decision ? (entryId, current) => setForm({ entryId, current }) : undefined}/>}
    {form && view && <ExperimentLedgerProposalForm key={`${form.entryId ?? 'append'}:${form.proposal?.proposal_id ?? ''}`} api={api} projectId={projectId} ledger={view} seed={form} materials={materials} workers={workers} instances={instances} connected={connected} disabled={disabled || command.locked} onClose={() => navigate(() => { setForm(null); setFormState({ dirty: false, locked: false }); })} onSaved={() => { setForm(null); setFormState({ dirty: false, locked: false }); setFeedback('提案已保存，台账值尚未改变。'); setRetry(value => value + 1); }} onFailure={onFailure} onStateChange={formChanged} hasMore={hasMore} loadingMore={loadingMore} onLoadMore={onLoadMore}/>}
    <CommandNotice command={command} connected={connected} onReview={async () => { await reload(); setDecision(null); }}/>
    {!!view?.proposals.length && <section className="experiment-ledger-proposals"><h4>追加／更正提案 · {view.proposals_pending} 待决定</h4><p className="choice-help">已读取 {view.proposals.length} / {view.proposals_total} 份提案。</p>{view.proposals.map(proposal => {
      const stale = proposal.request.base_version !== view.material.latest_version;
      return <article className="experiment-ledger-proposal" key={proposal.proposal_id}><h5>{proposal.request.values.experiment} · {proposal.request.values.metric}</h5><StatusChip tone={proposal.decision?.outcome === 'accepted' ? 'green' : 'muted'}>{proposal.decision ? proposal.decision.outcome === 'accepted' ? `已采纳为 v${proposal.decision.material?.version}` : proposal.decision.outcome === 'declined' ? '未采纳' : '已由新提案替代' : stale ? `基于旧版 v${proposal.request.base_version}` : `待采纳 · 基于 v${proposal.request.base_version}`}</StatusChip><LedgerValues values={proposal.request.values}/><p>改动理由：{proposal.request.change_note}</p><p>{materialAuthorLabel(proposal.proposed_by.actor, instances)} · {formatMaterialTime(proposal.proposed_by.at_ms)} 提案{proposal.request.origin && ` · 要求 r${proposal.request.origin.revision}`}</p><LedgerSources sources={proposal.sources} projectId={projectId} conversationId={api.conversationId} onOpenMaterial={open} disabled={disabled || command.locked || formState.locked || !!form || !!decision}/>
        {proposal.decision && <p>{materialAuthorLabel(proposal.decision.decided_by.actor, instances)} · {formatMaterialTime(proposal.decision.decided_by.at_ms)} 决定：{proposal.decision.change_note}</p>}
        <TechnicalDetails label="提案与任务／运行来源" values={{ '提案 ID': proposal.proposal_id, '条目 ID': proposal.entry_id, '起始资料 ID': proposal.request.material_id, '起始版本': proposal.request.base_version, '来源对话': proposal.proposed_by.conversation_id, '任务 ID': proposal.request.origin?.task_id, '运行 ID': proposal.request.origin?.run_id, '要求修订': proposal.request.origin ? String(proposal.request.origin.revision) : null }}/>
        {!proposal.decision && <div className="experiment-ledger-actions">{stale ? <Button size="sm" disabled={!canMutate || !!form || !!decision} onClick={() => setForm({ entryId: proposal.request.entry_id, proposal })}>按新版重提</Button> : <Button size="sm" variant="primary" disabled={!canMutate || !!form || !!decision} onClick={() => choose(proposal, 'accept')}>采纳提案</Button>}<Button size="sm" variant="quiet" disabled={!canMutate || !!form || !!decision} onClick={() => choose(proposal, 'decline')}>不采纳</Button></div>}
      </article>;
    })}{moreError && <ErrorNotice compact tone="error" summary="更多提案加载失败，请重试。" detail={moreError}/>}{view.proposals_next_after && <Button size="sm" disabled={!connected || loadingMoreProposals || command.locked || !!form || !!decision} busy={loadingMoreProposals} onClick={() => void moreProposals()}>加载更多提案</Button>}</section>}
    {decision && <section className="experiment-ledger-form"><h4 ref={decisionHeading} tabIndex={-1}>{decision.action === 'accept' ? `确认采纳为台账 v${BigInt(view!.material.version) + 1n}？` : '记录不采纳决定？'}</h4><p>提案基于 v{decision.proposal.request.base_version}，当前 v{view!.material.version}。{decision.action === 'accept' ? '旧值与来源记录继续保留。' : '提案原文保留，台账不改版。'}</p><Field label={decision.action === 'accept' ? '采纳说明' : '不采纳理由'}><textarea rows={2} value={note} disabled={command.locked} onChange={event => setNote(event.target.value)}/></Field><div className="experiment-ledger-actions"><Button size="sm" disabled={command.locked} onClick={() => { setDecision(null); command.clear(); }}>暂不决定</Button><Button size="sm" variant="primary" disabled={!canMutate || !note.trim() || new TextEncoder().encode(note).length > 4096 || command.conflict} busy={command.busy} onClick={decide}>{decision.action === 'accept' ? '确认采纳' : '确认不采纳'}</Button></div></section>}
    {pendingNavigation && <Modal title="放弃未保存的提案编辑？" onClose={() => setPendingNavigation(null)}><div className="modal-body"><p>提案尚未保存。返回后可重新填写。</p></div><ModalFooter><Button onClick={() => setPendingNavigation(null)}>继续编辑</Button><Button variant="danger" onClick={() => { const action = pendingNavigation; setPendingNavigation(null); setForm(null); setFormState({ dirty: false, locked: false }); action(); }}>放弃编辑</Button></ModalFooter></Modal>}
  </section>;
}
