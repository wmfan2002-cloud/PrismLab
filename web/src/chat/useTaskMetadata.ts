import { useEffect, useState } from 'react';
import { ApiClient, ApiError, asApiError, type TaskDetail } from '../api';

/** A mounted detail may need one historical task. No global polling or lookup per list item. */
export function useTaskMetadata(api: ApiClient, projectId: string, taskId: string | null | undefined, connected: boolean, known?: TaskDetail, version?: string) {
  const key = JSON.stringify([projectId, api.conversationId ?? 'default', taskId, version]);
  const [loaded, setLoaded] = useState<{ key: string; task: TaskDetail } | null>(null);
  const [failure, setFailure] = useState<{ key: string; message: string } | null>(null);
  const [retry, setRetry] = useState(0);
  const supplied = known && known.id === taskId && known.project_id === projectId && (version === undefined || BigInt(known.version) >= BigInt(version)) ? known : undefined;
  useEffect(() => {
    if (!taskId || !connected || supplied) return;
    let active = true;
    api.forProject(projectId).task(taskId).then(task => {
      if (!active) return;
      if (task.id !== taskId || task.project_id !== projectId) throw new ApiError('task_metadata_mismatch', '返回的任务名称不属于所选任务。');
      if (version !== undefined && BigInt(task.version) < BigInt(version)) throw new ApiError('task_metadata_stale', '任务名称记录尚未更新，请重试。');
      setLoaded(current => current?.key === key && BigInt(current.task.version) > BigInt(task.version) ? current : { key, task }); setFailure(null);
    })
      .catch(error => { if (active) setFailure({ key, message: asApiError(error).message }); });
    return () => { active = false; };
  }, [api, projectId, taskId, key, connected, supplied, retry]);
  return { task: supplied ?? (loaded?.key === key ? loaded.task : undefined), error: failure?.key === key ? failure.message : null, retry: () => setRetry(value => value + 1) };
}
