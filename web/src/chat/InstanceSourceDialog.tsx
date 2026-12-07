import type { ReactNode } from 'react';
import type { ApiClient, ApiError } from '../api';
import CatalogLaunchDialog from './CatalogLaunchDialog';
import { isNativeRuntime } from './labels';
import NativeProfileDialog from './NativeProfileDialog';
import type { AgentInstance } from './types';

/**
 * The confirmation an instance needs before it can start: a native profile source for Claude Code / Codex, an
 * executable and recipe confirmation for a catalog (ACP) Agent. Neither starts the Agent.
 */
export default function InstanceSourceDialog(props: {
  api: ApiClient; projectId: string; instance: AgentInstance; connected: boolean; onClose: () => void;
  onSaved: (instance: AgentInstance) => void; onFailure: (error: ApiError) => void; onRefresh: () => Promise<void>;
  onManageChannels?: () => void;
  active?: boolean; navigationError?: string;
  setupProgress?: ReactNode;
  embedded?: boolean;
}) {
  if (isNativeRuntime(props.instance.runtime)) return <NativeProfileDialog key={props.instance.instance_id} {...props}/>;
  return <CatalogLaunchDialog {...props}/>;
}

/** The action label for an instance's source confirmation. */
export function sourceActionLabel(runtime: string) { return isNativeRuntime(runtime) ? '查看配置来源' : '确认启动程序'; }
