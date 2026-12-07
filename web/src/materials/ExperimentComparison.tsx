import { useEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { ArrowLeft, GitCompareArrows, Maximize2, Minimize2, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError } from '../api';
import { Button, IconButton, InlineLoading, Modal, Notice, StatusChip, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useLatest } from '../chat/useCommand';
import RichMarkdown from '../chat/RichMarkdown';
import TechnicalDetails from '../chat/TechnicalDetails';
import { COMPARISON_FIELDS, COMPARISON_TEXT_BYTES, comparableSnapshot, comparisonDifference, parseExperimentRecord, type DeclaredMetric, type ExperimentRecord } from './experimentComparisonModel';
import { formatBytes, formatMaterialTime } from './presentation';
import { useReadingScroll } from './reading';
import type { PublishedMaterial } from './types';

type Readback = { state: 'loading' } | { state: 'ready'; record: ExperimentRecord } | { state: 'error'; message: string; retryable: boolean };
const DIFFERENCE_LABEL = { reading: '尚未读齐', missing: '记录有空缺', same: '记录一致', different: '记录有差异' } as const;

/** Compares immutable publication bytes and their explicit experiment fields. */
export default function ExperimentComparison({ api, projectId, items, connected, disabled, embedded = false, visible = true, onBack, onOpen, onFailure }: {
  api: ApiClient; projectId: string; items: PublishedMaterial[]; connected: boolean; disabled: boolean;
  embedded?: boolean; visible?: boolean;
  onBack: () => void; onOpen: (item: PublishedMaterial) => void; onFailure: (error: ApiError) => void;
}) {
  const [readbacks, setReadbacks] = useState<Record<string, Readback>>({}); const [retry, setRetry] = useState(0);
  const [expanded, setExpanded] = useState(false); const fullReading = expanded && visible;
  const panel = useRef<HTMLElement>(null); const viewport = useRef<HTMLDivElement>(null); const opener = useRef<HTMLElement | null>(null);
  const failure = useLatest(onFailure); const latest = useLatest(readbacks);
  const key = JSON.stringify(items.map(item => [item.publication_id, item.material.material_id, item.material.version]));
  const reading = useReadingScroll({ viewport, content: viewport, scope: `${key}:${fullReading ? 'expanded' : 'panel'}`, visible, anchors: '[data-comparison-field]' });
  useEffect(() => { if (!visible) setExpanded(false); }, [visible]);
  useEffect(() => {
    if (!connected) return;
    const controller = new AbortController(); let active = true;
    for (const item of items) {
      const saved = latest.current[item.publication_id];
      if (saved?.state === 'ready' || saved?.state === 'error' && !saved.retryable) continue;
      setReadbacks(current => ({ ...current, [item.publication_id]: { state: 'loading' } }));
      void (async () => {
        if (!comparableSnapshot(item.material)) throw new ApiError('comparison_format', '此版本没有可读取的文字快照，请选择实验记录或 CSV / TSV 文件。');
        if (/^\d+$/.test(item.material.content.byte_length) && BigInt(item.material.content.byte_length) > BigInt(COMPARISON_TEXT_BYTES)) throw new ApiError('comparison_size', `这个版本为 ${formatBytes(item.material.content.byte_length)}，超过字段比较的 2 MiB 读取上限。可将关键指标与条件保存为实验记录后比较。`);
        const blob = await api.publishedMaterialContent(projectId, item.publication_id, controller.signal);
        if (blob.size > COMPARISON_TEXT_BYTES) throw new ApiError('comparison_size', '保存内容超过字段比较的 2 MiB 读取上限，可从原版本查看全文。');
        if (String(blob.size) !== item.material.content.byte_length) throw new ApiError('comparison_length', '读回内容与所选保存版本的长度不一致，请重新读取。');
        const bytes = await blob.arrayBuffer(); let text: string;
        try { text = new TextDecoder('utf-8', { fatal: true }).decode(bytes); }
        catch { throw new ApiError('comparison_encoding', '此保存版本不是可完整读取的 UTF-8 文本，请从原文件核对。'); }
        const record = parseExperimentRecord(text, item.material);
        if (active) setReadbacks(current => ({ ...current, [item.publication_id]: { state: 'ready', record } }));
      })().catch(failed => {
        if (!active) return;
        const next = asApiError(failed);
        const retryable = !['comparison_format', 'comparison_size', 'comparison_encoding'].includes(next.code);
        setReadbacks(current => ({ ...current, [item.publication_id]: { state: 'error', message: next.message, retryable } })); failure.current(next);
      });
    }
    return () => { active = false; controller.abort(); };
  }, [api, projectId, key, connected, retry, failure, latest]);
  const ready = items.filter(item => readbacks[item.publication_id]?.state === 'ready').length;
  const allReady = ready === items.length;
  const records = items.map(item => { const value = readbacks[item.publication_id]; return value?.state === 'ready' ? value.record : undefined; });
  const changedFields = allReady ? COMPARISON_FIELDS.filter(field => comparisonDifference(records.map(record => record?.fields[field.key])) === 'different').length : null;
  const metrics = [...new Set(records.flatMap(record => record?.metrics.map(metric => metric.name) ?? []))];
  const progress = `已读取 ${ready}/${items.length}${changedFields !== null ? ` · ${changedFields} 个栏目有差异` : ''}`;
  const restoreLabel = embedded ? '返回聊天侧栏' : '返回原比较';
  const retryAvailable = connected && !disabled && items.some(item => { const value = readbacks[item.publication_id]; return value?.state === 'error' && value.retryable; });
  function jumpTo(section: 'conditions' | 'metrics' | 'conclusion') {
    const element = viewport.current;
    const target = element?.querySelector<HTMLElement>(section === 'metrics' ? '[data-comparison-metrics]' : `[data-comparison-field="${section}"]`);
    if (!element || !target) return;
    const navigation = element.querySelector<HTMLElement>('.experiment-comparison-navigation');
    // Keep the target below the padded viewport's sticky navigation, including its rendered touch height and gap.
    const inset = navigation ? Number.parseFloat(getComputedStyle(element).paddingTop) + navigation.getBoundingClientRect().height + Number.parseFloat(getComputedStyle(navigation).marginBottom) : 0;
    element.scrollTop += target.getBoundingClientRect().top - element.getBoundingClientRect().top - element.clientTop - inset;
    target.focus({ preventScroll: true });
  }
  function heading(item: PublishedMaterial) {
    return <div className="experiment-comparison-source"><Tag>保存 v{item.material.version}</Tag><strong>{item.material.title}</strong><span>来自「{item.source_conversation_name}」</span><small>{formatMaterialTime(item.published_at_ms)} 发布</small><Button size="sm" variant="quiet" disabled={disabled} aria-label={`查看「${item.material.title}」v${item.material.version} 的确切全文，来自「${item.source_conversation_name}」`} onClick={() => onOpen(item)}>查看确切全文</Button><TechnicalDetails label="来源标识" values={{ '发布 ID': item.publication_id, '来源对话 ID': item.source_conversation_id, '资料 ID': item.material.material_id, '资料版本': item.material.version, '任务 ID': item.material.origin?.task_id, '运行 ID': item.material.origin?.run_id, '任务要求修订': item.material.origin ? String(item.material.origin.revision) : null }}/></div>;
  }
  function stateNotice(item: PublishedMaterial) {
    const value = readbacks[item.publication_id];
    return value?.state === 'error' ? <ErrorNotice compact tone="error" role="alert" summary={value.retryable ? '这个版本读取失败，请重试。' : value.message} detail={value.message}>{value.retryable && <Button size="sm" disabled={!connected || disabled} onClick={() => setRetry(count => count + 1)}>重新读取</Button>}</ErrorNotice>
      : value?.state !== 'ready' ? connected ? <InlineLoading>正在读取确切版本…</InlineLoading> : <Notice compact tone="warning">连接恢复后读取这个保存版本。</Notice> : value.record.notes.map(note => <Notice key={note} compact tone="warning">{note}</Notice>);
  }
  function body() {
    return <div ref={viewport} className="experiment-comparison-body" tabIndex={0} role="region" aria-label="实验比较内容" {...reading.events}>
      <nav className="experiment-comparison-navigation" aria-label="比较栏目"><Button size="sm" variant="quiet" onClick={() => jumpTo('conditions')}>条件</Button><Button size="sm" variant="quiet" onClick={() => jumpTo('metrics')}>指标</Button><Button size="sm" variant="quiet" onClick={() => jumpTo('conclusion')}>结论</Button></nav>
      <p className="experiment-comparison-explanation">按栏目对照保存的条件、数值、单位与结论。</p>
      <section className="experiment-comparison-sources" aria-label="所选版本与来源"><h4>比较版本 · {items.length}</h4><div className="experiment-comparison-values">{items.map(item => <article key={item.publication_id}>{heading(item)}{stateNotice(item)}</article>)}</div></section>
      <div className="experiment-comparison-fields" role="region" aria-label="实验字段差异">{COMPARISON_FIELDS.map(field => {
        const values = records.map(record => record?.fields[field.key]); const difference = allReady ? comparisonDifference(values) : 'reading';
        return <ComparisonGroup key={field.key} label={field.label} field={field.key} difference={difference}>{values.map((value, index) => <article key={items[index].publication_id} className={difference === 'different' && value !== values[0] ? 'changed-value' : undefined}><VersionLabel item={items[index]}/>{value ? records[index]?.tabular && field.key === 'results' ? <pre className="experiment-comparison-csv">{value}</pre> : <div className="experiment-comparison-field"><RichMarkdown text={value}/></div> : <span className="experiment-comparison-missing">{records[index] ? field.missing : readbacks[items[index].publication_id]?.state === 'error' ? '原版本未读成功' : '等待读取版本'}</span>}</article>)}</ComparisonGroup>;
      })}</div>
      <section className="experiment-metric-comparison" aria-label="指标原文比较" data-comparison-metrics tabIndex={-1}><header><h4>同名指标的记录值</h4><p>数值、单位、统计口径和逐行条件按原文列出。</p></header>{metrics.length ? metrics.map(name => {
        const values = records.map(record => record?.metrics.filter(metric => metric.name === name));
        const signatures = values.map(value => value?.length ? JSON.stringify(value.map(metric => [metric.name, metric.value, metric.unit, metric.statistic, metric.condition])) : value ? null : undefined);
        const difference = allReady ? comparisonDifference(signatures) : 'reading';
        return <ComparisonGroup key={name} label={name} difference={difference} metric>{values.map((entries, index) => <article key={items[index].publication_id} className={difference === 'different' && signatures[index] !== signatures[0] ? 'changed-value' : undefined}><VersionLabel item={items[index]}/>{entries?.length ? <ul className="experiment-metric-values">{entries.map((metric, entry) => <MetricValue key={`${metric.location}:${entry}`} metric={metric}/>)}</ul> : <span className="experiment-comparison-missing">{records[index] ? '此版本的指标表未记录这个名称' : '等待原版本读回'}</span>}</article>)}</ComparisonGroup>;
      }) : allReady && <Notice compact tone="info">尚未提取到指标表中的记录值。上方保留了指标与结果栏目；使用“指标 / 数值 / 单位 / 统计口径”表头可逐项对照数值。</Notice>}</section>
    </div>;
  }
  const retryButton = <IconButton label="重新读取失败版本" icon={<RefreshCw size={16}/>} disabled={!retryAvailable} onClick={() => setRetry(count => count + 1)}/>;
  return <><section ref={panel} className="experiment-comparison" hidden={fullReading} inert={fullReading} data-expanded={fullReading ? 'true' : undefined}>
    <header className="material-pane-header"><IconButton label="返回版本选择" icon={<ArrowLeft size={16}/>} disabled={disabled} onClick={onBack}/><h3><GitCompareArrows size={16}/>实验比较</h3><div className="experiment-comparison-actions"><Button size="sm" icon={<Maximize2 size={14}/>} disabled={disabled} onClick={event => { opener.current = event.currentTarget; setExpanded(true); }}>放大比较</Button>{retryButton}</div><span role="status">{progress}</span></header>
    {!fullReading && body()}
  </section>{fullReading && createPortal(<Modal title="实验比较" subtitle={<span role="status">{progress}</span>} wide trackWork={false} className="experiment-comparison-modal" restoreFocusTo={opener.current} closeDisabled={disabled} onClose={() => setExpanded(false)} actions={<><Button size="sm" icon={<Minimize2 size={14}/>} disabled={disabled} onClick={() => setExpanded(false)}>{restoreLabel}</Button>{retryButton}</>}>{body()}</Modal>, panel.current?.closest('.chat-app-shell') ?? document.body)}</>;
}

function ComparisonGroup({ label, difference, field, metric = false, children }: { label: string; difference: ReturnType<typeof comparisonDifference>; field?: string; metric?: boolean; children: ReactNode }) {
  return <section className={`experiment-comparison-group${difference === 'different' ? ' has-difference' : ''}`} aria-label={label} data-comparison-field={field} tabIndex={-1}><header>{metric ? <h5>{label}</h5> : <h4>{label}</h4>}<StatusChip tone={difference === 'different' ? 'neutral' : difference === 'missing' ? 'amber' : 'muted'}>{DIFFERENCE_LABEL[difference]}</StatusChip></header><div className="experiment-comparison-values">{children}</div></section>;
}

function VersionLabel({ item }: { item: PublishedMaterial }) {
  return <div className="experiment-comparison-version-label"><strong>{item.material.title} · v{item.material.version}</strong><span>来自「{item.source_conversation_name}」</span></div>;
}

function MetricValue({ metric }: { metric: DeclaredMetric }) {
  return <li><strong className="experiment-metric-literal">{metric.value}</strong><dl><div><dt>表中单位</dt><dd>{metric.unit ?? '未单独声明'}</dd></div><div><dt>表中口径</dt><dd>{metric.statistic ?? '未单独声明'}</dd></div>{metric.condition && <div><dt>逐行条件</dt><dd>{metric.condition}</dd></div>}</dl><small>{metric.location}</small></li>;
}
