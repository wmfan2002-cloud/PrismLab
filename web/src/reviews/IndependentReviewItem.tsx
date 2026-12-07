import { ArrowUpRight, FileSearch, ShieldCheck } from 'lucide-react';
import { Button, RequirementView, StatusBadge, StatusChip, Tag } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { instanceName } from '../chat/labels';
import TechnicalDetails from '../chat/TechnicalDetails';
import type { AgentInstance } from '../chat/types';
import { formatMaterialTime, materialKey } from '../materials/presentation';
import type { MaterialRef } from '../materials/types';
import type { IndependentReviewItem as Item, IndependentReviewReport } from './IndependentReviewTypes';

const RECOMMENDATION = { accept: '建议接受', needs_evidence: '建议补充证据', rework: '建议返修' } as const;
const SEVERITY = { critical: '严重', major: '主要', minor: '次要', info: '说明' } as const;
const CREATION = {
  saved: '审查任务已保存', awaiting_rule_exception: '等待规则外创建确认',
  rule_exception_approved: '规则外创建已获准，尚未完成保存',
  rule_exception_denied: '规则外创建已拒绝', creation_stopped: '原创建轮次已停止，审查任务未创建', save_incomplete: '保存回执待完成',
} as const;
/** Shown for a hold code this page has no sentence for; the code itself stays in 「详情」. */
const HOLD_PENDING = '审查输入正在等待处理。';

export function independentReviewHoldMessage(reason: string | null): string | null {
  switch (reason) {
    case 'independent_review_source_changed': return '源要求或提交已变化，后续审查输入已阻断；这份记录保留在原目标下。';
    case 'independent_review_source_paused': return '源任务已暂停，审查后续输入等待源任务恢复。';
    case 'independent_review_not_independent': return '指定实例已参与源修订实现，或派发给了其他实例；这次审查后续输入已阻断。';
    case 'independent_review_materials_changed': return '任务输入与固定审查材料版本不同，后续输入已阻断；请在原任务中核对输入。';
    case 'revision_authorization': return '此审查任务已有新修订；请沿该审查任务原有的新修订授权和送达入口继续，固定源提交保持。';
    default: return reason ? HOLD_PENDING : null;
  }
}

export default function IndependentReviewItem({ item, instances, disabled, onOpenTask, onOpenRun, onOpenMaterial, onResumeSave }: {
  item: Item; instances: AgentInstance[]; disabled: boolean;
  onOpenTask?: (taskId: string) => void; onOpenRun?: (taskId: string, runId: string) => void;
  onOpenMaterial: (reference: MaterialRef) => void; onResumeSave?: (item: Item) => void;
}) {
  const { request, report } = item; const source = request.source;
  const older = item.reports.filter(value => value.command_id !== report?.command_id);
  const hold = independentReviewHoldMessage(item.hold_reason);
  return <article className="independent-review-item" aria-label={`独立审查 · r${source.revision}`}>
    <header className="independent-review-item-heading"><div><h4><ShieldCheck size={16} aria-hidden/>{instanceName(instances, request.reviewer_instance_id)}</h4><p>审查源提交 · 要求 r{source.revision} · {formatMaterialTime(request.requested_at_ms)}</p></div>
      {!item.target_current && <Tag>历史目标</Tag>}{item.creation_state === 'creation_stopped' && <Tag>停止历史</Tag>}{!item.reviewer_independent && <StatusChip tone="amber">独立性已变化</StatusChip>}
      {item.review_task_status && <StatusBadge status={item.review_task_status}/>}
    </header>
    {hold && <ErrorNotice compact tone="warning" summary={hold} detail={hold === HOLD_PENDING ? item.hold_reason : undefined}/>}
    {!item.target_current && <p className="independent-review-history-note">这份意见对应原提交与 r{source.revision}，保留供回看；新要求或新提交须另行审查。</p>}
    <div className="independent-review-links">
      {onOpenTask && <Button size="sm" variant="secondary" icon={<ArrowUpRight size={14}/>} disabled={disabled || !item.review_task_version} onClick={() => onOpenTask(request.review_task_id)}>打开审查任务</Button>}
      {onOpenTask && <Button size="sm" variant="quiet" disabled={disabled} onClick={() => onOpenTask(source.task_id)}>查看原任务</Button>}
      {onOpenRun && <Button size="sm" variant="quiet" disabled={disabled} onClick={() => onOpenRun(source.task_id, source.run_id)}>查看来源运行</Button>}
      {!request.creation_result && item.creation_state !== 'creation_stopped' && request.requested_by.role === 'user' && onResumeSave && <Button size="sm" disabled={disabled} onClick={() => onResumeSave(item)}>继续保存原审查任务</Button>}
    </div>
    {!report ? <p className="independent-review-report-state">{CREATION[item.creation_state]} · 尚无独立审查报告。{item.review_task_version && '在审查任务中沿原派发入口执行。'}{item.creation_state === 'creation_stopped' && item.target_current && '可在源任务上方为当前提交重新请求审查。'}</p>
      : <ReviewReport report={report} applied={item.report_applied} usable={item.target_current && item.reviewer_independent && !item.hold_reason}/>}
    {older.length > 0 && <details className="independent-review-older"><summary>此前报告 · {older.length} 份</summary>{older.map(value => <ReviewReport key={value.command_id} report={value} applied={item.applied_report_commands.includes(value.command_id)} usable={false}/>)}</details>}
    <details className="independent-review-source"><summary><FileSearch size={16} aria-hidden/>固定审查目标、原标准与材料版本</summary>
      <div className="independent-review-fixed-source"><h4>{source.requirements.goal}</h4><p>源实现：{instanceName(instances, source.instance_id)} · 要求 r{source.revision}{source.outcome === 'blocked' ? ' · 源报告受阻' : source.outcome === 'no_change' ? ' · 源报告无需改动' : ''}</p>
        <h5>原提交正文</h5><p className="independent-review-prose">{source.summary}</p>
        <SourceList title="原产物引用" items={source.artifacts}/><SourceList title="原报告检查" items={source.checks}/><SourceList title="原报告未完成项" items={source.remaining_work}/>
        <details className="independent-review-original-criteria"><summary>完整要求与完成标准 · r{source.revision}</summary><RequirementView value={source.requirements}/></details>
        <h5>固定材料 · {source.materials.length} 个版本</h5>
        {source.materials.length ? <><p className="independent-review-history-note">源修订的固定输入，以及请求时源运行已登记的输出版本。</p><ul className="independent-review-materials">{source.materials.map(reference => {
          const detail = source.material_details.find(value => materialKey(value.material) === materialKey(reference));
          return <li key={materialKey(reference)}><Button size="sm" variant="quiet" disabled={disabled} onClick={() => onOpenMaterial(reference)}><span>{detail?.title ?? reference.material_id}</span><Tag>v{reference.version}</Tag><ArrowUpRight size={14}/></Button>{detail && <span>{detail.use_as === 'source_input' ? '源输入' : '源输出'}</span>}</li>;
        })}</ul></> : <p>源运行尚未登记版本化材料；审查保留上方原提交与标准，产物路径需核对其对应版本。</p>}
        <TechnicalDetails values={{ '源任务 ID': source.task_id, '源任务记录版本': source.task_version, '源提交 ID': source.submission_id, '源运行 ID': source.run_id, '源运行主控 ID': source.coordinator_id, '审查 ID': request.id, '审查任务 ID': request.review_task_id, '请求命令 ID': request.command_id }}/>
      </div>
    </details>
  </article>;
}

function SourceList({ title, items }: { title: string; items: string[] }) {
  if (!items.length) return null;
  return <section className="independent-review-source-list"><h5>{title}</h5><ul>{items.map((value, index) => <li key={index}>{value}</li>)}</ul></section>;
}

function ReviewReport({ report, applied, usable }: { report: IndependentReviewReport; applied: boolean; usable: boolean }) {
  return <section className="independent-review-report" aria-label="独立审查报告"><header><h5>{RECOMMENDATION[report.recommendation]}</h5>
    {!applied ? <StatusChip tone="amber">等待正式提交事实</StatusChip> : !usable ? <Tag>已有报告</Tag> : <StatusChip tone="neutral">供原任务验收参考</StatusChip>}
    <span>{formatMaterialTime(report.reported_at_ms)}</span></header><p className="independent-review-prose">{report.summary}</p>
    {report.findings.length ? <ol className="independent-review-findings">{report.findings.map((finding, index) => <li key={index}><header><StatusChip tone={finding.severity === 'critical' ? 'red' : finding.severity === 'major' ? 'amber' : 'neutral'}>{SEVERITY[finding.severity]}</StatusChip><h6>{finding.issue}</h6></header>
      <dl><div><dt>证据</dt><dd><ul>{finding.evidence.map((value, evidenceIndex) => <li key={evidenceIndex}>{value}</li>)}</ul></dd></div><div><dt>建议</dt><dd>{finding.suggestion}</dd></div></dl>
    </li>)}</ol> : <p className="independent-review-history-note">报告未提出问题。</p>}
    <TechnicalDetails values={{ '审查提交 ID': report.submission_id, '审查运行 ID': report.review_run_id, '审查要求修订': String(report.review_revision), '报告命令 ID': report.command_id, '来源轮次 ID': report.source_turn_id }}/>
  </section>;
}
