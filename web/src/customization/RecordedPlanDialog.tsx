import { useState } from 'react';
import type { ApiClient, ApiError } from '../api';
import { Button, ModalFooter, Notice, TextButton } from '../ui';
import type { AgentInstance, Approval } from '../chat/types';
import PlanDefinitionView from './PlanDefinitionView';
import PlanOverview from './PlanOverview';
import type { PlanView } from './types';
import { ContextSurface } from '../ui/ContextSurface';
import type { RunOutputsTarget } from '../materials/RunOutputsDialog';

/** Keep the version being read stable until the user explicitly opens its replacement. */
export default function RecordedPlanDialog({ api, projectId, plan, current, instances, approvals, connected, locked = false, returnLabel = '返回对话', onClose, onTask, onApproval, onFailure, onOutputs, embedded = false, active = true }: {
  api: ApiClient; projectId: string; plan: PlanView; current?: PlanView; instances: AgentInstance[]; approvals: Approval[];
  connected: boolean; locked?: boolean; returnLabel?: string; onClose: () => void; onTask: (id: string) => void;
  onApproval: (approval: Approval) => void; onFailure: (error: ApiError) => void;
  onOutputs?: (target: RunOutputsTarget) => void;
  embedded?: boolean; active?: boolean;
}) {
  const [displayed, setDisplayed] = useState(plan);
  const request = approvals.find(item => item.kind === 'plan' && item.proposed_plan?.plan_id === displayed.plan_id);
  if (displayed.state === 'materialized') return <PlanOverview embedded={embedded} active={active} api={api} projectId={projectId} plan={displayed} instances={instances} connected={connected} returnLabel={returnLabel} onClose={onClose} onOpenTask={id => { if (!embedded) onClose(); onTask(id); }} onOutputs={onOutputs} onFailure={onFailure}/>;
  return <ContextSurface embedded={embedded} active={active} title="工作计划" onClose={onClose} wide className="plan-confirmation-modal"><div className="modal-body">
    <PlanDefinitionView plan={displayed} instances={instances}/>
    {current && current.version !== displayed.version && <Notice tone="info" compact>已有新版本 v{current.version}。<TextButton onClick={() => setDisplayed(current)}>查看新版本</TextButton></Notice>}
    {!request && <p className="choice-help">计划草稿已记录，可在对话中继续补充或调整。</p>}
  </div><ModalFooter><Button onClick={onClose}>{returnLabel}</Button>{request && <Button variant="primary" disabled={!connected || locked} onClick={() => { if (!embedded) onClose(); onApproval(request); }}>核对并确认计划</Button>}</ModalFooter></ContextSurface>;
}
