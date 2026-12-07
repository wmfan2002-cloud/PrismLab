import type { ApiClient, TaskDetail } from '../api';
import type { AgentInstance, WorkerCard } from './types';
import { Button } from '../ui';
import TechnicalDetails from './TechnicalDetails';
import { taskName, runName } from './taskPresentation';
import { useTaskMetadata } from './useTaskMetadata';

/** Historical references resolve their exact task/revision/run, never the latest worker's other run. */
export default function TaskIdentity({ api, projectId, taskId, runId, revision, connected, task: known, worker, instances = [], sessionId, additionalDetails }: {
  api: ApiClient; projectId: string; taskId: string; runId?: string | null; revision?: number | null; connected: boolean;
  task?: TaskDetail; worker?: WorkerCard; instances?: AgentInstance[]; sessionId?: string;
  additionalDetails?: Record<string, string | null | undefined>;
}) {
  const metadata = useTaskMetadata(api, projectId, taskId, connected, known);
  const task = metadata.task;
  return <div className="task-identity"><strong>{taskName(task ?? (worker?.task_id === taskId ? worker : undefined), revision)}</strong>
    <span>{revision != null ? `要求 r${revision}` : ''}{runId ? ` · ${runName(task?.runs ?? [], runId, instances)}` : ''}</span>
    {metadata.error && <p>名称信息暂未载入。<Button size="sm" variant="quiet" onClick={metadata.retry} disabled={!connected}>重试读取名称</Button></p>}
    <TechnicalDetails values={{ ...additionalDetails, '任务 ID': taskId, '运行 ID': runId, '会话 ID': sessionId }}/>
  </div>;
}
