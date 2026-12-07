import { ApiClient, ApiError, newId } from '../api';
import { useDefaultSource } from './defaultSource';
import type { AgentInstance, CoordinatorWrite, ProjectSnapshot } from './types';

/** Rebase only the user's pending membership edits; newly saved members stay visible in the draft. */
export function rebaseExecutorDraft(draft: string[], before: string[], saved: string[]) {
  const removed = new Set(before.filter(id => !draft.includes(id)));
  return [...new Set([...saved.filter(id => !removed.has(id)), ...draft.filter(id => !before.includes(id))])];
}

/** One exact add-to-team attempt. Completed preparation and the submitted roster command survive retries. */
export function teamJoinOperation({ client, projectId, instance, onInstance, onProject, onStep }: {
  client: () => ApiClient; projectId: string; instance: AgentInstance;
  onInstance: (instance: AgentInstance) => void; onProject: (project: ProjectSnapshot) => void; onStep: (step: string) => void;
}) {
  const sourceCommand = newId('command');
  let prepared: AgentInstance | undefined;
  let request: CoordinatorWrite | undefined;
  return async () => {
    if (!request) {
      if (!instance.roles.includes('executor')) throw new ApiError('team_role_unavailable', '此实例当前不能担任执行者，已创建的实例仍可用于支持的角色。', 400);
      onStep('正在准备执行者配置…');
      prepared ??= await useDefaultSource(client(), projectId, instance, sourceCommand);
      onInstance(prepared);
      const current = await client().project(projectId);
      onProject(current);
      if (current.executor_ids.includes(prepared.instance_id)) return { instance: prepared, project: current };
      if (!current.available_actions.includes('select_coordinator') && !current.available_actions.includes('edit_executors')) {
        throw new ApiError('invalid_transition', current.roster_lock_reason ?? current.coordinator_lock_reason ?? '当前对话暂不能加入执行者，请处理进行中的输入后重试。', 409);
      }
      const profile = await client().nativeProfile(projectId, prepared.instance_id);
      if (['missing', 'unsupported'].includes(prepared.availability) || profile.executable && ['missing', 'unsupported'].includes(profile.executable.availability)) {
        throw new ApiError('team_program_unavailable', profile.executable?.detail ?? prepared.detail ?? '实例已保存；请先完成安装或修正启动入口，再加入对话。', 400);
      }
      if (!profile.configured) throw new ApiError('team_source_required', '实例已保存；请继续配置来源或启动程序，保存后会继续加入本对话。', 400);
      if (!profile.capabilities[current.mode]) {
        throw new ApiError('team_mode_unsupported', `本对话当前为${current.mode === 'fine' ? '精细' : '自动'}模式，${prepared.label} 的配置暂不支持。请调整来源，或先应用支持的团队模式后再加入。`, 400);
      }
      request = { command_id: newId('command'), expected_version: current.version, instance_id: current.coordinator?.instance_id ?? null,
        executor_ids: [...current.executor_ids, prepared.instance_id], mode: current.mode };
    }
    onStep('正在加入本对话…');
    const saved = await client().selectCoordinator(projectId, request);
    return { instance: prepared!, project: saved };
  };
}
