import { useEffect, useState } from 'react';
import { type ApiClient, asApiError, type TaskSummary } from '../api';
import type { TeamOverviewItem } from '../conversations/types';

type TaskRead = { items: TaskSummary[]; loading: boolean; error: string };
type SearchRead = { api: ApiClient; projectId: string; key: string; tasks: Record<string, TaskRead> };

/** Search full summaries lazily; even short overview lists omit the task's work scope. */
export function useMonitorSearch(api: ApiClient, projectId: string, teams: TeamOverviewItem[], enabled: boolean, connected: boolean) {
  const ids = teams.filter(team => team.detail && team.detail.total_tasks > 0).map(team => [team.conversation_id, team.detail!.total_tasks]);
  const key = JSON.stringify(ids);
  const [read, setRead] = useState<SearchRead | null>(null);
  const [revision, setRevision] = useState(0);
  useEffect(() => {
    if (!enabled || !connected) return;
    let live = true;
    const conversationIds = (JSON.parse(key) as [string, number][]).map(([id]) => id);
    setRead({ api, projectId, key, tasks: Object.fromEntries(conversationIds.map(id => [id, { items: [], loading: true, error: '' }])) });
    for (const id of conversationIds) void (async () => {
      const client = api.forConversation(projectId, id); const items = new Map<string, TaskSummary>();
      try {
        let cursor: string | null = null;
        do {
          const page = await client.tasks(cursor);
          if (!live) return;
          for (const task of page.items) items.set(task.id, task);
          cursor = page.next_after;
        } while (cursor);
        if (live) setRead(value => value && ({ ...value, tasks: { ...value.tasks, [id]: { items: [...items.values()], loading: false, error: '' } } }));
      } catch (error) {
        if (live) setRead(value => value && ({ ...value, tasks: { ...value.tasks, [id]: { items: [...items.values()], loading: false, error: asApiError(error).message } } }));
      }
    })();
    return () => { live = false; };
  }, [api, projectId, key, enabled, connected, revision]);
  const current = read?.api === api && read.projectId === projectId && read.key === key ? read.tasks : {};
  const pending = enabled && connected && (read?.key !== key || read?.api !== api || read?.projectId !== projectId || Object.values(current).some(item => item.loading));
  return { tasks: enabled ? current : {}, loading: pending, errors: enabled ? Object.entries(current).filter(([, item]) => item.error) : [], retry: () => setRevision(value => value + 1) };
}
