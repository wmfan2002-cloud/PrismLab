import type { AgentInstance } from '../chat/types';
import { runtimeLabel } from '../chat/labels';
import { Notice } from '../ui';
import type { CostReservation, FrozenRunUsagePrice, FrozenUsagePrice } from './types';
import { PRICE_FIELDS } from './types';

const RESERVATION_STATE: Record<CostReservation['state'], string> = { held: '预留保留中', settled: '费用已结算', released: '预留已释放' };
const COST_SOURCE = { native: '原生费用报告', estimated: '用户单价估算', unknown: '来源未知' };
const RELEASE_REASON = { not_written: '输入未写入原生', native_refused: '原生拒绝输入' };

/** Every amount and version here belongs to the historical receipt, never the current settings. */
export function TurnPriceFacts({ reservation, price, instances }: { reservation?: CostReservation | null; price?: FrozenUsagePrice | null; instances: AgentInstance[] }) {
  const frozen = price ?? reservation?.price_ref;
  if (!reservation && !frozen) return null;
  return <section className="usage-price-facts" aria-label="本轮定价与预留">
    {frozen && <FrozenPriceFacts price={frozen} instances={instances}/>}
    {reservation && <><dl className="pricing-fact-list">
      <div><dt>本轮登记预留 USD</dt><dd>{reservation.amount_usd}</dd></div>
      <div><dt>预留状态</dt><dd>{RESERVATION_STATE[reservation.state]}</dd></div>
      <div><dt>预留规则配置版本</dt><dd>v{reservation.pricing_version}</dd></div>
      {reservation.rule_ref && <div><dt>派工规则引用</dt><dd><code>{reservation.rule_ref.rule_id}</code> · v{reservation.rule_ref.version}</dd></div>}
      {reservation.settlement_source && <div><dt>结算依据</dt><dd>{COST_SOURCE[reservation.settlement_source]}</dd></div>}
      {reservation.release_reason && <div><dt>释放依据</dt><dd>{RELEASE_REASON[reservation.release_reason]}</dd></div>}
    </dl>{reservation.model_mismatch && <Notice compact tone="warning">会话报告的模型与冻结单价不一致，请核对。</Notice>}</>}
  </section>;
}

export function RunPriceFacts({ value, instances }: { value?: FrozenRunUsagePrice | null; instances: AgentInstance[] }) {
  if (!value) return null;
  return <details className="run-price-facts"><summary>此运行的定价依据 · {value.price_ref ? '用户单价' : '未匹配单价'} · v{value.pricing_version}</summary>
    {value.price_ref ? <FrozenPriceFacts price={value.price_ref} instances={instances}/> : <dl className="pricing-fact-list">
      <div><dt>实例</dt><dd>{instances.find(item => item.instance_id === value.instance_id)?.label ?? value.instance_id}</dd></div>
      <div><dt>运行时</dt><dd>{value.runtime ? runtimeLabel(value.runtime) : '未记录'}</dd></div>
      <div><dt>模型 ID</dt><dd>{value.model_id ?? '未记录'}</dd></div>
      <div><dt>费用来源</dt><dd>{value.channel_id === null ? '本机来源' : `渠道 ${value.channel_id}`}</dd></div>
    </dl>}
  </details>;
}

function FrozenPriceFacts({ price, instances }: { price: FrozenUsagePrice; instances: AgentInstance[] }) {
  return <div className="frozen-price-facts"><p>用户单价 · v{price.pricing_version}</p><dl className="pricing-fact-list">
    <div><dt>实例</dt><dd title={price.key.instance_id}>{instances.find(item => item.instance_id === price.key.instance_id)?.label ?? price.key.instance_id}</dd></div>
    <div><dt>运行时</dt><dd>{runtimeLabel(price.key.runtime)}</dd></div>
    <div><dt>模型 ID</dt><dd>{price.key.model_id}</dd></div>
    <div><dt>费用来源</dt><dd>{price.key.channel_id === null ? '本机来源' : `渠道 ${price.key.channel_id}`}</dd></div>
  </dl><dl className="pricing-fact-rates" aria-label="已登记单价：USD / 百万 tokens">{PRICE_FIELDS.map(field => <div key={field.key}><dt>{field.label} USD / 百万 tokens</dt><dd>{price.prices[field.key]}</dd></div>)}</dl></div>;
}
