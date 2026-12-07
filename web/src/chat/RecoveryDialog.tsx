import { useRef } from 'react';
import { AlertCircle, RotateCcw } from 'lucide-react';
import { ApiClient, newId, type ApiError } from '../api';
import { Button, Callout, Modal } from '../ui';
import CommandNotice from './CommandNotice';
import { useCommand, useLatest } from './useCommand';
import type { ProjectSnapshot, RecoveryWrite } from './types';
import { reportedBudgetReason } from './ReportedBudget';
import { turnsExhausted, turnUsage } from './usage';

export function recoveryBlockedReason(project: ProjectSnapshot, connected: boolean): string | null {
  if (!connected) return '连接中断，请读取最新项目状态后再核对恢复。';
  if (!project.recovery) return '此对话已不需要恢复，请关闭后查看最新状态。';
  if (!project.recovery.available) return project.recovery.reason;
  if (!project.authorization.native_config || !project.authorization.model_calls) return 'Agent 使用已关闭，请先在用量设置中开启。';
  if (turnsExhausted(project.authorization)) return '已达到你设置的轮次上限，请先调整用量设置。';
  const budgetReason = reportedBudgetReason(project.reported_budget);
  if (budgetReason) return budgetReason;
  if (!project.available_actions.includes('recover')) return '当前状态不允许恢复，请刷新后再试。';
  return null;
}

export function RecoveryNotice({ project, connected, disabled, onOpen, api, onSaved, onFailure }: {
  project: ProjectSnapshot; connected: boolean; disabled: boolean; onOpen: () => void;
  api?: ApiClient; onSaved?: (project: ProjectSnapshot) => void; onFailure?: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api);
  const command = useCommand(onFailure ?? (() => undefined));
  if (!project.recovery) return null;
  const blocked = recoveryBlockedReason(project, connected);
  const canQuickRecover = project.recovery.available && !!api && !!onSaved;
  function quickRecover() {
    if (!apiRef.current || !onSaved || !project.recovery || blocked !== null || disabled || command.locked || command.conflict) return;
    const body: RecoveryWrite = {
      command_id: newId('command'),
      expected_version: project.version,
      session_id: project.recovery.session_id,
      confirm_process_stopped: true,
      acknowledge_uncertain_effects: true,
    };
    command.execute(() => apiRef.current!.recoverProject(project.project_id, body), onSaved);
  }
  const actions = canQuickRecover ? (
    <>
      <Button
        size="sm"
        variant="primary"
        icon={<RotateCcw size={14} aria-hidden/>}
        busy={command.busy}
        onClick={quickRecover}
        disabled={disabled || !connected || blocked !== null || command.locked || command.conflict}
        title={blocked ?? undefined}
      >
        一键恢复并继续
      </Button>
      <Button size="sm" variant="quiet" onClick={onOpen} disabled={disabled || !connected || command.locked}>
        详情
      </Button>
    </>
  ) : (
    <Button size="sm" onClick={onOpen} disabled={disabled || !connected}>查看恢复要求</Button>
  );
  return <>
    <Callout tone="warning" label="主控原生会话恢复" icon={<AlertCircle size={16}/>} actions={actions}>
      <strong>主控原生会话待恢复</strong> · <span>{project.recovery.available ? '上次运行已中断，可恢复原生会话继续。' : '原生会话暂时无法自动恢复。'}</span>
    </Callout>
    {command.error && <CommandNotice command={command} connected={connected}/>}
  </>;
}

export default function RecoveryDialog({ api, project, coordinatorLabel, connected, onClose, onSaved, onRefresh, onFailure, onAuthorize }: {
  api: ApiClient; project: ProjectSnapshot; coordinatorLabel: string; connected: boolean;
  onClose: () => void; onSaved: (project: ProjectSnapshot) => void; onRefresh: () => Promise<void>; onFailure: (error: ApiError) => void; onAuthorize?: () => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure);
  const target = useRef(project.recovery?.session_id);
  const targetChanged = project.recovery && project.recovery.session_id !== target.current;
  const blocked = targetChanged ? '待恢复的原生会话已变化，请关闭后重新核对。' : recoveryBlockedReason(project, connected);
  const needsAuthorization = !project.authorization.native_config || !project.authorization.model_calls || turnsExhausted(project.authorization) || !!reportedBudgetReason(project.reported_budget);
  function recover() {
    if (blocked !== null || command.locked || command.conflict || !target.current) return;
    const body: RecoveryWrite = { command_id: newId('command'), expected_version: project.version, session_id: target.current, confirm_process_stopped: true, acknowledge_uncertain_effects: true };
    command.execute(() => apiRef.current.recoverProject(project.project_id, body), onSaved);
  }
  return <Modal title="恢复主控原生会话" onClose={onClose} closeDisabled={command.locked}><div className="modal-body recovery-body"><p className="form-intro">恢复 <strong>{coordinatorLabel}</strong> 在{project.conversation_id ? '此对话' : '此工作区'}中登记的原生会话。</p>
    {project.recovery && project.recovery.reason !== blocked && <p className="recovery-cause">{project.recovery.reason}</p>}
    <p className="choice-help">确认后恢复原生会话并继续，旧输入不会重发。</p><p className="authorization-usage">已使用 {turnUsage(project.authorization)}</p>
    {blocked && <p className="notice warning" role="status">{blocked}</p>}
    {project.recovery && needsAuthorization && onAuthorize && <button type="button" className="text-button" onClick={onAuthorize} disabled={!connected || command.locked || !project.available_actions.includes('authorize')}>用量设置</button>}
    <CommandNotice command={command} connected={connected} onReview={onRefresh}/>
  </div><footer className="modal-footer"><button type="button" className="button secondary" onClick={onClose} disabled={command.locked}>返回</button><button type="button" className="button primary" onClick={recover} disabled={blocked !== null || command.locked || command.conflict}><RotateCcw size={14}/>{command.busy ? '正在请求恢复…' : '恢复并继续'}</button></footer></Modal>;
}
