import { useRef, useState } from 'react';
import { ArrowDown, ArrowUp, Plus, X } from 'lucide-react';
import { ApiClient, newId, type ApiError } from '../api';
import { Button, IconButton, Modal } from '../ui';
import { AVAILABILITY, instanceName, instanceRuntimeLabel } from '../chat/labels';
import { displayInstanceModel } from '../chat/runtimeModel';
import type { AgentInstance } from '../chat/types';
import CommandNotice from '../chat/CommandNotice';
import CommandAuthentication from '../chat/CommandAuthentication';
import AgentCombobox from '../chat/AgentCombobox';
import { useCommand, useLatest } from '../chat/useCommand';
import type { DispatchRule } from './types';

export default function RuleEditor({ api, projectId, initial, instances, connected, onClose, onSaved, onFailure }: {
  api: ApiClient; projectId: string; initial?: DispatchRule; instances: AgentInstance[]; connected: boolean;
  onClose: () => void; onSaved: (rule: DispatchRule) => void; onFailure: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure); const ruleId = useRef(initial?.rule_id ?? newId('dispatch-rule'));
  const [base, setBase] = useState(initial); const [latest, setLatest] = useState<DispatchRule | null>(null);
  const [name, setName] = useState(initial?.definition.name ?? ''); const [primary, setPrimary] = useState(initial?.definition.primary_instance_id ?? '');
  const [fallbacks, setFallbacks] = useState(initial?.definition.fallback_instance_ids ?? []);
  const [allowFallback, setAllowFallback] = useState(initial?.definition.allow_pre_start_fallback ?? true);
  const all = [primary, ...fallbacks];
  const valid = !!name.trim() && fallbacks.length <= 100 && all.every(id => instances.some(item => item.instance_id === id)) && new Set(all).size === all.length;
  function move(index: number, by: number) { setFallbacks(current => { const next = [...current]; [next[index], next[index + by]] = [next[index + by], next[index]]; return next; }); }
  function save() {
    if (!connected || command.locked || command.conflict || latest || !valid) return;
    const body = { command_id: newId('command'), expected_version: base?.version ?? '0', definition: { name: name.trim(), primary_instance_id: primary, fallback_instance_ids: [...fallbacks], allow_pre_start_fallback: allowFallback } };
    command.execute(() => apiRef.current.saveDispatchRule(projectId, ruleId.current, body), onSaved);
  }
  const options = (value: string) => [{ id: '', name: '请选择助手' }, ...instances.map(item => ({ id: item.instance_id, name: item.label, runtime: item.runtime, detail: `${instanceRuntimeLabel(item)} · ${displayInstanceModel(item)} · ${AVAILABILITY[item.availability]}`, disabled: item.instance_id !== value && all.includes(item.instance_id), unavailableReason: item.instance_id !== value && all.includes(item.instance_id) ? '已用作首选或其他备选' : undefined }))];
  const addDisabled = command.locked || fallbacks.some(id => !id) || fallbacks.length >= 100 || all.filter(Boolean).length >= instances.length;
  return (
    <Modal title={initial ? '编辑派工规则' : '新建派工规则'} className="execution-dialog rule-editor-dialog" onClose={onClose} closeDisabled={command.locked}>
      <form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}>
        <div className="modal-body">
          <p className="form-intro rule-editor-intro">规则供本对话内任务选用。已有任务与派发保留原版本。</p>
          <fieldset className="form-fields rule-editor-fields" disabled={command.locked}>
            <label className="field rule-editor-field">
              规则名称
              <input data-autofocus required maxLength={200} value={name} onChange={event => setName(event.target.value)} placeholder="例如：代码实现、文献核查"/>
            </label>
            <div className="rule-editor-primary">
              <AgentCombobox label="首选助手" value={primary} onChange={setPrimary} disabled={command.locked} options={options(primary)}/>
            </div>
            <section className="execution-fallbacks rule-editor-fallbacks">
              <div className="rule-editor-fallbacks-head">
                <h3>有序备选</h3>
                <span className="rule-editor-fallbacks-count tabular-nums">
                  {fallbacks.length > 0 ? `${fallbacks.length} 位` : '可选'}
                </span>
              </div>
              {fallbacks.length > 0 && (
                <div className="rule-editor-fallback-list" role="list" aria-label="有序备选列表">
                  {fallbacks.map((value, index) => (
                    <div className="execution-fallback-row rule-editor-fallback-row" role="listitem" key={index}>
                      <span className="rule-editor-rank tabular-nums" aria-hidden>{index + 1}</span>
                      <AgentCombobox
                        label={`备选 ${index + 1}`}
                        value={value}
                        onChange={next => setFallbacks(current => current.map((item, position) => position === index ? next : item))}
                        disabled={command.locked}
                        options={options(value)}
                      />
                      <div className="execution-reorder rule-editor-reorder">
                        <IconButton
                          size="sm"
                          label={`上移备选 ${index + 1}`}
                          icon={<ArrowUp size={16} aria-hidden/>}
                          disabled={command.locked || index === 0}
                          onClick={() => move(index, -1)}
                        />
                        <IconButton
                          size="sm"
                          label={`下移备选 ${index + 1}`}
                          icon={<ArrowDown size={16} aria-hidden/>}
                          disabled={command.locked || index === fallbacks.length - 1}
                          onClick={() => move(index, 1)}
                        />
                        <IconButton
                          size="sm"
                          className="rule-editor-remove"
                          label={`移除备选 ${index + 1}`}
                          icon={<X size={16} aria-hidden/>}
                          disabled={command.locked}
                          onClick={() => setFallbacks(current => current.filter((_, position) => position !== index))}
                        />
                      </div>
                    </div>
                  ))}
                </div>
              )}
              <Button
                size="sm"
                variant="secondary"
                className="rule-editor-add"
                icon={<Plus size={14} aria-hidden/>}
                disabled={addDisabled}
                onClick={() => setFallbacks(current => [...current, ''])}
              >
                添加备选助手
              </Button>
            </section>
            <label className="execution-checkbox rule-editor-checkbox">
              <input type="checkbox" checked={allowFallback} onChange={event => setAllowFallback(event.target.checked)}/>
              <span>执行前首选不可用时，按顺序启用备选</span>
            </label>
          </fieldset>
          <p className="choice-help rule-editor-help">可用性未知、共同预算或权限不足时停止选择；执行后失败须先核对影响。</p>
          {!instances.length && <p className="notice warning">本对话尚未配置助手，请先在团队中添加。</p>}
          <CommandNotice command={command} connected={connected || command.uncertain} onReview={async () => { const rules = await apiRef.current.dispatchRules(projectId); const next = rules.items.find(item => item.rule_id === ruleId.current); if (!next) throw new Error('规则不存在'); setLatest(next); }}/>
          <CommandAuthentication error={command.error}/>
          {latest && (
            <section className="conflict-review panel sunken rule-editor-conflict">
              <h3>当前规则 v{latest.version} · {latest.definition.name}</h3>
              <p>首选：{instanceName(instances, latest.definition.primary_instance_id)}</p>
              <p>备选：{latest.definition.fallback_instance_ids.map(id => instanceName(instances, id)).join(' → ') || '无'}</p>
              <p>{latest.definition.allow_pre_start_fallback ? '允许执行前备选' : '不自动选择备选'}</p>
              <button type="button" className="button secondary" onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前编辑</button>
            </section>
          )}
        </div>
        <footer className="modal-footer">
          <button type="button" className="button secondary" disabled={command.locked} onClick={onClose}>返回</button>
          <button className="button primary" disabled={!connected || command.locked || command.conflict || !!latest || !valid}>{command.busy ? '正在保存…' : '保存并选用'}</button>
        </footer>
      </form>
    </Modal>
  );
}
