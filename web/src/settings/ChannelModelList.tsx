import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { Search, SlidersHorizontal, Star, Trash2, X, Zap } from 'lucide-react';
import ModelBrandIcon from '../chat/ModelBrandIcon';
import { Button, IconButton } from '../ui';
import { composingKey } from '../chat/ComposerSelectors';
import { EFFORT_LEVELS } from './channelModels';
import type { ChannelModel } from './types';

/** Lists longer than this get a search box and a pinned default-model summary; shorter lists show every row at once. */
const SEARCHABLE_AFTER = 8;

type EffortMode = 'auto' | 'custom' | 'disabled';

function effortModeOf(model: ChannelModel): EffortMode {
  if (model.reasoning_disabled) return 'disabled';
  if (model.custom_efforts && model.custom_efforts.length > 0) return 'custom';
  return 'auto';
}

export function ModelCapabilityBadges({ model }: { model: ChannelModel }) {
  const fastActive = model.fast_offered === true || (model.fast_offered === undefined && model.fast_mode === true);
  const customEfforts = !model.reasoning_disabled && model.custom_efforts?.length ? model.custom_efforts : null;
  const upstreamEfforts = !model.reasoning_disabled && !customEfforts && model.reasoning_efforts?.length ? model.reasoning_efforts : null;
  const hasAny = Boolean(model.reasoning_disabled || customEfforts || upstreamEfforts || model.reasoning || fastActive);
  if (!hasAny) return null;

  return (
    <span className="channel-model-caps">
      {model.reasoning_disabled ? (
        <span className="channel-model-cap-pill" data-kind="disabled" title="已关闭推理">关闭推理</span>
      ) : customEfforts ? (
        <span className="channel-model-cap-pill" data-kind="custom" title={`自定义思考档位：${customEfforts.join(' / ')}`}>
          {customEfforts.join(' · ')}
        </span>
      ) : upstreamEfforts ? (
        <span className="channel-model-cap-pill" title={`上游思考档位：${upstreamEfforts.join(' / ')}`}>
          {upstreamEfforts.join(' · ')}
        </span>
      ) : model.reasoning ? (
        <span className="channel-model-cap-pill" title="支持思考推理">推理</span>
      ) : null}
      {fastActive && (
        <span
          className="channel-model-cap-pill"
          data-kind="fast"
          title={model.fast_offered === true ? '已启用 Fast 快速档' : '上游支持 Fast 快速档'}
        >
          <Zap size={10} aria-hidden="true" />
          Fast
        </span>
      )}
    </span>
  );
}

/** Search is only a view of the full ordered draft; selection, capability editing and removal are explicit actions. */
export default function ChannelModelList({ models, defaultModel, disabled = false, onDefaultChange, onRemove, onUpdateModel, reveal }: {
  models: ChannelModel[]; defaultModel: string | null; disabled?: boolean;
  onDefaultChange?: (id: string) => void;
  onRemove?: (id: string) => void;
  onUpdateModel?: (id: string, patch: Partial<ChannelModel>) => void;
  reveal?: { id: string; request: number };
}) {
  const [query, setQuery] = useState(''); const search = useRef<HTMLInputElement>(null); const list = useRef<HTMLUListElement>(null); const composing = useRef(false);
  const groupId = useId();
  const [focusId, setFocusId] = useState<string | null>(null);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const searchable = models.length > SEARCHABLE_AFTER;
  // A query typed while the list was long must not keep filtering once the search box is gone.
  const needle = searchable ? query.trim().toLocaleLowerCase() : '';
  const shown = models.filter(model => `${model.id} ${model.label ?? ''}`.toLocaleLowerCase().includes(needle));
  const current = models.find(model => model.id === defaultModel);
  const missingDefault = !!defaultModel && !current;
  useLayoutEffect(() => { if (reveal) { setQuery(''); setFocusId(reveal.id); } }, [reveal?.id, reveal?.request]);
  useEffect(() => {
    if (!focusId || !list.current) return;
    const row = [...list.current.querySelectorAll<HTMLLIElement>('[data-channel-model]')].find(item => item.dataset.channelModel === focusId);
    if (!row) return;
    list.current.scrollTop += row.getBoundingClientRect().top - list.current.getBoundingClientRect().top;
    (row.querySelector<HTMLElement>('input:not(:disabled)') ?? row).focus({ preventScroll: true }); setFocusId(null);
  }, [focusId, query, models]);
  function locateDefault() { if (defaultModel && current) { setQuery(''); setFocusId(defaultModel); } }
  function clear() { setQuery(''); search.current?.focus(); }
  function remove(id: string) {
    const index = shown.findIndex(model => model.id === id); const next = shown[index + 1] ?? shown[index - 1];
    if (expandedId === id) setExpandedId(null);
    onRemove?.(id); if (next) setFocusId(next.id); else search.current?.focus();
  }
  function setEffortMode(model: ChannelModel, mode: EffortMode) {
    if (!onUpdateModel) return;
    if (mode === 'auto') {
      onUpdateModel(model.id, { reasoning_disabled: undefined, custom_efforts: undefined });
    } else if (mode === 'disabled') {
      onUpdateModel(model.id, { reasoning_disabled: true, custom_efforts: undefined });
    } else {
      const seed = model.custom_efforts?.length
        ? model.custom_efforts
        : model.reasoning_efforts?.length
          ? [...model.reasoning_efforts]
          : ['low', 'medium', 'high'];
      onUpdateModel(model.id, { reasoning_disabled: false, custom_efforts: seed });
    }
  }
  function toggleEffortLevel(model: ChannelModel, level: string) {
    if (!onUpdateModel) return;
    const currentSet = new Set(model.custom_efforts ?? []);
    if (currentSet.has(level)) currentSet.delete(level);
    else currentSet.add(level);
    const ordered = EFFORT_LEVELS.filter(item => currentSet.has(item));
    const extras = [...currentSet].filter(item => !(EFFORT_LEVELS as readonly string[]).includes(item));
    const next = [...ordered, ...extras];
    if (!next.length) {
      onUpdateModel(model.id, { reasoning_disabled: undefined, custom_efforts: undefined });
    } else {
      onUpdateModel(model.id, { reasoning_disabled: false, custom_efforts: next });
    }
  }

  return <div className="channel-model-browser">
    {(searchable || missingDefault) && <div className="channel-model-summary"><Star size={14} aria-hidden/><span><small>默认模型</small><strong title={defaultModel ?? undefined}>{current?.label || defaultModel || '未选择'}</strong>{missingDefault && <small className="channel-model-missing">不在列表中</small>}</span>{current && <Button size="sm" variant="quiet" onClick={locateDefault}>定位</Button>}</div>}
    {models.length > 0 && <>
      {searchable && <div className="channel-model-search-row"><label className="channel-model-search"><Search size={14} aria-hidden/><span className="sr-only">搜索渠道模型</span><input ref={search} type="search" value={query} placeholder="搜索模型 ID 或名称" onChange={event => setQuery(event.target.value)} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={event => { if (composingKey(event, composing.current)) return; if (event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); } }}/>{query && <IconButton label="清空模型搜索" size="sm" icon={<X size={16}/>} onClick={clear}/>}</label><span role="status">{needle ? `${shown.length} / ${models.length}` : `${models.length} 个`}</span></div>}
      <ul ref={list} className="channel-model-items" aria-label="渠道模型列表">{shown.map(model => {
        const isExpanded = Boolean(onUpdateModel && expandedId === model.id);
        const mode = effortModeOf(model);
        const fastChecked = model.fast_offered ?? model.fast_mode ?? false;
        const upstreamParts = [
          model.reasoning_efforts?.length ? `思考：${model.reasoning_efforts.join(' · ')}` : model.reasoning ? '支持推理' : null,
          model.fast_mode ? '支持 Fast' : null,
        ].filter(Boolean);
        return <li key={model.id} data-channel-model={model.id} data-default={defaultModel === model.id || undefined} tabIndex={-1}>
          <div className="channel-model-row-main">
            {onDefaultChange ? <label className="channel-model-choice"><input type="radio" name={`${groupId}-default`} aria-label={`设为默认模型 ${model.id}`} checked={defaultModel === model.id} disabled={disabled} onChange={() => onDefaultChange(model.id)}/><ModelName model={model}/></label> : <ModelName model={model}/>}
            {defaultModel === model.id && <span className="channel-default-model"><Star size={12} aria-hidden/>默认</span>}
            {(onUpdateModel || onRemove) && (
              <div className="channel-model-row-actions">
                {onUpdateModel && (
                  <IconButton
                    label={`配置模型能力 ${model.id}`}
                    size="sm"
                    icon={<SlidersHorizontal size={14}/>}
                    aria-expanded={isExpanded}
                    disabled={disabled}
                    onClick={() => setExpandedId(cur => (cur === model.id ? null : model.id))}
                  />
                )}
                {onRemove && <IconButton label={`移除模型 ${model.id}`} size="sm" icon={<Trash2 size={16}/>} disabled={disabled} onClick={() => remove(model.id)}/>}
              </div>
            )}
          </div>
          {isExpanded && onUpdateModel && (
            <div className="channel-model-editor" aria-label={`配置模型 ${model.id} 思考与速度`}>
              <div className="channel-model-editor-row">
                <span className="channel-model-editor-label">思考档位</span>
                <div className="channel-model-mode-group" role="group" aria-label={`${model.id} 思考模式`}>
                  <button type="button" aria-pressed={mode === 'auto'} disabled={disabled} onClick={() => setEffortMode(model, 'auto')}>
                    跟随上游自动
                  </button>
                  <button type="button" aria-pressed={mode === 'custom'} disabled={disabled} onClick={() => setEffortMode(model, 'custom')}>
                    自定义档位
                  </button>
                  <button type="button" aria-pressed={mode === 'disabled'} disabled={disabled} onClick={() => setEffortMode(model, 'disabled')}>
                    关闭推理
                  </button>
                </div>
              </div>
              {mode === 'custom' && (
                <div className="channel-model-effort-chips" role="group" aria-label={`${model.id} 自定义思考档位`}>
                  {EFFORT_LEVELS.map(level => {
                    const selected = Boolean(model.custom_efforts?.includes(level));
                    return (
                      <button
                        key={level}
                        type="button"
                        className="channel-model-effort-chip"
                        aria-pressed={selected}
                        disabled={disabled}
                        onClick={() => toggleEffortLevel(model, level)}
                      >
                        {level}
                      </button>
                    );
                  })}
                </div>
              )}
              <div className="channel-model-editor-row">
                <label className="channel-model-fast-toggle">
                  <input
                    type="checkbox"
                    checked={fastChecked}
                    disabled={disabled}
                    onChange={event => onUpdateModel(model.id, { fast_offered: event.target.checked })}
                  />
                  <span>支持 Fast 快速档</span>
                </label>
                {upstreamParts.length > 0 && (
                  <p className="channel-model-editor-hint">上游返回：{upstreamParts.join(' · ')}</p>
                )}
              </div>
            </div>
          )}
        </li>;
      })}</ul>
      {!shown.length && <div className="channel-model-empty"><span>没有匹配的模型。</span><Button size="sm" variant="quiet" onClick={clear}>清空搜索</Button></div>}
    </>}
  </div>;
}

function ModelName({ model }: { model: ChannelModel }) {
  return (
    <span className="channel-model-name">
      <ModelBrandIcon model={model.id} size={13} className="channel-model-brand-icon" />
      <strong>{model.label || model.id}</strong>
      {model.label && model.label !== model.id && <code>{model.id}</code>}
      <ModelCapabilityBadges model={model} />
    </span>
  );
}
