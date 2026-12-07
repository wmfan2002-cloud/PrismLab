import type { ReportedBudgetLimits, ReportedBudgetStatus, TokenCoverage } from './types';
import { runtimeLabel } from './labels';
import { sumUsd, validUsd } from '../pricing/money';

const COVERAGE: Record<TokenCoverage, string> = {
  native_turn: '原生整轮', main_loop: 'Claude 主循环（不含子 Agent）', assistant_messages: 'Pi assistant 消息（不含压缩等其他调用）',
  last_request: '最后请求', last_message: '最后消息', unknown: '范围未知',
};

/** Admission restrictions describe the missing usage or limit, not whether any input is waiting. */
export function reportedBudgetLabel(budget?: ReportedBudgetStatus): string | null {
  if (!budget?.blockers.length) return null;
  if (budget.blockers.includes('token_usage_unknown')) return '需核对用量';
  if (budget.blockers.includes('cost_usage_unknown')) return '需核对费用';
  return '预算限制';
}

export function reportedBudgetReason(budget?: ReportedBudgetStatus): string | null {
  if (!budget?.blockers.length) return null;
  if (!budget.blockers.includes('token_usage_unknown') && budget.blockers.includes('cost_usage_unknown') && budget.unpriced_sources !== undefined) {
    return '部分轮次缺少可计入的费用，请在用量设置中核对定价。';
  }
  if (budget.blockers.includes('token_usage_unknown') || budget.blockers.includes('cost_usage_unknown')) {
    return '部分用量未能统计，请核对用量明细。';
  }
  return budget.blockers.includes('cost_reached') && budget.counted_cost_usd !== undefined
    ? '已达到费用上限，可在用量设置中调整。'
    : '已达到用量上限，可在用量设置中调整。';
}

export function validReportedLimits(limits: ReportedBudgetLimits): boolean {
  if (limits.tokens !== null && (limits.tokens.length > 20 || !/^\d+$/.test(limits.tokens) || BigInt(limits.tokens) < 1n || BigInt(limits.tokens) > 18446744073709551615n)) return false;
  if (limits.cost_usd !== null && !validUsd(limits.cost_usd, true)) return false;
  return true;
}

export function ReportedBudgetSummary({ budget, compact = false }: { budget?: ReportedBudgetStatus; compact?: boolean }) {
  if (!budget) return null;
  return <section className={`reported-budget ${compact ? 'compact' : ''}`} aria-label="已报告用量">
    <dl className="budget-metrics">
      <div><dt>已报告 token</dt><dd>{BigInt(budget.reported_tokens).toLocaleString()}{budget.limits.tokens !== null && <> / {BigInt(budget.limits.tokens).toLocaleString()}</>}</dd></div>
      <div><dt>{budget.native_cost_turns === undefined ? '已报告 USD' : '原生报告下界 USD'}</dt><dd>{budget.reported_cost_usd}{budget.counted_cost_usd === undefined && budget.limits.cost_usd !== null && <> / {budget.limits.cost_usd}</>}</dd></div>
      {budget.counted_cost_usd !== undefined && budget.reserved_cost_usd !== undefined && <div><dt>费用预算占用 USD</dt><dd>{sumUsd(budget.counted_cost_usd, budget.reserved_cost_usd)}{budget.limits.cost_usd !== null && <> / {budget.limits.cost_usd}</>}</dd></div>}
      {budget.counted_cost_usd !== undefined && <div><dt>{budget.reserved_cost_usd === undefined ? '计入上限 USD' : '已计入费用 USD'}</dt><dd>{budget.counted_cost_usd}{budget.reserved_cost_usd === undefined && budget.limits.cost_usd !== null && <> / {budget.limits.cost_usd}</>}</dd></div>}
      {budget.reserved_cost_usd !== undefined && <div><dt>未覆盖预留 USD</dt><dd>{budget.reserved_cost_usd}</dd></div>}
      {!!budget.estimated_cost_turns && <div><dt>估算 USD · {budget.estimated_cost_turns} 轮</dt><dd>{budget.estimated_cost_usd ?? '未提供'}</dd></div>}
      {budget.counted_estimated_cost_usd !== undefined && !compact && <div><dt>其中计入估算 USD</dt><dd>{budget.counted_estimated_cost_usd}</dd></div>}
      {budget.estimated_cost_turns !== undefined && <div><dt>费用完全未知</dt><dd>{budget.unknown_cost_turns - budget.estimated_cost_turns} 轮</dd></div>}
    </dl>
    <p className="choice-help">在途 {budget.in_flight_turns} 轮 · token 未知 {budget.unknown_token_turns} 轮 · {budget.native_cost_turns === undefined ? 'USD 未知' : '缺少原生费用'} {budget.unknown_cost_turns} 轮</p>
    {!compact && (budget.held_reservations !== undefined || budget.settled_reservations !== undefined || budget.released_reservations !== undefined) && <p className="choice-help">预留：{[budget.held_reservations !== undefined && `保留 ${budget.held_reservations}`, budget.settled_reservations !== undefined && `已结算 ${budget.settled_reservations}`, budget.released_reservations !== undefined && `已释放 ${budget.released_reservations}`].filter(Boolean).join(' · ')}</p>}
    {!!budget.unpriced_sources?.length && <ul className="budget-coverage" aria-label="未定价用量来源">{budget.unpriced_sources.map((source, index) => <li key={`${source.runtime}-${index}`}><span>{source.runtime ? runtimeLabel(source.runtime) : '原生来源未记录'}：{source.estimated_turns} 轮有估算 · {source.unknown_turns} 轮费用未知</span>{!compact && source.turn_ids.length > 0 && <details><summary>查看轮次标识 · {source.turn_ids.length}</summary><ul>{source.turn_ids.map(id => <li key={id}><code>{id}</code></li>)}</ul></details>}</li>)}</ul>}
    {budget.limits.allow_unpriced && <p className="choice-help">上限只统计已知费用{budget.reserved_cost_usd !== undefined && '与未覆盖预留'}，未知费用另列。</p>}
    {!compact && <>
      <p className="choice-help">token 只合计可相加的整轮输入、缓存和输出。</p>
      {budget.token_coverage.length > 0 && <ul className="budget-coverage">{budget.token_coverage.map(item => <li key={item.scope}>{COVERAGE[item.scope]}：{item.turns} 轮</li>)}</ul>}
      <p className="choice-help">费用来自已登记会话的累计快照与整轮报告。{budget.counted_cost_usd !== undefined ? '费用上限使用已计入金额与未覆盖预留；预留不充当费用报告。' : '在途工作仍可计费，未报告部分保持未知。'}</p>
    </>}
  </section>;
}

export function ReportedBudgetFields({ value, onChange }: { value: ReportedBudgetLimits; onChange: (next: ReportedBudgetLimits) => void }) {
  return <section className="reported-budget-fields" aria-label="用量上限">
    <label><input type="checkbox" checked={value.tokens !== null} onChange={event => onChange({ ...value, tokens: event.target.checked ? '' : null })}/><span>设置 token 上限</span></label>
    {value.tokens !== null && <label className="field">累计 token 上限<input inputMode="numeric" required pattern="[0-9]+" maxLength={20} value={value.tokens} onChange={event => onChange({ ...value, tokens: event.target.value })}/></label>}
    <label><input type="checkbox" checked={value.cost_usd !== null} onChange={event => onChange({ ...value, cost_usd: event.target.checked ? '' : null })}/><span>设置费用上限</span></label>
    {value.cost_usd !== null && <><label className="field">累计费用上限（USD）<input inputMode="decimal" required pattern="[0-9]+(\.[0-9]{1,9})?" maxLength={40} value={value.cost_usd} onChange={event => onChange({ ...value, cost_usd: event.target.value })}/></label>
      <label><input type="checkbox" checked={value.count_estimates ?? false} onChange={event => onChange({ ...value, count_estimates: event.target.checked })}/><span>估算计入上限</span></label>
      <label><input type="checkbox" checked={value.allow_unpriced ?? false} onChange={event => onChange({ ...value, allow_unpriced: event.target.checked })}/><span>费用未知时继续</span></label>
      <p className="choice-help"></p></>}
  </section>;
}
