import { ApiClient, ApiError } from '../api';
import { isNativeRuntime } from './labels';
import type { AgentInstance, NativeProfileSelection } from './types';

/** Register the ordinary local source selected by adding an installed Agent. */
export async function useDefaultSource(api: ApiClient, projectId: string, instance: AgentInstance, commandId: string): Promise<AgentInstance> {
  const currentInstance = async () => {
    const current = (await api.instances(projectId)).items.find(item => item.instance_id === instance.instance_id);
    if (!current) throw new ApiError('not_found', '此助手已被移除，请重新选择。', 404);
    return current;
  };
  if (instance.availability === 'missing' || instance.availability === 'unsupported') return instance;
  if (isNativeRuntime(instance.runtime)) {
    const state = await api.nativeProfile(projectId, instance.instance_id);
    if (state.configured || state.selection) return currentInstance();
    const selection: NativeProfileSelection = { runtime: instance.runtime, source: { kind: 'direct_local' } };
    const preview = await api.previewNativeProfile(projectId, instance.instance_id, selection);
    if (!preview.capabilities.automatic && !preview.capabilities.fine) return instance;
    return api.saveNativeProfile(projectId, instance.instance_id, {
      command_id: commandId, expected_version: instance.version, selection,
      consent: { copy_configuration: false, copy_file_credentials: false },
    });
  }
  const launch = await api.instanceLaunch(projectId, instance.instance_id);
  if (launch.authorization) return currentInstance();
  if (launch.custom || launch.launch.state === 'blocked' || launch.executables.length !== 1) return instance;
  return api.saveInstanceLaunch(projectId, instance.instance_id, {
    command_id: commandId, expected_version: instance.version, executable: launch.executables[0].executable,
  });
}
