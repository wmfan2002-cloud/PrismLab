import { ApiClient, asApiError, type TaskDetail } from '../api';
import type { NativeResourceReport, ObservedResource, ResourceReference, ResourceSelection, ResourceView } from './types';

const FAILURE = { request_failed: '查询失败', invalid_response: '原生回复无效', timeout: '查询超时', transport_unavailable: '运行时连接不可用', process_exited: '进程已退出' };

/** Keep observations attached to their original Run/attempt, never invent an installed inventory. */
export function resourcesFromTasks(tasks: TaskDetail[]): NativeResourceReport {
  const items: ObservedResource[] = []; const notices: string[] = [];
  for (const task of tasks) for (const run of task.runs) for (const attempt of run.tool_evidence?.attempts ?? []) {
    const common = { runtime: attempt.runtime, runtimeVersion: attempt.runtime_version, taskTitle: task.current_revision.requirements.goal, taskId: task.id, runId: run.id, attemptId: attempt.attempt_id };
    for (const server of attempt.mcp?.servers ?? []) items.push({
      ...common, id: `${task.id}/${run.id}/${attempt.attempt_id}/mcp/${server.name}`, kind: 'mcp', name: server.name,
      description: '原生启动报告', observedAt: server.observed_at_ms, state: server.status,
      configured: attempt.projection?.external_mcp ?? 'unknown', scope: null, partial: true,
    });
    if (attempt.skills?.status === 'reported') {
      for (const skill of attempt.skills.entries) items.push({
        ...common, id: `${task.id}/${run.id}/${attempt.attempt_id}/skill/${skill.name}`, kind: 'skill', name: skill.name,
        description: '原生命令目录', observedAt: attempt.skills.observed_at_ms, state: 'listed',
        configured: attempt.projection?.skills ?? 'unknown', scope: skill.scope, partial: attempt.skills.truncated,
      });
      if (attempt.skills.truncated) notices.push(`${common.taskTitle} · ${attempt.runtime}：Skills 目录报告已截断，当前仅显示已报告条目。`);
    }
    if (attempt.skills?.status === 'failed') notices.push(`${common.taskTitle} · ${attempt.runtime}：Skills ${FAILURE[attempt.skills.reason]}。`);
  }
  return { items: items.sort((left, right) => (right.observedAt ?? 0) - (left.observedAt ?? 0)), notices, taskCount: tasks.length };
}

/** Bounded parallel detail reads, all pages consumed; partial failures remain explicit. */
export async function readNativeResources(api: ApiClient, cancelled: () => boolean = () => false): Promise<NativeResourceReport> {
  const ids: string[] = []; const cursors = new Set<string>(); let after: string | null = null;
  do {
    if (cancelled()) return { items: [], notices: [], taskCount: 0 };
    const page = await api.tasks(after); ids.push(...page.items.map(task => task.id)); after = page.next_after;
    if (after && cursors.has(after)) throw new Error('invalid task pagination');
    if (after) cursors.add(after);
  } while (after);
  const tasks: TaskDetail[] = []; let failures = 0;
  for (let offset = 0; offset < ids.length; offset += 4) {
    if (cancelled()) return { items: [], notices: [], taskCount: 0 };
    const results = await Promise.allSettled(ids.slice(offset, offset + 4).map(id => api.task(id)));
    for (const result of results) {
      if (result.status === 'fulfilled') tasks.push(result.value);
      else { const failure = asApiError(result.reason); if (failure.status === 401 || failure.status === 403) throw failure; failures += 1; }
    }
  }
  const report = resourcesFromTasks(tasks);
  if (failures) report.notices.unshift(`${failures} 项任务的工具记录未能读取，当前显示已取得的记录。`);
  return report;
}

export function selectLibraryResource(resource: ResourceView): ResourceSelection {
  const definition = resource.definition;
  if (definition.kind === 'prompt') return { kind: 'prompt', id: resource.resource_id, title: definition.name, text: definition.body };
  const reference: ResourceReference = { source: 'library', kind: definition.kind, name: definition.name, resource_id: resource.resource_id, version: resource.version };
  return { kind: definition.kind, id: resource.resource_id, title: definition.name, reference };
}

export function selectObservedResource(resource: ObservedResource, projectId: string, conversationId?: string): ResourceSelection {
  const reference: ResourceReference = { source: 'native_observation', kind: resource.kind, name: resource.name, project_id: projectId, conversation_id: conversationId, task_id: resource.taskId, run_id: resource.runId, attempt_id: resource.attemptId, runtime: resource.runtime };
  return { kind: resource.kind, id: resource.id, title: resource.name, reference };
}

export function resourceMatches(name: string, description: string, query: string) {
  const terms = query.trim().toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const text = `${name} ${description}`.toLocaleLowerCase(); return terms.every(term => text.includes(term));
}

/** Search the complete readable content; display excerpts must not narrow the candidate set. */
export function libraryResourceMatches(resource: ResourceView, query: string) {
  const value = resource.definition;
  const content = value.kind === 'prompt' ? value.body : value.kind === 'skill' ? value.files.map(file => file.path).join('\n') : `${value.command ?? ''}\n${value.url ?? ''}`;
  return resourceMatches(value.name, `${value.description}\n${content}`, query);
}
