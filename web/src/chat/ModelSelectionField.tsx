import { useEffect, useId, useRef, useState, type KeyboardEvent } from 'react';
import { Check, ChevronDown, LoaderCircle, Search, X } from 'lucide-react';
import ModelBrandIcon, { resolveModelBrand } from './ModelBrandIcon';
import { Button, ErrorDetail, Modal, TextButton } from '../ui';
import { PRESERVED_MODEL_HINT } from './labels';
import type { AgentInstance, RuntimeOption } from './types';
import { AMP_MODE_HINT, modelDefault, modelTerm } from './runtimeModel';
import { composingKey, navigateChoices } from './ComposerSelectors';
import type { ApiClient } from '../api';
import { nativeModelMetadataText, useNativeModels } from './nativeModels';

type ModelPanel = { runtime?: string; view: 'list' | 'custom'; query: string; custom: string };

/** Searching and custom entry are local drafts; only an explicit choice changes the parent's model. */
export default function ModelSelectionField({ value, onChange, choices, disabled = false, modelAllowed = true, autoFocus = false, modelResume, runtime, label, onConfirm, api, projectId, connected = true, instance, mode = 'native', choiceLabels }: {
  value: string; onChange: (value: string) => void; choices: string[];
  disabled?: boolean; modelAllowed?: boolean; autoFocus?: boolean; modelResume?: RuntimeOption['model_resume']; runtime?: string;
  label?: string; onConfirm?: () => void;
  api?: ApiClient; projectId?: string; connected?: boolean;
  instance?: Pick<AgentInstance, 'instance_id' | 'version'> & { configured_model?: string | null };
  /** List mode admits only the supplied choices, without native discovery or custom input. */
  mode?: 'native' | 'list'; choiceLabels?: Readonly<Record<string, string>>;
}) {
  const [panel, setPanel] = useState<ModelPanel | null>(null);
  const trigger = useRef<HTMLButtonElement>(null); const search = useRef<HTMLInputElement>(null);
  const customInput = useRef<HTMLInputElement>(null); const list = useRef<HTMLDivElement>(null);
  const composing = useRef(false); const id = useId();
  const listOnly = mode === 'list';
  const selected = value.trim(); const term = modelTerm(runtime); const fieldLabel = label ?? `${term}名称`;
  const native = useNativeModels(listOnly ? undefined : api, projectId, runtime, connected, undefined, instance);
  const labels = new Map([...native.items.map(item => [item.id, item.label] as const), ...Object.entries(choiceLabels ?? {})]);
  const resolvedDefault = native.value?.default_model?.trim() || instance?.configured_model?.trim() || null;
  const defaultDisplayLabel = resolvedDefault ? (labels.get(resolvedDefault) || resolvedDefault) : modelDefault(runtime);
  const saved = [...new Set(listOnly ? choices.filter(Boolean) : [...native.items.map(item => item.id), ...choices.filter(Boolean), ...(selected ? [selected] : [])])];
  const unavailable = listOnly && !!selected && !saved.includes(selected);
  const open = !!panel && panel.runtime === runtime && !disabled;
  const custom = open && panel?.view === 'custom' && modelAllowed && !listOnly;
  const query = open ? panel?.query ?? '' : ''; const customValue = open ? panel?.custom ?? '' : '';
  const needle = query.trim().toLocaleLowerCase();
  const matches = modelAllowed ? saved.filter(model => `${model} ${labels.get(model) ?? ''}`.toLocaleLowerCase().includes(needle)) : [];
  const selectedLabel = unavailable ? '所选模型已移除' : selected ? labels.get(selected) || selected : listOnly ? saved.length ? '请选择模型' : '暂无可选模型' : defaultDisplayLabel;
  const brandModel = (modelId?: string | null) => {
    if (!modelId) return null;
    return resolveModelBrand(modelId) ? modelId : (labels.get(modelId) ?? modelId);
  };
  const choiceRevision = JSON.stringify(saved);

  // Runtime-specific selections remain controlled by the parent; only transient search state is discarded.
  useEffect(() => { setPanel(null); composing.current = false; }, [runtime, disabled, mode]);
  useEffect(() => { if (open) (custom ? customInput.current : search.current)?.focus(); }, [open, custom]);
  useEffect(() => {
    if (open && !custom && document.activeElement === document.body) search.current?.focus();
  }, [open, custom, choiceRevision]);
  function openPanel() { if (!disabled) setPanel({ runtime, view: 'list', query: '', custom: '' }); }
  function closePanel() { setPanel(null); composing.current = false; }
  function choose(model: string) {
    if (disabled || (model !== '' && !modelAllowed) || (listOnly && !saved.includes(model))) return;
    onChange(model); closePanel();
  }
  function adoptCustom() { if (customValue.trim()) choose(customValue.trim()); }
  function captureKey(event: KeyboardEvent<HTMLDivElement>) {
    if (composingKey(event, composing.current)) return;
    if (!open || event.key !== 'Tab') return;
    const dialog = list.current?.closest('[role="dialog"]') ?? customInput.current?.closest('[role="dialog"]');
    if (!dialog?.contains(event.target as Node)) return;
    // Arrow-key options are not Tab stops; keep the shared modal's trap on this popup's actual controls.
    const controls = [...dialog.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)')].filter(control => control.tabIndex >= 0);
    const index = controls.indexOf(document.activeElement as HTMLElement);
    const next = event.shiftKey ? index <= 0 ? controls.length - 1 : index - 1 : (index + 1) % controls.length;
    event.preventDefault(); event.stopPropagation(); controls[next]?.focus();
  }
  function triggerKey(event: KeyboardEvent<HTMLButtonElement>) {
    if (disabled || composingKey(event, composing.current)) return;
    if (event.key === 'Enter' && (event.ctrlKey || event.metaKey) && onConfirm) {
      event.preventDefault(); event.stopPropagation();
      if (listOnly ? modelAllowed && saved.includes(selected) : modelAllowed || !selected) onConfirm();
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault(); openPanel();
    }
  }
  function searchKey(event: KeyboardEvent<HTMLInputElement>) {
    if (composingKey(event, composing.current)) return;
    if (event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); return; }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    const options = [...list.current?.querySelectorAll<HTMLButtonElement>(needle ? '[data-model-option]' : '[role="option"]') ?? []];
    event.preventDefault();
    const next = event.key === 'ArrowUp' ? options.at(-1) : options.find(option => option.getAttribute('aria-selected') === 'true') ?? options[0];
    next?.focus();
  }

  return <div className={`model-selection-field model-field${listOnly ? ' model-field-list-only' : ''}`} onKeyDownCapture={captureKey} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}>
    <label id={`${id}-label`} htmlFor={`${id}-trigger`}>{fieldLabel}</label>
    <button ref={trigger} id={`${id}-trigger`} type="button" role="combobox" aria-labelledby={`${id}-label ${id}-selection`} aria-controls={open && !custom ? `${id}-list` : undefined} aria-expanded={open} aria-haspopup="listbox" aria-invalid={unavailable || undefined} aria-keyshortcuts={onConfirm ? 'Control+Enter Meta+Enter' : undefined} data-autofocus={autoFocus && !disabled || undefined} className="model-field-trigger" disabled={disabled} onClick={openPanel} onKeyDown={triggerKey} title={selected && selectedLabel !== selected ? `${selectedLabel} · ${selected}` : selectedLabel}>
      <ModelBrandIcon model={brandModel(selected || resolvedDefault)} size={15}/><span id={`${id}-selection`}><strong>{selectedLabel}</strong>{selected && selectedLabel !== selected && <small>{selected}</small>}</span>{native.loading && !native.value ? <LoaderCircle size={14} className="spin" aria-label="正在读取模型"/> : <ChevronDown size={14} aria-hidden/>}
    </button>
    {!listOnly && runtime === 'amp' && <p className="choice-help">{AMP_MODE_HINT}</p>}
    {!listOnly && modelResume === 'preserve' && <p className="choice-help">{PRESERVED_MODEL_HINT}</p>}
    {!listOnly && !modelAllowed && <p className="choice-help">此 Agent 当前使用 {defaultDisplayLabel}{selected ? '；打开选择可清除已有覆盖值。' : '。'}</p>}
    {open && <Modal title={custom ? `自定义${term}` : `选择${term}`} onClose={closePanel} anchor={trigger.current} restoreFocusTo={trigger.current} anchorMinHeight={custom ? 260 : listOnly ? Math.min(400, 120 + matches.length * 48) : 400} trackWork={false} className="model-field-popover">
      {custom ? <div className="model-field-custom">
        <label className="field" htmlFor={`${id}-custom`}>{term} ID<input ref={customInput} id={`${id}-custom`} data-autofocus value={customValue} onChange={event => setPanel(current => current && { ...current, custom: event.target.value })} onKeyDown={event => { if (composingKey(event, composing.current)) return; if (event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); adoptCustom(); } }} maxLength={512} placeholder={runtime === 'amp' ? '例如 medium、high' : '输入完整模型 ID'} spellCheck={false} autoComplete="off"/></label>
        <div className="model-field-actions"><Button variant="quiet" onClick={() => setPanel(current => current && { ...current, view: 'list' })}>返回列表</Button><Button variant="primary" disabled={!customValue.trim()} onClick={adoptCustom}>采用此{term}</Button></div>
      </div> : <div className="model-field-options">
        {modelAllowed && <div className="model-field-search"><Search size={16} aria-hidden/><input ref={search} data-autofocus aria-label={`搜索${term}`} aria-controls={`${id}-list`} type="search" value={query} onChange={event => setPanel(current => current && { ...current, query: event.target.value })} onKeyDown={searchKey} maxLength={512} placeholder={`搜索${term}名称或 ID`} spellCheck={false} autoComplete="off"/>{query && <button type="button" className="model-field-clear" aria-label="清除搜索" onClick={() => { setPanel(current => current && { ...current, query: '' }); search.current?.focus(); }}><X size={16} aria-hidden/></button>}</div>}
        <div ref={list} id={`${id}-list`} role="listbox" aria-label={`可选${term}`} className="model-field-list" onKeyDown={event => { if (!composingKey(event, composing.current)) navigateChoices(event, search.current); }}>
          {!listOnly && <button type="button" role="option" tabIndex={-1} data-autofocus={!modelAllowed || undefined} className="model-field-option model-field-native" aria-selected={!selected} onClick={() => choose('')}><ModelBrandIcon model={brandModel(resolvedDefault)} size={15}/><span><strong>{defaultDisplayLabel}</strong>{resolvedDefault && <small>{resolvedDefault !== defaultDisplayLabel ? `${resolvedDefault} · 本机默认` : '本机默认'}</small>}</span>{!selected && <Check size={16} aria-hidden/>}</button>}
          {matches.map(model => { const metadata = native.items.find(item => item.id === model)?.metadata; const text = nativeModelMetadataText(metadata); return <button key={model} type="button" role="option" data-model-option tabIndex={-1} className="model-field-option" aria-selected={selected === model} onClick={() => choose(model)}><ModelBrandIcon model={brandModel(model)} size={15}/><span><strong title={model}>{labels.get(model) || model}</strong>{labels.get(model) && labels.get(model) !== model && <small>{model}</small>}{text && <small className="native-model-metadata">{text}</small>}</span>{selected === model && <Check size={16} aria-hidden/>}</button>; })}
        </div>
        {modelAllowed && !matches.length && <p className="model-field-empty" role="status">{listOnly ? needle ? '没有匹配的模型。' : '此渠道暂无可选模型。' : native.loading && !saved.length ? '正在读取模型…' : needle ? `没有匹配的${term}。` : `暂无已配置${term}。`}</p>}
        {native.error && <><p className="model-field-status" role="status">模型列表没有载入，请重试。<TextButton disabled={!connected || native.loading} onClick={native.reload}>重新读取</TextButton></p><ErrorDetail text={native.error} className="model-field-error-detail"/></>}
        {modelAllowed && !listOnly && <div className="model-field-footer"><TextButton onClick={() => setPanel(current => current && { ...current, view: 'custom', custom: current.custom || current.query.trim() })}>自定义{term} ID</TextButton><span>↑ ↓ 浏览 · Enter 选择</span></div>}
      </div>}
    </Modal>}
  </div>;
}
