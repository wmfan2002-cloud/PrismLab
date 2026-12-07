import { Check, ChevronDown, Info, NotebookPen, RefreshCw, Settings2 } from 'lucide-react';
import { IconButton } from '../ui';
import AgentAvatar from './AgentAvatar';
import AgentCombobox from './AgentCombobox';
import CoordinatorBadge from './CoordinatorBadge';
import ModelBrandIcon from './ModelBrandIcon';
import { useState } from 'react';

// Presentation data only. The service adapter supplies actual availability and role eligibility.
export type AgentChoiceOption = {
  id: string; name: string; runtime?: string; runtimeLabel: string; model?: string | null; detail?: string; disabled?: boolean; unavailableReason?: string; statusLabel?: string;
  executorAllowed?: boolean; roleLabel?: string; modelActionLabel?: string; modelUnavailableReason?: string;
  configurationLabel?: string; configurationWarning?: boolean; configurationPending?: boolean; configurationError?: string; configurationActionLabel?: string;
};
/** The line under a name: its runtime, unless the name already says it ("Codex CLI" · "Codex"), then the detail. */
function subline(option: AgentChoiceOption) {
  const runtime = option.name.toLocaleLowerCase().includes(option.runtimeLabel.toLocaleLowerCase()) ? '' : option.runtimeLabel;
  return [runtime, option.detail].filter(Boolean).join(' · ');
}
type ChoiceActionsProps = {
  onConfigure?: (id: string) => void; configurationDisabled?: boolean; onEditModel?: (id: string) => void;
  modelEditing?: string | null; onReloadConfiguration?: (id: string) => void;
  onEditInstructions?: (id: string) => void;
};
export function CoordinatorChoice({ options, value, onChange, disabled = false, reason, noneLabel = '选择主控', onConfigure, configurationDisabled = disabled, onEditModel, modelEditing, onReloadConfiguration, onEditInstructions }: {
  options: AgentChoiceOption[]; value: string; onChange: (id: string) => void; disabled?: boolean; reason?: string; noneLabel?: string;
} & ChoiceActionsProps) {
  const selected = options.find(option => option.id === value);
  return <div className="coordinator-choice"><AgentCombobox label="主控" options={[{ id: '', name: noneLabel }, ...options.map(option => ({ ...option, detail: subline(option) }))]} value={value} onChange={onChange} disabled={disabled}/>
    {selected && <><div className="coordinator-choice-status"><ChoiceStatus option={selected}/><ChoiceActions option={selected} placement="coordinator" onConfigure={onConfigure} configurationDisabled={configurationDisabled} onEditModel={onEditModel} modelEditing={modelEditing} onEditInstructions={onEditInstructions}/></div><ConfigurationStatus option={selected} disabled={configurationDisabled} onReload={onReloadConfiguration}/></>}
    {reason && <p className="choice-help">{reason}</p>}
  </div>;
}

/** `reason` explains why the roster cannot change now. */
export type ExecutorFilter = { query: string; selectedOnly: boolean };
export function ExecutorChoices({ options, selected, onChange, disabled = false, reason, onConfigure, configurationDisabled = disabled, onEditModel, modelEditing, onReloadConfiguration, filter, onEditInstructions }: {
  options: AgentChoiceOption[]; selected: string[]; onChange: (ids: string[]) => void; disabled?: boolean; reason?: string;
  filter?: { value: ExecutorFilter; onChange: (value: ExecutorFilter) => void };
} & ChoiceActionsProps) {
  const [localFilter, setLocalFilter] = useState<ExecutorFilter>({ query: '', selectedOnly: false });
  const { query, selectedOnly } = filter?.value ?? localFilter; const setFilter = filter?.onChange ?? setLocalFilter;
  const needle = query.trim().toLocaleLowerCase();
  const missing: AgentChoiceOption[] = selected.filter(id => !options.some(option => option.id === id)).map(id => ({ id, name: id, runtimeLabel: '已失效的助手', disabled: true, unavailableReason: '此助手已不在可用实例目录中，可取消选择。' }));
  const available = [...options, ...missing];
  const shown = available.filter(option => (!selectedOnly || selected.includes(option.id)) && [option.name, option.runtimeLabel, option.detail].some(text => text?.toLocaleLowerCase().includes(needle)));
  return <fieldset className="executor-choices">
    <legend>执行者</legend><p>不勾选则自动安排；勾选后只用所选执行者。</p>
    {reason && <p className="choice-help">{reason}</p>}
    {(available.length > 4 || query) && <label className="field executor-search"><span className="sr-only">搜索执行者</span><input type="search" value={query} onChange={event => setFilter({ query: event.target.value, selectedOnly })} placeholder="搜索名称、Agent 或模型" onKeyDown={event => { if (event.key === 'Enter') event.preventDefault(); }}/></label>}
    {available.length > 0 && <p className="executor-selection-summary"><span role="status">已选 {selected.length} 位{needle && ` · 匹配 ${shown.length} 位`}</span><button type="button" className="text-button" aria-pressed={selectedOnly} onClick={() => setFilter({ query, selectedOnly: !selectedOnly })}>{selectedOnly ? '查看全部' : '只看已选'}</button></p>}
    {available.length ? <div className="team-choice-list">{shown.map(option => {
      const chosen = selected.includes(option.id); const canExecute = option.executorAllowed !== false;
      const exists = !missing.some(item => item.id === option.id);
      const identity = <><AgentAvatar runtime={option.runtime}/><span className="executor-option-label"><strong>{option.name}</strong><small title={option.detail}>{subline(option)}</small>{option.roleLabel === '仅主控' ? <CoordinatorBadge label={option.name} runtimeLabel={option.runtimeLabel} tooltip="仅主控" size="xs" focusable/> : option.roleLabel && <small className="team-role-label">{option.roleLabel}</small>}</span></>;
      return <div key={option.id} className={`executor-option ${chosen ? 'chosen' : ''} ${option.disabled ? 'unavailable' : ''}`}>
        <div className="executor-option-row">{canExecute || chosen ? <label className="executor-option-main">
          <input type="checkbox" checked={chosen} disabled={disabled || (option.disabled || !canExecute) && !chosen} aria-description={option.unavailableReason} onChange={event => onChange(event.target.checked ? [...selected, option.id] : selected.filter(id => id !== option.id))}/>
          <span className="executor-check" aria-hidden="true">{chosen && <Check size={12}/>}</span>{identity}
        </label> : <div className="executor-option-main team-role-only"><span className="team-check-space" aria-hidden/>{identity}</div>}
        {exists && <ChoiceActions option={option} placement="executor" onConfigure={onConfigure} configurationDisabled={configurationDisabled} onEditModel={onEditModel} modelEditing={modelEditing} onEditInstructions={onEditInstructions}/>}</div>
        <ChoiceStatus option={option} removable={(option.disabled || !canExecute) && chosen && !disabled}/>
        {exists && <ConfigurationStatus option={option} disabled={configurationDisabled} onReload={onReloadConfiguration}/>}
      </div>;
    })}{!shown.length && <p className="choice-empty">{selectedOnly && !selected.length ? '还没有选择执行者。' : '没有匹配的执行者。'}</p>}</div> : <div className="choice-empty"><Info size={15}/>还没有已添加的助手</div>}
  </fieldset>;
}

function ChoiceActions({ option, placement, onConfigure, configurationDisabled, onEditModel, modelEditing, onEditInstructions }: { option: AgentChoiceOption; placement: 'coordinator' | 'executor' } & ChoiceActionsProps) {
  return <span className="team-choice-actions">
    {onEditInstructions && <IconButton size="xs" label={`${option.name} · 常驻说明`} icon={<NotebookPen size={14}/>} disabled={configurationDisabled || !!modelEditing} onClick={() => onEditInstructions(option.id)}/>}
    {onEditModel && <IconButton size="xs" disabled={configurationDisabled || !!modelEditing || !!option.modelUnavailableReason} data-model-action={`${placement}:${option.id}`} label={`${option.modelActionLabel ?? '修改模型'} ${option.name}`} title={modelEditing ? '先保存或取消当前模型修改' : option.modelUnavailableReason ?? `${option.name} · ${option.modelActionLabel ?? '模型与思考'}`} onClick={() => onEditModel(option.id)} icon={<ModelBrandIcon model={option.model ?? option.detail} size={13}/>}/>}
    {onConfigure && <IconButton size="xs" disabled={configurationDisabled} data-source-action={`${placement}:${option.id}`} label={`配置${placement === 'coordinator' ? '主控' : '执行者'} ${option.name}`} title={`${option.name} · ${option.configurationActionLabel ?? '配置'}`} onClick={() => onConfigure(option.id)} icon={<Settings2 size={14}/>}/>}
  </span>;
}

function ConfigurationStatus({ option, disabled, onReload }: { option: AgentChoiceOption; disabled?: boolean; onReload?: (id: string) => void }) {
  if (option.configurationError) return <div className="team-profile-status has-error"><details><summary>配置暂不可读</summary><p>{option.configurationError}</p></details>{onReload && <IconButton size="xs" label={`重新读取 ${option.name} 的配置`} icon={<RefreshCw size={14}/>} disabled={disabled} onClick={() => onReload(option.id)}/>}</div>;
  return option.configurationPending || option.configurationLabel ? <p className={`team-profile-status${!option.configurationPending && option.configurationWarning ? ' has-warning' : ''}`} role={option.configurationPending ? 'status' : undefined}>{option.configurationPending ? '正在读取配置…' : option.configurationLabel}</p> : null;
}

/** The full service diagnosis stays reachable without repeating it in every member's name. */
function ChoiceStatus({ option, removable = false }: { option: AgentChoiceOption; removable?: boolean }) {
  if (!option.unavailableReason) return null;
  const label = `${option.statusLabel ?? option.unavailableReason}${removable ? ' · 可取消选择' : ''}`;
  if (!option.statusLabel || option.statusLabel === option.unavailableReason) return <p className="agent-choice-status-text">{label}</p>;
  return <details className="agent-choice-status"><summary aria-label={`${option.name}：${label}`}><span>{label}</span><ChevronDown size={13} aria-hidden/></summary><p>{option.unavailableReason}</p></details>;
}
