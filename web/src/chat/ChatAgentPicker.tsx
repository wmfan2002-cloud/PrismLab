import { useId, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import { Check, ChevronDown, ChevronRight, LoaderCircle, Lock, Plus, Search, Settings2, Users } from 'lucide-react';
import { newId, type ApiClient, type ApiError } from '../api';
import { Hint, Modal, publishToast } from '../ui';
import CommandNotice from './CommandNotice';
import AgentAvatar from './AgentAvatar';
import { choiceOptions, composingKey, enterChoices, navigateChoices, type ReadyRuntimeOption } from './ComposerSelectors';
import { useCommand, useLatest } from './useCommand';
import { AVAILABILITY, instanceRuntimeLabel, modeLabel } from './labels';
import { displayInstanceModel } from './runtimeModel';
import type { AgentInstance, ProjectSnapshot } from './types';

export type { ReadyRuntimeOption };

/**
 * 1-click coordinator picker: switches immediately without handoff confirmation modals.
 * Installed runtimes with stale or unconfigured profiles auto-enable via `enableTeamRuntime`.
 */
export default function ChatAgentPicker({ api, project, instances, connected, onClose, onSaved, onCreate, onConfigure, onManage, onRefresh, onFailure, anchor, executorCount, readyRuntimes, onQuickAddRuntime }: {
  api: ApiClient; project: ProjectSnapshot; instances: AgentInstance[]; connected: boolean;
  onClose: () => void; onSaved: (project: ProjectSnapshot) => void; onCreate: () => void; onManage: () => void;
  onConfigure: (instanceId: string) => void;
  onRefresh: () => Promise<void>; onFailure: (error: ApiError) => void;
  anchor?: HTMLElement | null;
  executorCount?: number;
  readyRuntimes?: ReadyRuntimeOption[];
  onQuickAddRuntime?: (runtime: string) => void;
}) {
  const [query, setQuery] = useState('');
  const [showOther, setShowOther] = useState(false);
  const composing = useRef(false);
  const search = useRef<HTMLInputElement>(null); const list = useRef<HTMLDivElement>(null); const listId = useId(); const groupId = useId();
  const currentId = project.coordinator?.instance_id ?? '';
  const [chosen, setChosen] = useState(currentId);
  const apiRef = useLatest(api);
  const command = useCommand(onFailure);
  const installedRuntimes = useMemo(
    () => new Set((readyRuntimes ?? []).filter(item => item.installed).map(item => item.runtime)),
    [readyRuntimes],
  );
  const eligible = instances.filter(instance => instance.roles.includes('coordinator'));
  const needle = query.trim().toLocaleLowerCase();
  const unavailable = (instance: AgentInstance) =>
    (instance.availability === 'missing' || instance.availability === 'unsupported')
    && !installedRuntimes.has(instance.runtime);
  const other = eligible.filter(instance => unavailable(instance) && instance.instance_id !== currentId);
  const matches = eligible
    .filter(instance => (!other.includes(instance) || showOther || needle) && [instance.label, instanceRuntimeLabel(instance), displayInstanceModel(instance)].some(value => value.toLocaleLowerCase().includes(needle)))
    .sort((a, b) => Number(b.availability === 'available') - Number(a.availability === 'available'));
  const selected = eligible.find(instance => instance.instance_id === chosen);
  const locked = command.locked;

  function blocked(instance: AgentInstance) {
    if (instance.instance_id === currentId) return locked;
    return !connected || locked || command.conflict;
  }

  function activate(instance: AgentInstance) {
    if (blocked(instance)) return;
    if (instance.instance_id === currentId) { setChosen(currentId); onClose(); return; }
    if (unavailable(instance)) { onConfigure(instance.instance_id); return; }
    setChosen(instance.instance_id);
    const ids = { enable: newId('command'), select: newId('command') };
    let enabledInstance: AgentInstance | null = null;
    let resolvedMode: 'automatic' | 'fine' | null = null;
    command.execute(async () => {
      if (!enabledInstance) {
        if (instance.availability !== 'available') {
          const enabled = await apiRef.current.enableTeamRuntime(project.project_id, {
            command_id: ids.enable,
            runtime: instance.runtime,
          });
          enabledInstance = enabled.instance;
        } else {
          enabledInstance = instance;
        }
      }
      if (!resolvedMode) {
        let targetMode: 'automatic' | 'fine' = project.mode;
        if (targetMode === 'fine') {
          const prof = await apiRef.current.nativeProfile(project.project_id, enabledInstance.instance_id).catch(() => null);
          if (prof && !prof.configured) {
            const enabled = await apiRef.current.enableTeamRuntime(project.project_id, {
              command_id: ids.enable,
              runtime: enabledInstance.runtime,
            });
            enabledInstance = enabled.instance;
            const rechecked = await apiRef.current.nativeProfile(project.project_id, enabledInstance.instance_id).catch(() => null);
            if (rechecked && !rechecked.capabilities.fine) targetMode = 'automatic';
          } else if (prof && !prof.capabilities.fine) {
            targetMode = 'automatic';
          }
        }
        resolvedMode = targetMode;
      }
      const fresh = await apiRef.current.project(project.project_id);
      const next = await apiRef.current.selectCoordinator(project.project_id, {
        command_id: ids.select,
        expected_version: fresh.version,
        instance_id: enabledInstance.instance_id,
        executor_ids: fresh.executor_ids,
        mode: resolvedMode,
      });
      return {
        project: next,
        label: enabledInstance.label,
        modeFallback: project.mode === 'fine' && resolvedMode === 'automatic',
      };
    }, result => {
      publishToast({
        id: 'ready-agent-selected',
        message: result.modeFallback ? `已切换为 ${result.label}（自动模式）` : `已切换为 ${result.label}`,
        tone: 'success',
      });
      onSaved(result.project);
    });
  }

  function searchKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (composingKey(event, composing.current)) return;
    if (enterChoices(event, list.current) || event.key !== 'Enter') return;
    event.preventDefault();
    const target = needle ? matches.find(instance => !blocked(instance)) : undefined;
    if (target) activate(target);
    else choiceOptions(list.current).find(option => option.getAttribute('aria-selected') === 'true')?.focus();
  }

  const lockReason = project.coordinator_lock_reason?.replace(/[。；;.\s]+$/u, '');
  const resolvedExecutorCount = executorCount ?? project.executor_ids.length;
  const existingRuntimes = new Set(instances.map(item => item.runtime));
  const matchingQuickRuntimes = (readyRuntimes ?? [])
    .filter(item =>
      item.installed
      && !existingRuntimes.has(item.runtime)
      && (!needle || item.label.toLocaleLowerCase().includes(needle) || item.runtime.toLocaleLowerCase().includes(needle)),
    );
  const quickRuntimes = needle ? matchingQuickRuntimes : matchingQuickRuntimes.slice(0, 5);
  return <Modal title="选择主控" onClose={onClose} closeDisabled={locked} className="choice-popover" anchor={anchor}>
    <label className="choice-popover-search"><Search size={14} aria-hidden/><span className="sr-only">搜索 Agent、运行时或模型</span><input ref={search} data-autofocus type="search" aria-controls={listId} value={query} onChange={event => setQuery(event.target.value)} onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={searchKeyDown} placeholder="搜索…" autoComplete="off" spellCheck={false} disabled={locked}/></label>
    <div className="choice-popover-body">
      {matches.length > 0 && <div className="choice-popover-group-label" id={groupId}><span>可担任主控</span><small>{modeLabel(project.mode)}</small></div>}
      <div ref={list} id={listId} role="listbox" aria-labelledby={groupId} className="choice-popover-list" onKeyDown={event => navigateChoices(event, search.current)}>
        {matches.map(instance => {
          const isCurrent = instance.instance_id === currentId; const isChosen = instance.instance_id === chosen; const off = unavailable(instance);
          const pending = isChosen && !isCurrent && command.busy;
          const status = instance.availability !== 'available' ? AVAILABILITY[instance.availability] : null;
          const row = <button key={instance.instance_id} type="button" role="option" tabIndex={-1} aria-selected={isChosen} aria-disabled={blocked(instance) || undefined} aria-busy={pending || undefined}
            className={['choice-popover-option', isChosen && 'selected', off && (isCurrent ? 'unavailable' : 'needs-configuration')].filter(Boolean).join(' ')} onClick={() => activate(instance)}>
            <AgentAvatar runtime={instance.runtime}/>
            <span className="choice-popover-text"><strong>{instance.label}</strong><span>{off ? `${instanceRuntimeLabel(instance)} · ${status ?? '未安装'}${!isCurrent ? ' · 查看指引' : ''}` : `${instanceRuntimeLabel(instance)} · ${displayInstanceModel(instance)}`}</span></span>
            {isCurrent && <small className="choice-popover-tag">当前</small>}
            {pending ? <LoaderCircle size={16} className="spin choice-popover-mark" aria-hidden/> : off && !isCurrent ? <Settings2 size={14} className="choice-popover-mark" aria-hidden/> : isChosen && <Check size={16} className="choice-popover-mark" aria-hidden/>}
          </button>;
          return off || (status && instance.detail) ? <Hint key={instance.instance_id} side="right" label={`${AVAILABILITY[instance.availability]}${instance.detail ? `：${instance.detail}` : ''}`}>{row}</Hint> : row;
        })}
      </div>
      {!needle && other.length > 0 && <button type="button" className="choice-disclosure" aria-expanded={showOther} onClick={() => setShowOther(value => !value)} disabled={locked}><ChevronDown size={14}/>{showOther ? '收起其他 Agent' : `其他 Agent · ${other.length}`}</button>}
      {!matches.length && !quickRuntimes.length && <p className="choice-popover-empty">{eligible.length ? '没有匹配项。' : '还没有可担任主控的 Agent。'}</p>}
      {selected && !matches.includes(selected) && <p className="choice-popover-note">已选择：{selected.label}<button type="button" className="text-button" onClick={() => setQuery('')} disabled={locked}>清除搜索</button></p>}
      {quickRuntimes.length > 0 && onQuickAddRuntime && (
        <div className="choice-popover-quick-runtimes">
          <span className="choice-popover-quick-label">启用本机 Agent</span>
          <div className="choice-popover-quick-strip">
            {quickRuntimes.map(item => (
              <button
                key={item.runtime}
                type="button"
                className="choice-popover-quick-chip"
                disabled={!connected || locked}
                title={`启用 ${item.label}`}
                onClick={() => { onClose(); onQuickAddRuntime(item.runtime); }}
              >
                <AgentAvatar runtime={item.runtime}/>
                <span>{item.label}</span>
                <Plus size={12} aria-hidden/>
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
    <div className="choice-popover-status" aria-live="polite">
      {lockReason && <p className="choice-popover-line warning"><Lock size={14} aria-hidden/><span>{lockReason}</span></p>}
      <CommandNotice command={command} connected={connected} onReview={onRefresh}/>
    </div>
    <div className="choice-popover-team-section">
      <button
        type="button"
        className="choice-popover-team-row"
        onClick={() => { onClose(); onManage(); }}
        disabled={!connected || locked}
      >
        <Users size={14} aria-hidden/>
        <strong>团队</strong>
        <span className="choice-popover-team-value">{resolvedExecutorCount === 0 ? '自动安排' : `已指定 ${resolvedExecutorCount} 位`}</span>
        <ChevronRight size={12} className="choice-popover-team-chevron" aria-hidden/>
      </button>
    </div>
    <footer className="choice-popover-footer">
      <button type="button" className="choice-popover-link" onClick={onCreate} disabled={!connected || locked}><Plus size={14} aria-hidden/>添加 Agent</button>
    </footer>
  </Modal>;
}
