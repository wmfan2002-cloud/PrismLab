import { useEffect, useId, useMemo, useState } from 'react';
import { Plus, RefreshCw, X } from 'lucide-react';
import { asApiError, newId, type ApiClient, type ApiError } from '../api';
import { Button, IconButton, InlineLoading, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { sameDraftValue } from '../drafts/store';
import { useContextDraft, useContextDraftWork } from '../chat/useContextDraft';
import { useCommand, useLatest } from '../chat/useCommand';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import type { AgentInstance } from '../chat/types';
import { runtimeLabel } from '../chat/labels';
import { useNativeModels } from '../chat/nativeModels';
import { channelModelId, configuredChannelModels, useModelChannels } from '../chat/modelChannels';
import type { AgentConfigApi } from '../settings/api';
import type { ChannelView } from '../settings/types';
import type { DispatchRule } from '../execution/types';
import { validUsd } from './money';
import { PRICE_FIELDS, priceKey, type UsagePricing, type UsagePricingView, type UsageTokenPrices, type UserUsagePrice } from './types';

type PriceDraft = { instance_id: string; source: string; model_id: string; prices: UsageTokenPrices };
const blankPrice = (): PriceDraft => ({ instance_id: '', source: '', model_id: '', prices: { input_usd_per_million: '', output_usd_per_million: '', cache_read_usd_per_million: '', cache_write_usd_per_million: '' } });
const DUPLICATE_PRICE = '这项实例、模型与来源已有价格。';
const instanceLabel = (instances: AgentInstance[], id: string) => instances.find(item => item.instance_id === id)?.label ?? id;
const sourceLabel = (channels: ChannelView[], id: string | null) => id === null ? '本机来源' : channels.find(item => item.id === id)?.name ?? `渠道 ${id}`;
const ruleKey = (reference: { rule_id: string; version: string }) => JSON.stringify([reference.rule_id, reference.version]);
const ruleLabel = (rules: DispatchRule[], reference: { rule_id: string; version: string }) => `${rules.find(item => item.rule_id === reference.rule_id)?.definition.name ?? reference.rule_id} · v${reference.version}`;
function identifier(value: string) { return !!value.trim() && new TextEncoder().encode(value).length <= 512 && !/[\u0000-\u001f\u007f-\u009f]/.test(value); }
function configurationProblem(configuration: UsagePricing) {
  if (configuration.prices.length > 2000 || configuration.reservations.instances.length > 256 || configuration.reservations.rules.length > 256) return '价格或预留项超过保存上限，请精简后再保存。';
  if (new Set(configuration.prices.map(item => priceKey(item.key))).size !== configuration.prices.length) return '同一实例、模型与来源重复定价，请保留一条。';
  if (configuration.prices.some(item => !identifier(item.key.model_id) || Object.values(item.prices).some(value => !validUsd(value)))) return '四项单价都需要有效的 USD 数值，0 表示已确认价格。';
  if (!validUsd(configuration.reservations.default_usd) || configuration.reservations.instances.some(item => !validUsd(item.amount_usd)) || configuration.reservations.rules.some(item => !validUsd(item.amount_usd))) return '每轮预留需要有效的 USD 数值，0 表示不预留。';
  return null;
}

/** Prices and reserves have their own version and save action; they never rewrite saved Run/turn receipts. */
export default function UsagePricingSettings({ api, configApi, projectId, conversationId, conversationName, instances = [], active, connected, disabled = false, retained = true, onFailure, onPendingChange, onSaved }: {
  api: ApiClient; configApi?: AgentConfigApi; projectId: string; conversationId?: string; conversationName: string;
  instances?: AgentInstance[]; active: boolean; connected: boolean; disabled?: boolean; retained?: boolean;
  onFailure: (error: ApiError) => void; onPendingChange?: (pending: boolean) => void; onSaved?: () => void;
}) {
  const scope = JSON.stringify([projectId, conversationId ?? 'default']);
  const [open, setOpen] = useState(false); const [snapshot, setSnapshot] = useState<UsagePricingView | null>(null);
  const [base, setBase] = useContextDraft<UsagePricingView | null>(scope, 'usage-pricing-base', () => null, retained);
  const [configuration, setConfiguration] = useContextDraft<UsagePricing | null>(scope, 'usage-pricing-values', () => null, retained);
  const [adding, setAdding] = useContextDraft(scope, 'usage-pricing-adding', () => false, retained);
  const [draft, setDraft] = useContextDraft<PriceDraft>(scope, 'usage-pricing-price', blankPrice, retained);
  const [query, setQuery] = useState(''); const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [request, setRequest] = useState(0); const [saved, setSaved] = useState(false);
  const [rules, setRules] = useState<DispatchRule[]>([]); const [rulesError, setRulesError] = useState('');
  const command = useCommand(onFailure); const apiRef = useLatest(api); const failure = useLatest(onFailure);
  const dirty = !!base && !!configuration && !sameDraftValue(base.configuration, configuration);
  const priceDraftPresent = adding && (!!draft.instance_id || !!draft.source || !!draft.model_id || Object.values(draft.prices).some(Boolean));
  useContextDraftWork(scope, 'pricing', `${conversationName} · 价格与在途预留`, dirty || priceDraftPresent, retained);
  const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(command.locked); return () => pendingChange.current?.(false); }, [command.locked, pendingChange]);
  useEffect(() => { if (command.locked) setOpen(true); }, [command.locked]);
  useEffect(() => {
    if (!open || !active || !connected) { setLoading(false); return; }
    let current = true; const controller = new AbortController(); setLoading(true); setError('');
    api.usagePricing(projectId, controller.signal).then(next => { if (current) setSnapshot(next); }).catch(failed => { if (current) { const next = asApiError(failed); setError(next.message); failure.current(next); } }).finally(() => { if (current) setLoading(false); });
    api.dispatchRules(projectId).then(next => { if (current) { setRules(next.items); setRulesError(''); } }).catch(failed => { if (current) setRulesError(asApiError(failed).message); });
    return () => { current = false; controller.abort(); };
  }, [api, projectId, active, connected, open, request, failure]);
  useEffect(() => { if (snapshot && !dirty && !command.locked) { setBase(snapshot); setConfiguration(snapshot.configuration); } }, [snapshot, dirty, command.locked, setBase, setConfiguration]);
  const channels = useModelChannels(configApi, active && connected && open);
  const selected = instances.find(item => item.instance_id === draft.instance_id);
  const catalog = useNativeModels(api, projectId, selected?.runtime, active && connected && open && adding && draft.source === 'native', onFailure, selected);
  const availableChannels = selected ? configuredChannelModels(selected.runtime, channels.channels).map(item => item.channel) : [];
  const channelOptions = [...new Map(availableChannels.map(item => [item.id, item])).values()];
  const selectedChannel = draft.source.startsWith('channel:') ? draft.source.slice(8) : null;
  const models = [...new Set(draft.source === 'native' ? [selected?.model, catalog.value?.default_model, ...catalog.items.map(item => item.id)].filter((value): value is string => !!value)
    : selected ? configuredChannelModels(selected.runtime, channels.channels).filter(item => item.channel.id === selectedChannel).map(item => channelModelId(selected.runtime, item.model.id)) : [])];
  const addValid = !!selected && !!draft.source && identifier(draft.model_id.trim()) && Object.values(draft.prices).every(value => validUsd(value)) && (draft.source === 'native' || channelOptions.some(item => item.id === selectedChannel));
  const modelList = useId(); const needsReview = !!snapshot && !!base && snapshot.version !== base.version;
  const problem = useMemo(() => configuration ? configurationProblem(configuration) : null, [configuration]);
  const locked = disabled || command.locked || !active || !connected;
  const term = query.trim().toLocaleLowerCase();
  const prices = configuration?.prices.filter(item => !term || [item.key.model_id, item.key.runtime, instanceLabel(instances, item.key.instance_id), sourceLabel(channels.channels, item.key.channel_id)].join(' ').toLocaleLowerCase().includes(term)) ?? [];
  function change(next: UsagePricing) { if (locked) return; setConfiguration(next); setSaved(false); }
  function reset() { const current = snapshot ?? base; if (locked || !current) return; setBase(current); setConfiguration(current.configuration); setAdding(false); setDraft(blankPrice()); setSaved(false); command.clear(); }
  function addPrice() {
    if (!configuration || !selected || !addValid || locked) return;
    const item: UserUsagePrice = { key: { instance_id: selected.instance_id, runtime: selected.runtime, model_id: draft.model_id.trim(), channel_id: selectedChannel }, prices: { ...draft.prices } };
    if (configuration.prices.some(price => priceKey(price.key) === priceKey(item.key))) { setError(DUPLICATE_PRICE); return; }
    change({ ...configuration, prices: [...configuration.prices, item] }); setAdding(false); setDraft(blankPrice()); setError('');
  }
  function save() {
    if (locked || command.conflict || needsReview || !dirty || !base || !configuration || problem || priceDraftPresent) return;
    const body = { command_id: newId('command'), expected_version: base.version, configuration };
    command.execute(() => apiRef.current.setUsagePricing(projectId, body), next => { setSnapshot(next); setBase(next); setConfiguration(next.configuration); setSaved(true); onSaved?.(); });
  }
  return <section className="usage-pricing" aria-label="价格与在途预留" onKeyDown={event => { if (!event.nativeEvent.isComposing && event.keyCode !== 229 && event.key === 'Enter' && event.target instanceof HTMLInputElement) { event.preventDefault(); event.stopPropagation(); if (event.target.type === 'search') return; if (event.target.closest('.pricing-add')) addPrice(); else save(); } }}>
    <details open={open} onToggle={event => { if (command.locked && !event.currentTarget.open) event.currentTarget.open = true; setOpen(event.currentTarget.open); }}><summary>价格与在途预留 <small>{base ? `${base.configuration.prices.length} 项单价` : '按需设置'}</small></summary>
      <header><p>单价以 USD / 百万 tokens 保存，0 为已确认价格。</p><IconButton size="sm" label="刷新价格" icon={<RefreshCw size={16}/>} busy={loading} disabled={locked || loading} onClick={() => setRequest(value => value + 1)}/></header>
      {loading && !configuration && <InlineLoading>正在读取价格与预留…</InlineLoading>}{error && <ErrorNotice compact tone="error" role="alert" summary={error === DUPLICATE_PRICE ? error : '价格与预留没有载入，请重试。'} detail={error}/>}
      {!connected && <Notice compact tone="warning">连接恢复后可保存价格，当前填写保留。</Notice>}
      {configuration && <fieldset disabled={locked}>
        <div className="pricing-section-heading"><h4>模型单价</h4><Button size="sm" variant="quiet" icon={<Plus size={14}/>} disabled={configuration.prices.length >= 2000} onClick={() => setAdding(true)}>添加</Button></div>
        {configuration.prices.length > 8 && <label className="field pricing-search">查找已定价模型<input type="search" value={query} onChange={event => setQuery(event.target.value)} placeholder="模型、实例或来源"/></label>}
        {!configuration.prices.length && <p className="pricing-help">尚未设置模型单价。</p>}
        {!!configuration.prices.length && !prices.length && <p className="pricing-help">没有匹配的定价项。</p>}
        <div className="pricing-list">{prices.map(item => <details key={priceKey(item.key)} className="pricing-row"><summary><span><strong>{instanceLabel(instances, item.key.instance_id)} · {item.key.model_id}</strong><small>{runtimeLabel(item.key.runtime)} · {sourceLabel(channels.channels, item.key.channel_id)}</small></span><span className="pricing-rate-summary">输入 {item.prices.input_usd_per_million} · 输出 {item.prices.output_usd_per_million}</span></summary><div className="pricing-row-editor"><PriceFields value={item.prices} onChange={prices => change({ ...configuration, prices: configuration.prices.map(current => current === item ? { ...current, prices } : current) })}/><Button size="sm" variant="danger-quiet" icon={<X size={14}/>} onClick={() => change({ ...configuration, prices: configuration.prices.filter(current => current !== item) })}>移除这项单价</Button></div></details>)}</div>
        {adding && <section className="pricing-add" aria-label="填写模型单价"><label className="field">实例<select value={draft.instance_id} onChange={event => { const instance = instances.find(item => item.instance_id === event.target.value); setDraft(current => ({ ...current, instance_id: event.target.value, source: '', model_id: instance?.model ?? '' })); }}><option value="">选择一个实例…</option>{draft.instance_id && !selected && <option value={draft.instance_id}>原实例已不在当前列表</option>}{instances.map(item => <option key={item.instance_id} value={item.instance_id}>{item.label} · {runtimeLabel(item.runtime)}</option>)}</select></label>
          <label className="field">费用来源<select value={draft.source} disabled={!selected || locked} onChange={event => setDraft(current => ({ ...current, source: event.target.value, model_id: '' }))}><option value="">选择本机来源或工作台渠道…</option><option value="native">本机来源（无工作台渠道）</option>{channelOptions.map(channel => <option key={channel.id} value={`channel:${channel.id}`}>{channel.name}</option>)}</select></label>
          {channels.error && <ErrorNotice compact tone="warning" summary="渠道菜单暂未取得。" detail={channels.error}/>}
          <label className="field">原生模型 ID<input list={modelList} value={draft.model_id} disabled={!selected || !draft.source || locked} onChange={event => setDraft(current => ({ ...current, model_id: event.target.value }))} autoComplete="off" spellCheck={false} placeholder="选择或输入模型 ID"/></label><datalist id={modelList}>{models.map(model => <option key={model} value={model}/>)}</datalist>
          {draft.source === 'native' && catalog.error && <ErrorNotice compact tone="warning" summary="模型菜单暂未取得，可直接输入模型 ID。" detail={catalog.error}/>}
          <PriceFields value={draft.prices} onChange={prices => setDraft(current => ({ ...current, prices }))}/><div className="button-row"><Button size="sm" disabled={!addValid || locked} onClick={addPrice}>加入价格列表</Button><Button size="sm" variant="quiet" onClick={() => { setAdding(false); setDraft(blankPrice()); }}>取消填写</Button></div>
        </section>}
        <section className="pricing-reservations" aria-label="每轮在途预留"><h4>每轮在途预留</h4><p className="pricing-help">规则优先，其次实例，再用默认；预留占用费用预算。</p>
          <MoneyField label="默认每轮预留（USD）" value={configuration.reservations.default_usd} onChange={default_usd => change({ ...configuration, reservations: { ...configuration.reservations, default_usd } })}/>
          <h5>按实例</h5>{configuration.reservations.instances.map(item => <div className="pricing-reservation-row" key={item.instance_id}><span>{instanceLabel(instances, item.instance_id)}</span><MoneyField label={`${instanceLabel(instances, item.instance_id)} 每轮预留 USD`} hiddenLabel value={item.amount_usd} onChange={amount_usd => change({ ...configuration, reservations: { ...configuration.reservations, instances: configuration.reservations.instances.map(current => current === item ? { ...current, amount_usd } : current) } })}/><IconButton size="sm" label={`移除 ${instanceLabel(instances, item.instance_id)} 的预留`} icon={<X size={16}/>} onClick={() => change({ ...configuration, reservations: { ...configuration.reservations, instances: configuration.reservations.instances.filter(current => current !== item) } })}/></div>)}
          {instances.some(instance => !configuration.reservations.instances.some(item => item.instance_id === instance.instance_id)) && configuration.reservations.instances.length < 256 && <select className="select" aria-label="添加实例预留" value="" onChange={event => { if (event.target.value) change({ ...configuration, reservations: { ...configuration.reservations, instances: [...configuration.reservations.instances, { instance_id: event.target.value, amount_usd: configuration.reservations.default_usd }] } }); }}><option value="">为一个实例设置每轮预留…</option>{instances.filter(instance => !configuration.reservations.instances.some(item => item.instance_id === instance.instance_id)).map(instance => <option key={instance.instance_id} value={instance.instance_id}>{instance.label}</option>)}</select>}
          <h5>按派工规则</h5>{configuration.reservations.rules.map(item => <div className="pricing-reservation-row" key={ruleKey(item.rule_ref)}><span>{ruleLabel(rules, item.rule_ref)}</span><MoneyField label={`${ruleLabel(rules, item.rule_ref)} 每轮预留 USD`} hiddenLabel value={item.amount_usd} onChange={amount_usd => change({ ...configuration, reservations: { ...configuration.reservations, rules: configuration.reservations.rules.map(current => current === item ? { ...current, amount_usd } : current) } })}/><IconButton size="sm" label={`移除 ${ruleLabel(rules, item.rule_ref)} 的预留`} icon={<X size={16}/>} onClick={() => change({ ...configuration, reservations: { ...configuration.reservations, rules: configuration.reservations.rules.filter(current => current !== item) } })}/></div>)}
          {rulesError && <ErrorNotice compact tone="warning" summary="派工规则暂未取得。" detail={rulesError}/>}
          {rules.some(rule => !configuration.reservations.rules.some(item => ruleKey(item.rule_ref) === ruleKey(rule))) && configuration.reservations.rules.length < 256 && <select className="select" aria-label="添加派工规则预留" value="" onChange={event => { const rule = rules.find(item => ruleKey(item) === event.target.value); if (rule) change({ ...configuration, reservations: { ...configuration.reservations, rules: [...configuration.reservations.rules, { rule_ref: { rule_id: rule.rule_id, version: rule.version }, amount_usd: configuration.reservations.default_usd }] } }); }}><option value="">为一项规则版本设置每轮预留…</option>{rules.filter(rule => !configuration.reservations.rules.some(item => ruleKey(item.rule_ref) === ruleKey(rule))).map(rule => <option key={ruleKey(rule)} value={ruleKey(rule)}>{rule.definition.name} · v{rule.version}</option>)}</select>}
        </section>
      </fieldset>}
      {dirty && problem && <Notice compact tone="warning" role="alert">{problem}</Notice>}
      {priceDraftPresent && <p className="pricing-help">先将填写加入列表或取消填写，再保存。</p>}
      <p className="pricing-help">新轮次按预留规则登记，已有运行的单价与预留沿用原版本。</p>
      <CommandNotice command={command} connected={active && connected} onReview={async () => { setSnapshot(await apiRef.current.usagePricing(projectId)); }}/><CommandAuthentication error={command.error}/>
      {needsReview && snapshot && <Notice compact tone="warning"><p>价格与预留已被更新，请核对当前保存内容。</p><details className="pricing-conflict"><summary>查看当前设置 · v{snapshot.version}</summary><PricingRead value={snapshot.configuration} instances={instances} channels={channels.channels} rules={rules}/></details><Button size="sm" variant="quiet" disabled={locked} onClick={() => { setBase(snapshot); command.clear(); }}>采用我的填写</Button></Notice>}
      <footer>{(dirty || priceDraftPresent) && <Button size="sm" variant="quiet" disabled={locked || !base} onClick={reset}>还原</Button>}<Button size="sm" disabled={locked || command.conflict || needsReview || !dirty || !!problem || priceDraftPresent} busy={command.busy} onClick={save}>保存价格</Button>{saved && <span role="status">已保存 · v{base?.version}</span>}</footer>
    </details>
  </section>;
}

function MoneyField({ label, value, onChange, hiddenLabel = false }: { label: string; value: string; onChange: (value: string) => void; hiddenLabel?: boolean }) {
  return <label className="field pricing-money-field"><span className={hiddenLabel ? 'sr-only' : undefined}>{label}</span><input inputMode="decimal" maxLength={40} value={value} aria-invalid={!validUsd(value) || undefined} onChange={event => onChange(event.target.value)} placeholder="填写 USD 数值"/></label>;
}
function PriceFields({ value, onChange }: { value: UsageTokenPrices; onChange: (value: UsageTokenPrices) => void }) {
  return <div className="pricing-price-fields" aria-label="单价：USD / 百万 tokens">{PRICE_FIELDS.map(field => <MoneyField key={field.key} label={`${field.label}（USD / 百万 tokens）`} value={value[field.key]} onChange={text => onChange({ ...value, [field.key]: text })}/>)}</div>;
}
function PricingRead({ value, instances, channels, rules }: { value: UsagePricing; instances: AgentInstance[]; channels: ChannelView[]; rules: DispatchRule[] }) {
  return <div className="pricing-read"><ul>{value.prices.map(item => <li key={priceKey(item.key)}><strong>{instanceLabel(instances, item.key.instance_id)} · {item.key.model_id}</strong><span>{runtimeLabel(item.key.runtime)} · {sourceLabel(channels, item.key.channel_id)}</span><p>{PRICE_FIELDS.map(field => `${field.label} ${item.prices[field.key]}`).join(' · ')} USD / 百万 tokens</p></li>)}</ul><p>默认每轮预留：{value.reservations.default_usd} USD</p>{value.reservations.instances.map(item => <p key={item.instance_id}>{instanceLabel(instances, item.instance_id)}：{item.amount_usd} USD</p>)}{value.reservations.rules.map(item => <p key={ruleKey(item.rule_ref)}>{ruleLabel(rules, item.rule_ref)}：{item.amount_usd} USD</p>)}</div>;
}
