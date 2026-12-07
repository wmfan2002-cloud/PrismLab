import { useEffect, useState } from 'react';
import { ChevronRight, Plus } from 'lucide-react';
import { asApiError, newId, type ApiClient, type ApiError } from '../api';
import { Button } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import CommandNotice from '../chat/CommandNotice';
import { instanceName } from '../chat/labels';
import { useCommand, useLatest } from '../chat/useCommand';
import type { AgentInstance } from '../chat/types';
import type { DispatchRule } from './types';
import RuleEditor from './RuleEditor';

export default function RuleEnforcementSettings({ api, projectId, projectVersion, instances, active, connected, disabled, onFailure, onPendingChange, onSaved }: {
  api: ApiClient; projectId: string; projectVersion: string; instances: AgentInstance[]; active: boolean; connected: boolean; disabled: boolean;
  onFailure: (error: ApiError) => void; onPendingChange: (pending: boolean) => void; onSaved: () => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure);
  const [state, setState] = useState<{ version: string; enabled: boolean } | null>(null);
  const [rules, setRules] = useState<DispatchRule[]>([]); const [error, setError] = useState('');
  const [editing, setEditing] = useState<DispatchRule | 'new' | null>(null); const [refresh, setRefresh] = useState(0);
  useEffect(() => { setState(null); setRules([]); setError(''); }, [projectId]);
  useEffect(() => { onPendingChange(command.locked || !!editing); return () => onPendingChange(false); }, [command.locked, editing, onPendingChange]);
  useEffect(() => {
    let current = true;
    if (active && connected) Promise.all([api.ruleEnforcement(projectId), api.dispatchRules(projectId)]).then(([next, list]) => {
      if (current) { setState(next); setRules(list.items); setError(''); }
    }, failed => { if (current) setError(asApiError(failed).message); });
    return () => { current = false; };
  }, [api, projectId, projectVersion, active, connected, refresh]);
  function change(enabled: boolean) {
    if (!state || error || disabled || !connected || command.locked || command.conflict) return;
    const body = { command_id: newId('command'), expected_version: state.version, enabled };
    command.execute(() => apiRef.current.setRuleEnforcement(projectId, body), next => { setState(next); onSaved(); });
  }
  const enabled = state?.enabled ?? false;
  return (
    <section className="execution-rules rule-editor-settings">
      <div className="rule-editor-settings-head">
        <h3>派工规则</h3>
        <Button
          size="sm"
          variant="quiet"
          className="rule-editor-new-btn"
          icon={<Plus size={14} aria-hidden/>}
          disabled={disabled || command.locked}
          onClick={() => setEditing('new')}
        >
          新建规则
        </Button>
      </div>
      <div className="rule-editor-enforce">
        <label className="execution-checkbox rule-editor-enforce-row">
          <span>新任务必须按规则派工</span>
          <input
            type="checkbox"
            className="switch"
            role="switch"
            aria-checked={enabled}
            checked={enabled}
            disabled={disabled || !connected || !state || !!error || command.locked || command.conflict}
            onChange={event => change(event.target.checked)}
          />
        </label>
        <p className="choice-help rule-editor-enforce-help">默认关闭。开启后，新任务须引用规则，例外由你逐项确认；已有任务保留原规则与预算。</p>
      </div>
      {error && <ErrorNotice compact tone="warning" summary="派工规则没有载入，请重试。" detail={error}><Button size="sm" variant="quiet" onClick={() => setRefresh(value => value + 1)}>重新读取</Button></ErrorNotice>}
      {rules.length > 0 ? (
        <ul className="rule-editor-rule-list" aria-label="已保存的派工规则">
          {rules.map(rule => (
            <li key={rule.rule_id} className="rule-editor-rule-item">
              <button
                type="button"
                className="rule-editor-rule-row"
                disabled={disabled || command.locked}
                onClick={() => setEditing(rule)}
              >
                <span className="rule-editor-rule-main">
                  <span className="rule-editor-rule-title">
                    <strong>{rule.definition.name}</strong>
                    <span className="rule-editor-rule-ver tabular-nums">v{rule.version}</span>
                  </span>
                  <span className="rule-editor-rule-meta tabular-nums">
                    首选 {instanceName(instances, rule.definition.primary_instance_id)}
                    {rule.definition.fallback_instance_ids.length > 0
                      ? ` · 备选 ${rule.definition.fallback_instance_ids.length} 位`
                      : ' · 无备选'}
                  </span>
                </span>
                <ChevronRight size={14} className="rule-editor-rule-chevron" aria-hidden/>
              </button>
            </li>
          ))}
        </ul>
      ) : (
        !error && <p className="choice-help rule-editor-empty-hint">还没有派工规则。</p>
      )}
      <CommandNotice command={command} connected={connected} onReview={async () => { setState(await apiRef.current.ruleEnforcement(projectId)); command.clear(); }}/>
      {editing && (
        <RuleEditor
          api={api}
          projectId={projectId}
          instances={instances}
          initial={editing === 'new' ? undefined : editing}
          connected={connected}
          onFailure={onFailure}
          onClose={() => setEditing(null)}
          onSaved={rule => { setRules(current => [...current.filter(item => item.rule_id !== rule.rule_id), rule]); setEditing(null); onSaved(); }}
        />
      )}
    </section>
  );
}
