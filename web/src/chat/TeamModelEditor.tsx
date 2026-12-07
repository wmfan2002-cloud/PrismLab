import { useEffect, useRef } from 'react';
import { Notice } from '../ui';
import AgentAvatar from './AgentAvatar';
import ModelSelectionField from './ModelSelectionField';
import { instanceRuntimeLabel } from './labels';
import { displayInstanceModel, modelDefault, modelTerm } from './runtimeModel';
import type { AgentInstance, RuntimeOption } from './types';
import type { ApiClient } from '../api';

/** A team model draft keeps its opening revision until the user reviews a later saved instance. */
export default function TeamModelEditor({ base, current, value, onChange, choices, modelAllowed, modelResume, disabled, cancelDisabled = disabled, conflict, onSave, onCancel, onAdopt, api, projectId, connected }: {
  base: AgentInstance; current?: AgentInstance; value: string; onChange: (value: string) => void; choices: string[];
  modelAllowed: boolean; modelResume?: RuntimeOption['model_resume']; disabled: boolean; conflict: boolean;
  cancelDisabled?: boolean;
  onSave: (model: string | null) => void; onCancel: () => void; onAdopt: (useSaved: boolean) => void;
  api?: ApiClient; projectId?: string; connected?: boolean;
}) {
  const root = useRef<HTMLDivElement>(null); const next = value.trim() || null;
  const changed = !!current && current.version !== base.version; const term = modelTerm(base.runtime);
  const canSave = !!current && !disabled && !conflict && !changed && next !== base.model && (modelAllowed || next === null);
  useEffect(() => { (root.current?.querySelector<HTMLElement>('input:not(:disabled)') ?? root.current?.querySelector<HTMLElement>('button:not(:disabled)'))?.focus({ preventScroll: true }); }, []);
  return <div ref={root} className="instance-model-editor panel sunken">
    <div className="team-model-heading"><AgentAvatar runtime={base.runtime}/><span><strong>{base.label}</strong><small>{instanceRuntimeLabel(base)} · 修改{term}</small></span></div>
    <ModelSelectionField api={api} projectId={projectId} connected={connected} instance={base} runtime={base.runtime} label={term} value={value} onChange={onChange} choices={choices} modelAllowed={modelAllowed} modelResume={modelResume} disabled={disabled || !current} onConfirm={() => { if (canSave) onSave(next); }}/>
    {modelResume !== 'preserve' && <p className="choice-help">{base.runtime === 'amp' ? '更换运行档位需要确认新建会话。' : '运行中的主控会提示重启以加载新模型。'}</p>}
    {!current && <Notice tone="warning" compact>此助手已不在实例目录中，请取消后重新选择。</Notice>}
    {changed && current && <section className="instance-model-change" aria-label="核对已更新的实例">
      <p>此实例的配置已更新，选择保留哪个值。</p>
      <dl><div><dt>当前实例</dt><dd>{current.label} · {instanceRuntimeLabel(current)} · v{current.version}</dd></div><div><dt>当前已保存</dt><dd>{displayInstanceModel(current)}</dd></div><div><dt>我的草稿</dt><dd>{next ?? modelDefault(base.runtime, base.configured_model)}</dd></div></dl>
      <div className="instance-model-change-actions"><button type="button" className="button secondary small" onClick={() => onAdopt(false)} disabled={disabled}>保留草稿</button><button type="button" className="button quiet small" onClick={() => onAdopt(true)} disabled={disabled}>改用已保存值</button></div>
    </section>}
    <div className="instance-editor-actions"><button type="button" className="button quiet small" onClick={onCancel} disabled={cancelDisabled}>取消</button><button type="button" className="button secondary small" onClick={() => { if (canSave) onSave(next); }} disabled={!canSave}>保存{term}</button></div>
  </div>;
}
