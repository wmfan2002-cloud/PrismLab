import { useMemo, useRef } from 'react';
import { ArrowUpRight, History } from 'lucide-react';
import { Button, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import TechnicalDetails from '../chat/TechnicalDetails';
import type { AgentInstance } from '../chat/types';
import ExperimentMetricsStrip, { isTraceableExperimentMetric, type ExperimentMetric } from './ExperimentMetricsStrip';
import { experimentLedgerDocument, type ExperimentLedgerChange, type ExperimentLedgerDocument, type ExperimentLedgerEntry, type ExperimentLedgerSource, type ExperimentLedgerValues } from './ExperimentLedgerTypes';
import { formatMaterialTime, materialAuthorLabel, materialKey } from './presentation';
import type { MaterialRef, MaterialView } from './types';

type LedgerMetricBinding = {
  entryId: string;
  metric: ExperimentMetric;
  runTarget: { taskId: string; runId: string } | null;
  materialTarget: MaterialRef | null;
};

function recordedEnvironmentSummary(change: ExperimentLedgerChange): string | null {
  for (const candidate of [
    change.environment_summary,
    change.origin?.environment_summary,
    change.values.environment_summary,
  ]) {
    if (typeof candidate === 'string') {
      const trimmed = candidate.trim();
      if (trimmed) return trimmed;
    }
  }
  return null;
}

function buildLedgerMetricBindings(
  entries: readonly ExperimentLedgerEntry[],
  material: MaterialView,
  projectId: string,
  conversationId: string | undefined,
): LedgerMetricBinding[] {
  const scopeConversation = conversationId ?? 'default';
  const bindings: LedgerMetricBinding[] = [];

  for (const entry of entries) {
    const change = entry.history.at(-1);
    if (!change) continue;

    const localOrigin = change.proposed_by.project_id === projectId && change.proposed_by.conversation_id === scopeConversation;
    const originTaskId = change.origin?.task_id.trim() ?? '';
    const originRunId = change.origin?.run_id?.trim() ?? '';
    const originRun = originTaskId && originRunId ? { taskId: originTaskId, runId: originRunId } : null;

    const localSourceWithRun = change.sources.find(
      source =>
        source.project_id === projectId
        && source.conversation_id === scopeConversation
        && Boolean(source.origin?.task_id.trim())
        && Boolean(source.origin?.run_id?.trim()),
    );
    const anySourceWithRun = localSourceWithRun ?? change.sources.find(
      source => Boolean(source.origin?.task_id.trim()) && Boolean(source.origin?.run_id?.trim()),
    );
    const primarySource = (originRun
      ? change.sources.find(source => source.origin?.task_id.trim() === originRun.taskId && source.origin?.run_id?.trim() === originRun.runId)
      : undefined) ?? anySourceWithRun ?? change.sources[0] ?? null;

    const resolvedRun = originRun ?? (anySourceWithRun?.origin
      ? { taskId: anySourceWithRun.origin.task_id.trim(), runId: anySourceWithRun.origin.run_id!.trim() }
      : null);
    const localSourceRunTarget = localSourceWithRun?.origin
      ? { taskId: localSourceWithRun.origin.task_id.trim(), runId: localSourceWithRun.origin.run_id!.trim() }
      : null;

    const materialVersion = primarySource?.material.version.trim()
      || change.result.version.trim()
      || material.version.trim();

    const experiment = change.values.experiment.trim();
    const metricName = change.values.metric.trim();
    const key = experiment && metricName && experiment !== metricName
      ? `${experiment} · ${metricName}`
      : metricName || experiment;

    const metric: ExperimentMetric = {
      key,
      value: change.values.value,
      unit: change.values.unit,
      delta: null,
      higherIsBetter: null,
      provenance: {
        runId: resolvedRun?.runId ?? '',
        taskId: resolvedRun?.taskId ?? '',
        materialVersion,
        environmentSummary: recordedEnvironmentSummary(change),
      },
    };

    if (!isTraceableExperimentMetric(metric)) continue;

    const localSource = change.sources.find(source => source.project_id === projectId && source.conversation_id === scopeConversation);

    bindings.push({
      entryId: entry.entry_id,
      metric,
      runTarget: originRun && localOrigin ? originRun : localSourceRunTarget,
      materialTarget: localSource ? localSource.material : null,
    });
  }

  return bindings;
}

export default function ExperimentLedgerReader({ material, document: supplied, instances = [], projectId, conversationId, onOpenMaterial, onOpenRun, onCorrect, disabled = false }: {
  material: MaterialView; document?: ExperimentLedgerDocument; instances?: AgentInstance[]; projectId: string; conversationId?: string;
  onOpenMaterial?: (reference: MaterialRef) => void; onOpenRun?: (taskId: string, runId: string) => void;
  onCorrect?: (entryId: string, current: ExperimentLedgerChange) => void; disabled?: boolean;
}) {
  const sectionRef = useRef<HTMLElement>(null);
  const decoded = useMemo(() => { try { return { document: supplied ?? experimentLedgerDocument(material), error: '' }; } catch (error) { return { document: null, error: error instanceof Error ? error.message : '台账记录不可读。' }; } }, [material, supplied]);
  const metricBindings = useMemo(() => {
    if (!decoded.document) return [];
    return buildLedgerMetricBindings(decoded.document.entries, material, projectId, conversationId);
  }, [decoded.document, material, projectId, conversationId]);
  const bindingByMetric = useMemo(() => {
    const map = new Map<ExperimentMetric, LedgerMetricBinding>();
    for (const binding of metricBindings) map.set(binding.metric, binding);
    return map;
  }, [metricBindings]);
  const hasInspectTarget = !disabled && metricBindings.length > 0;
  function handleInspectProvenance(metric: ExperimentMetric) {
    if (disabled) return;
    const binding = bindingByMetric.get(metric);
    if (!binding) return;
    if (binding.runTarget && onOpenRun) {
      onOpenRun(binding.runTarget.taskId, binding.runTarget.runId);
      return;
    }
    if (binding.materialTarget && onOpenMaterial) {
      onOpenMaterial(binding.materialTarget);
      return;
    }
    const entriesRoot = sectionRef.current;
    if (!entriesRoot) return;
    const target = Array.from(entriesRoot.querySelectorAll<HTMLElement>('article[data-entry-id]'))
      .find(element => element.dataset.entryId === binding.entryId);
    target?.scrollIntoView?.({ block: 'nearest' });
  }
  if (!decoded.document) return <ErrorNotice compact tone="error" role="alert" summary="台账记录无法读取，请重新打开这个版本。" detail={decoded.error}/>;
  const entries = decoded.document.entries;
  return <section ref={sectionRef} className="experiment-ledger-reader" aria-label={`实验台账 v${material.version}`}>
    <header><h4>已采纳结果 · {entries.length}</h4><Tag>保存 v{material.version}</Tag></header>
    <ExperimentMetricsStrip
      className="mb-4"
      metrics={metricBindings.map(binding => binding.metric)}
      onInspectProvenance={hasInspectTarget ? handleInspectProvenance : undefined}
    />
    {!entries.length && <p className="experiment-ledger-empty">台账已建立。追加结果提案并确认采纳后，结果显示在这里。</p>}
    <div className="experiment-ledger-entries">{entries.map(entry => {
      const change = entry.history.at(-1);
      if (!change) return null;
      return <article className="experiment-ledger-entry" data-entry-id={entry.entry_id} key={entry.entry_id}><header><div><h5>{change.values.experiment}</h5><span>{change.values.metric}</span></div>{onCorrect && <Button size="sm" variant="quiet" disabled={disabled} onClick={() => onCorrect(entry.entry_id, change)}>提出更正</Button>}</header>
        <LedgerValues values={change.values}/><LedgerChangeSource change={change} instances={instances} projectId={projectId} conversationId={conversationId} onOpenMaterial={onOpenMaterial} onOpenRun={onOpenRun} disabled={disabled}/>
        <details className="experiment-ledger-history"><summary><History size={14}/>旧值与采纳记录 · {entry.history.length}</summary>{entry.history.map((revision, index) => <section key={`${revision.proposal_id}:${index}`}><h6>{index + 1} · {index === entry.history.length - 1 ? '当前采纳值' : '此前采纳值'}</h6><LedgerValues values={revision.values}/><LedgerChangeSource change={revision} instances={instances} projectId={projectId} conversationId={conversationId} onOpenMaterial={onOpenMaterial} onOpenRun={onOpenRun} disabled={disabled}/></section>)}</details>
        <TechnicalDetails label="条目标识" values={{ '条目 ID': entry.entry_id, '提案 ID': change.proposal_id }}/>
      </article>;
    })}</div>
  </section>;
}

export function LedgerValues({ values }: { values: ExperimentLedgerValues }) {
  return <div className="experiment-ledger-values"><strong className="experiment-ledger-value">{values.value}</strong><dl><div><dt>单位</dt><dd>{values.unit ?? '未声明'}</dd></div><div><dt>统计口径</dt><dd>{values.statistic ?? '未声明'}</dd></div>{values.conditions && <div><dt>条件</dt><dd>{values.conditions}</dd></div>}{values.conclusion && <div><dt>结论</dt><dd>{values.conclusion}</dd></div>}</dl></div>;
}

function LedgerChangeSource({ change, instances, projectId, conversationId, onOpenMaterial, onOpenRun, disabled }: { change: ExperimentLedgerChange; instances: AgentInstance[]; projectId: string; conversationId?: string; onOpenMaterial?: (reference: MaterialRef) => void; onOpenRun?: (taskId: string, runId: string) => void; disabled: boolean }) {
  const localOrigin = change.proposed_by.project_id === projectId && change.proposed_by.conversation_id === (conversationId ?? 'default');
  return <div className="experiment-ledger-provenance"><p><span>改动理由</span>{change.change_note}</p><p><span>采纳说明</span>{change.acceptance_note}</p><p>{materialAuthorLabel(change.proposed_by.actor, instances)} · {formatMaterialTime(change.proposed_by.at_ms)} 提案</p><p>{materialAuthorLabel(change.accepted_by.actor, instances)} · {formatMaterialTime(change.accepted_by.at_ms)} 采纳</p><p>基于台账 v{change.base.version} → 生成 v{change.result.version}</p>
    {change.origin && <div className="experiment-ledger-origin"><span>任务要求 r{change.origin.revision}</span>{localOrigin && change.origin.run_id && onOpenRun && <Button size="sm" variant="quiet" icon={<ArrowUpRight size={14}/>} disabled={disabled} onClick={() => onOpenRun(change.origin!.task_id, change.origin!.run_id!)}>查看来源运行</Button>}<TechnicalDetails label="任务／运行来源" values={{ '来源项目': change.proposed_by.project_id, '来源对话': change.proposed_by.conversation_id, '任务 ID': change.origin.task_id, '运行 ID': change.origin.run_id, '要求修订': String(change.origin.revision) }}/></div>}
    <LedgerSources sources={change.sources} projectId={projectId} conversationId={conversationId} onOpenMaterial={onOpenMaterial} disabled={disabled}/>
  </div>;
}

export function LedgerSources({ sources, projectId, conversationId, onOpenMaterial, disabled = false }: { sources: ExperimentLedgerSource[]; projectId: string; conversationId?: string; onOpenMaterial?: (reference: MaterialRef) => void; disabled?: boolean }) {
  return <ul className="experiment-ledger-sources" aria-label="确切材料依据">{sources.map((source, index) => {
    const local = source.project_id === projectId && source.conversation_id === (conversationId ?? 'default');
    return <li key={`${source.conversation_id}:${materialKey(source.material)}:${index}`}><span>{source.title} · v{source.material.version}</span>{local && onOpenMaterial ? <Button size="sm" variant="quiet" disabled={disabled} onClick={() => onOpenMaterial(source.material)}>查看依据版本</Button> : <span className="experiment-ledger-source-scope">来源对话 {source.conversation_id}</span>}<TechnicalDetails label="材料来源标识" values={{ '项目': source.project_id, '对话': source.conversation_id, '资料 ID': source.material.material_id, '保存版本': source.material.version, '源发布 ID': source.shared_source?.publication_id, '导入源版本': source.shared_source?.version, '来源任务': source.origin?.task_id, '来源运行': source.origin?.run_id }}/></li>;
  })}</ul>;
}
