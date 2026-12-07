import type { GranularApprovalDomains, Requirements } from '../api';
import { FineRulesView } from '../customization/FineRules';

export type RequirementViewProps = {
  value: Requirements;
  fineDomains?: GranularApprovalDomains | null;
  finePreapproval?: boolean;
  fineCommitted?: boolean;
  fineDisabled?: boolean;
  onChangeFineDomains?: (next: GranularApprovalDomains) => void;
};

/** The four requirement fields of a task revision, as plain text (never HTML). */
export function RequirementView({
  value,
  fineDomains,
  finePreapproval,
  fineCommitted,
  fineDisabled,
  onChangeFineDomains,
}: RequirementViewProps) {
  return <div className="requirements-view">
    <section><h4>目标</h4><p>{value.goal}</p></section>
    <section><h4>工作范围</h4><p>{value.work_scope}</p></section>
    <section><h4>交付内容</h4><ul>{value.deliverables.map((line, index) => <li key={index}>{line}</li>)}</ul></section>
    <section><h4>完成标准</h4><ul className="criteria-list">{value.acceptance_criteria.map((line, index) => <li key={index}>{line}</li>)}</ul></section>
    {value.fine_rules && (
      <FineRulesView
        value={value.fine_rules}
        domains={fineDomains}
        preapproval={finePreapproval}
        committed={fineCommitted}
        disabled={fineDisabled}
        onChangeDomains={onChangeFineDomains}
      />
    )}
  </div>;
}

export const EMPTY_REQUIREMENTS: Requirements = { goal: '', work_scope: '', deliverables: [], acceptance_criteria: [] };
export function splitLines(text: string) { return text.split(/\r?\n/).map(line => line.trim()).filter(Boolean); }
export function errorText(code: string, fallback: string) {
  const messages: Record<string, string> = {
    authentication_required: '连接密钥已失效。请使用本次服务启动时的密钥重新连接，输入的内容会保留。',
    version_conflict: '任务已在其他页面发生变化。请载入最新版本，核对后再提交。',
    idempotency_conflict: '此请求编号已用于不同内容。请核对任务记录后重新操作。',
    invalid_transition: '当前任务状态不再允许此操作。请刷新并核对最新状态。',
    busy: '数据库暂时繁忙。请稍后重试原请求。',
  };
  return messages[code] ?? fallback;
}
