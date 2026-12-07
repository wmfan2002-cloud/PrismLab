import { useState } from 'react';
import { ApiClient, newId, type ApiError } from '../api';
import { Button, Modal } from '../ui';
import CommandNotice from './CommandNotice';
import { useCommand, useLatest } from './useCommand';
import { instanceName } from './labels';
import type { AgentInstance, ProjectSnapshot, RecoveryItem, SessionRecoveryWrite } from './types';
import TaskIdentity from './TaskIdentity';
import TechnicalDetails from './TechnicalDetails';
import { reportedBudgetReason } from './ReportedBudget';

export default function SessionRecoveryDialog({ api, project, item, connected, onClose, onSaved, onRefresh, onFailure, instances = [] }: {
  api: ApiClient; project: ProjectSnapshot; item: RecoveryItem; connected: boolean; onClose: () => void; instances?: AgentInstance[];
  onSaved: (project: ProjectSnapshot) => void; onRefresh: () => Promise<void>; onFailure: (error: ApiError) => void;
}) {
  const apiRef = useLatest(api); const command = useCommand(onFailure);
  const [pendingAction, setPendingAction] = useState<'resume_original' | 'confirm_ended' | 'confirm_ended_notify' | 'new_coordinator_session' | null>(null);
  const current = project.recovery_items.find(value => value.session_id === item.session_id);
  const budgetReason = reportedBudgetReason(project.reported_budget);
  const canResume = Boolean(current?.can_resume && !budgetReason);
  const canStartNew = Boolean(current?.can_start_new && !budgetReason);
  const canEnd = Boolean(current?.can_end);

  function trigger(action: SessionRecoveryWrite['action'], notifyCoordinator?: boolean) {
    if (!connected || command.locked || command.conflict || !current) return;
    const allowed = action === 'resume_original' ? canResume : action === 'new_coordinator_session' ? canStartNew : canEnd;
    if (!allowed) return;
    setPendingAction(action === 'confirm_ended' && notifyCoordinator ? 'confirm_ended_notify' : action);
    const body: SessionRecoveryWrite = {
      command_id: newId('command'),
      expected_version: project.version,
      session_id: item.session_id,
      action,
      process_stopped: true,
      effects_checked: true,
      reason: '继续会话',
      ...(action === 'confirm_ended' && notifyCoordinator ? { notify_coordinator: true } : {}),
    };
    command.execute(() => apiRef.current.recoverSession(project.project_id, body), onSaved);
  }

  return <Modal title={item.role === 'executor' ? '恢复或处理执行者运行' : '恢复或处理主控原生会话'} onClose={onClose} closeDisabled={command.locked}>
    <div className="modal-body">
      <p className="question-text">{current?.reason ?? '此原生会话已不在待恢复列表中。'}</p>
      <p className="choice-help">实例 {instanceName(instances, item.instance_id)}</p>
      {item.role === 'executor' && canEnd && (
        <p className="choice-help">默认「结束此运行」仅结束并保留记录，不会自动向主控发起新的请求。</p>
      )}
      {item.task_id ? <TaskIdentity api={api} projectId={project.project_id} taskId={item.task_id} runId={item.run_id} revision={item.revision} sessionId={item.session_id} instances={instances} connected={connected}/> : <TechnicalDetails values={{ '会话 ID': item.session_id, '助手 ID': item.instance_id }}/>}
      {budgetReason && <p className="notice warning" role="status">{budgetReason}确认原运行已结束不受此限制。</p>}
      <CommandNotice command={command} onReview={onRefresh} connected={connected}/>
    </div>
    <footer className="modal-footer">
      <Button variant="quiet" onClick={onClose} disabled={command.locked}>返回</Button>
      {current?.can_end && item.role === 'executor' && (
        <Button
          variant="quiet"
          busy={command.busy && pendingAction === 'confirm_ended_notify'}
          disabled={!connected || command.locked || command.conflict || !canEnd}
          title="标记此运行已结束，并立即通知主控核对后续安排"
          onClick={() => trigger('confirm_ended', true)}
        >
          结束并通知主控
        </Button>
      )}
      {current?.can_end && (
        <Button
          variant="secondary"
          busy={command.busy && pendingAction === 'confirm_ended'}
          disabled={!connected || command.locked || command.conflict || !canEnd}
          title={item.role === 'executor' ? '仅标记此运行已结束并保留记录，不自动唤醒主控' : undefined}
          onClick={() => trigger('confirm_ended', false)}
        >
          结束此运行
        </Button>
      )}
      {current?.can_start_new && (
        <Button
          variant={current.can_resume ? 'secondary' : 'primary'}
          busy={command.busy && pendingAction === 'new_coordinator_session'}
          disabled={!connected || command.locked || command.conflict || !canStartNew}
          onClick={() => trigger('new_coordinator_session')}
        >
          新建会话继续
        </Button>
      )}
      {current?.can_resume && (
        <Button
          variant="primary"
          busy={command.busy && pendingAction === 'resume_original'}
          disabled={!connected || command.locked || command.conflict || !canResume}
          onClick={() => trigger('resume_original')}
        >
          恢复原会话
        </Button>
      )}
    </footer>
  </Modal>;
}
