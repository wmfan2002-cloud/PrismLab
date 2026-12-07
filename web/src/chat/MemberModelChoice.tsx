import { useRef, useState } from 'react';
import { Check, ListChecks, LoaderCircle, Lock, RefreshCw, TriangleAlert } from 'lucide-react';
import { newId, type ApiClient } from '../api';
import { ErrorDetail, IconButton, Modal, errorDetail } from '../ui';
import { isNativeRuntime } from './labels';
import { useNativeModels } from './nativeModels';
import { runtimeAllowsModel } from './runtimeModel';
import type { ModelChoice, Team, TeamMember } from './types';

/** The roster's short note on a member's per-task model choice; null when it is off. */
export function modelChoiceNote(choice: ModelChoice | undefined): string | null {
  if (!choice) return null;
  return choice.all_configured ? '按任务选模型 · 全部已配置' : `按任务选模型 · ${choice.models?.length ?? 0} 个`;
}

const sameModels = (a: string[], b: string[]) => a.length === b.length && a.every(model => b.includes(model));

/**
 * Off by default: every task uses the member's own model and thinking level. Ticking some of its models, or every
 * configured model, lets the project assistant pick one (with a thinking level) for a single task; Lab refuses
 * anything outside the ticked set. Runs already started keep their model.
 */
export default function MemberModelChoice({ api, projectId, member, connected, onSaved }: {
  api: ApiClient; projectId: string; member: TeamMember; connected: boolean; onSaved: (team: Team) => void;
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  return <>
    <IconButton ref={trigger} size="xs" label={`${member.label}：按任务选模型`} title="按任务选模型"
      icon={<ListChecks size={14}/>} aria-pressed={!!member.model_choice} aria-haspopup="dialog" disabled={!connected} onClick={() => setOpen(true)}/>
    {open && <ModelChoiceDialog api={api} projectId={projectId} member={member} connected={connected} anchor={trigger.current} onClose={() => setOpen(false)} onSaved={onSaved}/>}
  </>;
}

function ModelChoiceDialog({ api, projectId, member, connected, anchor, onClose, onSaved }: {
  api: ApiClient; projectId: string; member: TeamMember; connected: boolean; anchor: HTMLElement | null; onClose: () => void; onSaved: (team: Team) => void;
}) {
  // The roster carries no instance revision; the catalog of this instance is read under its own key.
  const catalog = useNativeModels(api, projectId, member.runtime, connected, undefined, { instance_id: member.instance_id, version: 'team' });
  const saved = member.model_choice;
  const [all, setAll] = useState(!!saved?.all_configured);
  const [ticked, setTicked] = useState<string[]>(saved?.models ?? []);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const runtime = catalog.runtime;
  const modelApplies = runtimeAllowsModel(runtime, isNativeRuntime(member.runtime));
  const thinkingApplies = !runtime || runtime.reasoning_selection !== 'not_integrated';
  const labels = new Map(catalog.items.map(item => [item.id, item.label]));
  const models = [...new Set([...catalog.items.map(item => item.id), ...ticked])];
  const unchanged = all === !!saved?.all_configured && sameModels(ticked, saved?.models ?? []);
  const toggle = (model: string) => setTicked(current => current.includes(model) ? current.filter(item => item !== model) : [...current, model]);
  function save(choice: ModelChoice | null) {
    if (saving || !connected) return;
    setSaving(true); setError(null);
    api.setModelChoice(projectId, { command_id: newId('command'), instance_id: member.instance_id, choice })
      .then(result => { onSaved(result.team); onClose(); })
      .catch(reason => setError(errorDetail(reason)))
      .finally(() => setSaving(false));
  }
  function option(key: string, label: string, meta: string | null, selected: boolean, onToggle: () => void, locked = false) {
    const disabled = saving || locked || (!modelApplies && key !== 'all');
    return <button key={key} type="button" role="option" aria-selected={selected} aria-disabled={disabled || undefined} title={label}
      className={['choice-popover-option', selected && 'selected', !modelApplies && key !== 'all' && 'unavailable'].filter(Boolean).join(' ')} onClick={() => { if (!disabled) onToggle(); }}>
      <span className="choice-popover-text"><strong title={label}>{label}</strong>{meta && <span>{meta}</span>}</span>
      {selected && <Check size={16} className="choice-popover-mark" aria-hidden/>}
    </button>;
  }
  return <Modal title={`${member.label} · 按任务选模型`} onClose={onClose} closeDisabled={saving} className="choice-popover" anchor={anchor}>
    {runtime && (!modelApplies || !thinkingApplies) && <div className="choice-popover-status">
      {!modelApplies && <p className="choice-popover-line warning"><Lock size={14} aria-hidden/><span>此 Agent 不能按次指定模型，主控只能按任务调整思考深度。</span></p>}
      {!thinkingApplies && <p className="choice-popover-line warning"><Lock size={14} aria-hidden/><span>此 Agent 暂未接入思考深度设置，按任务只能换模型。</span></p>}
    </div>}
    <div className="choice-popover-body">
      <div role="listbox" aria-multiselectable="true" aria-label={`${member.label} 可按任务选用的模型`} className="choice-popover-list">
        {option('all', '全部已配置模型', '包括以后新增的模型', all, () => setAll(value => !value))}
        {models.length > 0 && <div role="group" aria-label="单个模型"><div className="choice-popover-group-label">单个模型</div>
          {models.map(model => { const label = labels.get(model); return option(`model:${model}`, label ?? model, label && label !== model ? model : labels.has(model) ? null : '已勾选，当前配置未列出', all || ticked.includes(model), () => toggle(model), all); })}
        </div>}
      </div>
      {catalog.loading && !catalog.value && <p className="choice-popover-line" role="status"><LoaderCircle size={14} className="spin" aria-hidden/>正在读取模型…</p>}
      {!catalog.loading && !catalog.error && models.length === 0 && <p className="choice-popover-empty">没有读到已配置的模型。</p>}
      {catalog.error && <div className="choice-popover-status"><p className="choice-popover-line error" role="alert"><TriangleAlert size={14} aria-hidden/><span>模型列表没有载入，请重试。</span><IconButton size="xs" label="重新读取模型" icon={<RefreshCw size={14}/>} busy={catalog.loading} disabled={catalog.loading || !connected} onClick={catalog.reload}/></p><ErrorDetail text={catalog.error}/></div>}
    </div>
    {error !== null && <div className="choice-popover-status"><p className="choice-popover-line error" role="alert"><TriangleAlert size={14} aria-hidden/><span>保存失败，请重试。</span></p><ErrorDetail text={error}/></div>}
    <footer className="choice-popover-footer">
      {saved && <button type="button" className="choice-popover-link" disabled={saving || !connected} onClick={() => save(null)}>关闭按任务选择</button>}
      <button type="button" className="choice-popover-apply" disabled={saving || !connected || unchanged} onClick={() => save(all || ticked.length ? { all_configured: all, models: ticked } : null)}>
        {saving && <LoaderCircle size={12} className="spin" aria-hidden/>}{all || ticked.length ? '保存' : '保存为关闭'}
      </button>
    </footer>
  </Modal>;
}
