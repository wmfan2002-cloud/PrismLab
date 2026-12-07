import { ApiClient, ApiError, asApiError, newId } from '../api';
import type { AgentInstance, MessageWrite, ProjectSnapshot, Team, TeamMember } from './types';

const LAST_LEAD = 'prismlab:last-lead-runtime';
/** Runtimes with the longest record as coordinator come first when the user has no earlier choice. */
const LEAD_ORDER = ['claude', 'codex'];

function lastLead() { try { return window.localStorage.getItem(LAST_LEAD); } catch { return null; } }
/** Remembered on this device only, as the default lead of the next conversation started without a choice. */
export function rememberLead(runtime: string) { try { window.localStorage.setItem(LAST_LEAD, runtime); } catch { /* A private window keeps no preference. */ } }

function rankRuntime(runtime: string) {
  if (runtime === lastLead()) return -1;
  const index = LEAD_ORDER.indexOf(runtime);
  return index < 0 ? LEAD_ORDER.length : index;
}

/** The assistant that leads a conversation started without a choice: the last runtime used here, then the best-proven one. */
export function chooseLead(instances: AgentInstance[]): AgentInstance | undefined {
  const ready = instances.filter(instance => instance.availability === 'available' && instance.roles.includes('coordinator'));
  return ready.sort((left, right) => rankRuntime(left.runtime) - rankRuntime(right.runtime))[0];
}

function chooseLeadFromTeam(members: TeamMember[] | undefined): { instance_id: string; runtime: string } | undefined {
  if (!members?.length) return undefined;
  const ready = members.filter(member => member.available);
  if (!ready.length) return undefined;
  return [...ready].sort((left, right) => rankRuntime(left.runtime) - rankRuntime(right.runtime))[0];
}

/** Whether a first message can start this conversation by itself. */
export function canQuickStart(project: ProjectSnapshot) {
  return !project.coordinator && !project.handoff_pending && project.available_actions.includes('select_coordinator')
    && project.authorization.native_config && project.authorization.model_calls;
}

type AssembleResponse = {
  added: string[];
  team?: Team;
  project?: ProjectSnapshot;
  version?: string;
};

/**
 * Starts a conversation from its first message with no setup: assembles the locally installed, launchable Agents,
 * lets one of them lead in automatic mode with an automatic team, and sends the message. The returned operation keeps
 * its command identities, so a retry after an uncertain result resumes it instead of starting a second conversation.
 */
export function quickStart(
  api: ApiClient,
  projectId: string,
  message: Omit<MessageWrite, 'command_id' | 'expected_version'>,
  initialProject?: Pick<ProjectSnapshot, 'version' | 'coordinator'>,
): () => Promise<ProjectSnapshot> {
  const ids = { assemble: newId('command'), select: newId('command'), fallbackSelect: newId('command'), send: newId('command') };
  let body: MessageWrite | undefined;
  return async () => {
    if (!body) {
      const assembled = (await api.assembleTeam(projectId, { command_id: ids.assemble })) as AssembleResponse;
      const members = assembled?.team?.members;
      let version = assembled?.project?.version ?? assembled?.version;
      let hasCoordinator = assembled?.project ? !!assembled.project.coordinator : !!members?.some(member => member.coordinates);
      let versionOptimistic = false;
      if (!version && initialProject) {
        try {
          version = String(BigInt(initialProject.version) + BigInt(assembled?.added?.length ?? 0));
          hasCoordinator = !!initialProject.coordinator || hasCoordinator;
          versionOptimistic = true;
        } catch {
          // Fall back to reading the snapshot when the caller did not pass a decimal version.
        }
      }
      if (!version) {
        const snapshot = await api.project(projectId);
        version = snapshot.version;
        hasCoordinator = !!snapshot.coordinator;
      }
      if (!hasCoordinator) {
        const teamLead = chooseLeadFromTeam(members);
        let lead: { instance_id: string; runtime: string } | undefined = teamLead;
        let fromTeam = !!teamLead;
        if (!lead) {
          lead = chooseLead((await api.instances(projectId)).items);
          fromTeam = false;
        }
        if (!lead) throw new ApiError('no_assistant', '还没有可以直接使用的 Agent。请选择一个 Agent，或按指引安装后重新检测。', 409);
        const selectLead = (commandId: string, expectedVersion: string, candidate: { instance_id: string; runtime: string }) =>
          api.selectCoordinator(projectId, { command_id: commandId, expected_version: expectedVersion, instance_id: candidate.instance_id, executor_ids: [], mode: 'automatic' });
        let snapshot: ProjectSnapshot;
        try {
          snapshot = await selectLead(ids.select, version, lead);
        } catch (error) {
          const failure = asApiError(error);
          if (versionOptimistic && failure.code === 'version_conflict') {
            const fresh = await api.project(projectId);
            if (fresh.coordinator) {
              snapshot = fresh;
              lead = undefined;
            } else {
              snapshot = await selectLead(ids.select, fresh.version, lead);
            }
          } else if (fromTeam && (failure.status === 400 || failure.status === 409)) {
            const [fresh, directory] = await Promise.all([api.project(projectId), api.instances(projectId)]);
            if (fresh.coordinator) {
              snapshot = fresh;
              lead = undefined;
            } else {
              const verifiedLead = chooseLead(directory.items);
              if (!verifiedLead) throw new ApiError('no_assistant', '还没有可以直接使用的 Agent。请选择一个 Agent，或按指引安装后重新检测。', 409);
              lead = verifiedLead;
              snapshot = await selectLead(ids.fallbackSelect, fresh.version, verifiedLead);
            }
          } else {
            throw error;
          }
        }
        if (lead) rememberLead(lead.runtime);
        version = snapshot.version;
      }
      body = { ...message, command_id: ids.send, expected_version: version };
    }
    return api.sendMessage(projectId, body);
  };
}
