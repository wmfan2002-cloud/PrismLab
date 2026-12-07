import { useId, useRef, useState, type KeyboardEvent } from 'react';
import { Check, ChevronDown, Search } from 'lucide-react';
import { Modal } from '../ui';
import AgentAvatar from './AgentAvatar';

export type AgentSelectOption = { id: string; name: string; runtime?: string; detail?: string; disabled?: boolean; unavailableReason?: string; group?: string; deferred?: boolean };

/** A controlled choice: searching/highlighting never changes the value or starts an Agent. */
export default function AgentCombobox({ label, options, value, onChange, disabled = false, placeholder = '请选择', searchLabel = '搜索名称、运行时或模型', showSelectedDetail = true, triggerProps }: {
  label: string; options: AgentSelectOption[]; value: string; onChange: (value: string) => void; disabled?: boolean; placeholder?: string; searchLabel?: string; showSelectedDetail?: boolean;
  triggerProps?: { 'aria-invalid'?: boolean; 'aria-describedby'?: string; 'data-unmapped'?: boolean };
}) {
  const id = useId(); const trigger = useRef<HTMLButtonElement>(null); const list = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false); const [query, setQuery] = useState(''); const [showOther, setShowOther] = useState(false); const composing = useRef(false);
  const selected = options.find(option => option.id === value);
  const needle = query.trim().toLocaleLowerCase();
  const other = options.filter(option => option.deferred && option.id !== value);
  const hasPrimary = options.some(option => !option.deferred && !option.disabled);
  const matches = options.filter(option => (!option.deferred || option.id === value || showOther || !hasPrimary || needle) && [option.name, option.runtime, option.detail, option.unavailableReason].some(text => text?.toLocaleLowerCase().includes(needle)));
  const groups = [...new Set(matches.map(option => option.group ?? ''))];
  function choose(option: AgentSelectOption) { if (disabled || option.disabled) return; onChange(option.id); setOpen(false); }
  function tab(event: KeyboardEvent) {
    if (!open || event.key !== 'Tab') return;
    const dialog = list.current?.closest('[role="dialog"]');
    if (!dialog?.contains(event.target as Node)) return;
    // Options use arrow-key focus, not Tab stops. Cycle the actual Tab stops in this choice dialog.
    const controls = [...dialog.querySelectorAll<HTMLElement>('button:not(:disabled), input:not(:disabled)')].filter(control => control.tabIndex >= 0);
    const index = controls.indexOf(document.activeElement as HTMLElement);
    const next = event.shiftKey ? index <= 0 ? controls.length - 1 : index - 1 : (index + 1) % controls.length;
    event.preventDefault(); event.stopPropagation(); controls[next]?.focus();
  }
  function key(event: KeyboardEvent, search = false) {
    if (event.nativeEvent.isComposing || composing.current || event.keyCode === 229) { if (['Enter', 'Escape'].includes(event.key)) { event.preventDefault(); event.stopPropagation(); } return; }
    const candidates = [...list.current?.querySelectorAll<HTMLButtonElement>('[role="option"]:not(:disabled)') ?? []];
    if (search && event.key === 'Enter') { event.preventDefault(); event.stopPropagation(); return; }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    if (search && ['Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const index = candidates.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? candidates.length - 1 : event.key === 'ArrowDown' ? (index + 1) % candidates.length : index <= 0 ? candidates.length - 1 : index - 1;
    candidates[next]?.focus();
  }
  return <div className="agent-combobox" onKeyDownCapture={tab}>
    <label id={`${id}-label`} htmlFor={`${id}-trigger`}>{label}</label>
    <button id={`${id}-trigger`} ref={trigger} type="button" role="combobox" aria-labelledby={`${id}-label`} aria-controls={`${id}-list`} aria-expanded={open && !disabled} aria-haspopup="listbox" value={value} data-value={value} {...triggerProps} disabled={disabled} onClick={() => { setQuery(''); setOpen(true); }} onKeyDown={event => { if (['ArrowDown', 'ArrowUp'].includes(event.key) && !disabled) { event.preventDefault(); setQuery(''); setOpen(true); } }} className="agent-combobox-trigger">
      <AgentAvatar runtime={selected?.runtime}/><span><strong>{selected?.name ?? (value || placeholder)}</strong>{showSelectedDetail && selected?.detail && <small>{selected.detail}</small>}</span><ChevronDown size={15} aria-hidden/>
    </button>
    {open && !disabled && <Modal title={label} onClose={() => setOpen(false)} anchor={trigger.current} anchorMinHeight={matches.length >= 6 ? 520 : undefined} trackWork={false} className="agent-select-popover">
      <div className="agent-select-body" onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}>
        <label className="agent-select-search"><Search size={16} aria-hidden/><span className="sr-only">{searchLabel}</span><input type="search" data-autofocus value={query} placeholder="搜索助手、运行时或模型" onChange={event => setQuery(event.target.value)} onKeyDown={event => key(event, true)}/></label>
        <div id={`${id}-list`} ref={list} role="listbox" aria-label={label} className="agent-select-list" onKeyDown={event => key(event)}>
          {groups.map(group => <div key={group} role="group" aria-label={group || undefined}>{group && <h3>{group}</h3>}{matches.filter(option => (option.group ?? '') === group).map(option => <button type="button" role="option" tabIndex={-1} key={option.id} data-value={option.id} aria-selected={option.id === value} aria-description={option.unavailableReason} disabled={option.disabled} title={option.unavailableReason} className="agent-select-option" onClick={() => choose(option)}>
            <AgentAvatar runtime={option.runtime}/><span><strong>{option.name}</strong>{(option.unavailableReason || option.detail) && <small>{[option.detail, option.unavailableReason].filter(Boolean).join(' · ')}</small>}</span>{option.id === value && <Check size={16} aria-hidden/>}
          </button>)}</div>)}
          {!matches.length && <p className="agent-select-empty">{needle ? '没有匹配项，试试名称或运行时。' : '暂无可选择项。'}</p>}
        </div>
        {!needle && hasPrimary && other.length > 0 && <button type="button" className="choice-disclosure" aria-expanded={showOther} onClick={() => setShowOther(value => !value)}><ChevronDown size={14}/>{showOther ? '收起其他 Agent' : `其他 Agent · ${other.length}`}</button>}
        <p className="agent-select-keyboard">↑ ↓ 浏览 · Enter 选择 · Esc 返回</p>
      </div>
    </Modal>}
  </div>;
}
