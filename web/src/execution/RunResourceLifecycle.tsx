import { AlertTriangle, CheckCircle2, Clock3, Plug, ShieldAlert, Sparkles, X } from 'lucide-react';
import type {
  ResourceDeliveryState,
  ResourceRoutingMode,
  ResourceSelectionMethod,
  ResourceUsageStatus,
  RoutedResourceStatus,
  RunResourceRoutingView,
  RunResourceUsageView,
  RunRoutedResourceView,
  WorkerResourceSummary,
} from './types';

type ExecutorCapabilities = {
  lab_mcp: boolean;
  lab_skill: boolean;
};

type ExtendedRoutedStatus = RoutedResourceStatus | 'skipped';

type ResourceExecutionState =
  | 'awaiting_approval'
  | 'approved'
  | 'claimed'
  | 'running'
  | 'succeeded'
  | 'failed'
  | 'denied'
  | 'cancelled'
  | 'outcome_unknown';

type ExtendedUsageView = RunResourceUsageView & {
  operation?: 'lab_skill' | 'lab_mcp_tools' | 'lab_mcp_call' | string | null;
  execution_state?: ResourceExecutionState | string | null;
  succeeded_calls?: number | null;
};

type ExtendedRoutedResource = Omit<RunRoutedResourceView, 'status'> & {
  status: ExtendedRoutedStatus;
  selection_feasible?: boolean | null;
  on_demand_available?: boolean | null;
  body_delivered?: boolean | null;
  mcp_bridge_provided?: boolean | null;
  actual_use?: ExtendedUsageView[];
  content_digest?: string | null;
  content_bytes?: number | null;
};

type ExtendedRoutingView = Omit<RunResourceRoutingView, 'resources' | 'usage'> & {
  executor_capabilities?: ExecutorCapabilities | null;
  bridge_attempt_id?: string | null;
  resources: ExtendedRoutedResource[];
  usage: ExtendedUsageView[];
};

type ExtendedWorkerSummary = WorkerResourceSummary & {
  body_delivered_count?: number;
  mcp_bridge_provided_count?: number;
  skipped_count?: number;
  mcp_succeeded_count?: number;
};

type StateTone = 'ok' | 'live' | 'warning' | 'danger' | 'neutral';

type ResourceDimensionCell = {
  key: 'feasible' | 'body' | 'bridge' | 'usage';
  label: string;
  value: string;
  tone: StateTone;
  title?: string;
};

const MODE_LABELS: Record<ResourceRoutingMode, string> = {
  automatic: '自动按需',
  manual: '手动指定',
  none: '不使用资源',
};

const SELECTION_METHOD_LABELS: Record<ResourceSelectionMethod, string> = {
  local_match: '按任务匹配',
  explicit: '按指定清单',
  none: '跳过本次选择',
};

const DELIVERY_LABELS: Record<ResourceDeliveryState, string> = {
  queued: '待送达',
  writing: '送达中',
  accepted: '已送达',
  processed: '已处理',
  failed: '送达失败',
  reconcile: '待核对',
};

const USAGE_STATUS_LABELS: Record<ResourceUsageStatus, string> = {
  running: '进行中',
  succeeded: '已调用',
  awaiting_approval: '待审批',
  denied: '已拒绝',
  failed: '调用失败',
};

const EXECUTION_STATE_LABELS: Record<ResourceExecutionState, string> = {
  awaiting_approval: '待批准',
  approved: '已批准待领取',
  claimed: '已领取待确认',
  running: '进行中',
  succeeded: '有成功结果',
  failed: '调用失败',
  denied: '已拒绝',
  cancelled: '执行前失效',
  outcome_unknown: '结果待核对',
};

function resolveExecutionState(entry: ExtendedUsageView): ResourceExecutionState {
  if (entry.execution_state && entry.execution_state in EXECUTION_STATE_LABELS) {
    return entry.execution_state as ResourceExecutionState;
  }
  return entry.status;
}

function resolveSucceededCalls(entry: ExtendedUsageView): number {
  if (typeof entry.succeeded_calls === 'number' && Number.isFinite(entry.succeeded_calls)) {
    return Math.max(0, entry.succeeded_calls);
  }
  return entry.status === 'succeeded' ? entry.calls : 0;
}

function usageChipClass(entry: ExtendedUsageView): string {
  const exec = resolveExecutionState(entry);
  if (exec === 'succeeded') return 'succeeded';
  if (exec === 'running') return 'running';
  if (exec === 'awaiting_approval' || exec === 'approved' || exec === 'claimed' || exec === 'outcome_unknown') {
    return 'awaiting_approval';
  }
  if (exec === 'denied' || exec === 'failed' || exec === 'cancelled') return 'failed';
  return entry.status;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  return kb < 100 ? `${kb.toFixed(1)} KB` : `${Math.round(kb)} KB`;
}

function resolveBodyDelivered(
  item: ExtendedRoutedResource,
  delivery: ResourceDeliveryState | null,
): boolean | null {
  if (typeof item.body_delivered === 'boolean' || item.body_delivered === null) {
    return item.body_delivered;
  }
  if (item.kind !== 'skill' || item.status !== 'injected') return false;
  if (delivery === 'accepted' || delivery === 'processed') return true;
  if (delivery === 'queued' || delivery === 'writing' || delivery === 'failed') return false;
  return null;
}

function resolveMcpBridgeProvided(item: ExtendedRoutedResource): boolean | null {
  if (typeof item.mcp_bridge_provided === 'boolean' || item.mcp_bridge_provided === null) {
    return item.mcp_bridge_provided;
  }
  if (item.kind !== 'mcp' || item.status === 'skipped') return false;
  return null;
}

function resolveOperation(entry: ExtendedUsageView): 'lab_skill' | 'lab_mcp_tools' | 'lab_mcp_call' {
  if (entry.operation === 'lab_skill' || entry.tool_name === 'lab_skill') return 'lab_skill';
  if (entry.operation === 'lab_mcp_tools' || entry.tool_name === 'lab_mcp_tools') return 'lab_mcp_tools';
  return 'lab_mcp_call';
}

function usageStatusLabel(entry: ExtendedUsageView): string {
  const op = resolveOperation(entry);
  const exec = resolveExecutionState(entry);
  if (exec === 'succeeded') {
    if (op === 'lab_skill') return '已读取';
    if (op === 'lab_mcp_tools') return '已查列表';
    return '已调用';
  }
  if (exec === 'failed' && op === 'lab_skill') return '读取失败';
  if (exec === 'failed' && op === 'lab_mcp_tools') return '查询失败';
  return EXECUTION_STATE_LABELS[exec] ?? USAGE_STATUS_LABELS[entry.status];
}

function routedStatusLabel(
  item: ExtendedRoutedResource,
  delivery: ResourceDeliveryState | null,
  capabilities: ExecutorCapabilities | null | undefined,
): string {
  switch (item.status) {
    case 'injected': {
      const delivered = resolveBodyDelivered(item, delivery);
      if (delivered === true) return '正文已送达';
      if (delivered === false) return delivery === 'failed' ? '正文送达失败' : '正文待送达';
      return '正文送达待核对';
    }
    case 'deferred': {
      const noSkillBridge = item.on_demand_available === false || capabilities?.lab_skill === false;
      return noSkillBridge ? '未内联 · 无读取桥' : '按需读取';
    }
    case 'skipped':
      return item.kind === 'mcp' ? '无桥跳过' : '已跳过';
    case 'failed':
      return item.kind === 'skill' ? '读取失败' : '入口不可用';
    case 'selected': {
      if (item.kind !== 'mcp') return '已选定';
      const bridge = resolveMcpBridgeProvided(item);
      if (bridge === true) return '桥已提供（未预连接）';
      if (bridge === false) return '桥未启用';
      return '已选择 · 桥提供待确认';
    }
  }
}

function sourceLabel(source: RunRoutedResourceView['source']): string | null {
  if (source === 'builtin') return '内置';
  if (source === 'saved') return '自定义';
  return null;
}

function usageToolLabel(entry: ExtendedUsageView): string {
  const op = resolveOperation(entry);
  if (op === 'lab_skill') return '读取方法正文';
  if (op === 'lab_mcp_tools') return '查看工具列表';
  if (entry.tool_name === 'lab_mcp_call') return '调用 MCP 工具';
  return entry.tool_name;
}

function formatObservedTime(value: number | null): string | null {
  if (value === null || !Number.isFinite(value)) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date.toLocaleString('zh-CN', { hour12: false });
}

function executorCapabilityNotice(
  capabilities: ExecutorCapabilities | null | undefined,
  resources: ExtendedRoutedResource[],
): string | null {
  if (capabilities) {
    if (!capabilities.lab_mcp && !capabilities.lab_skill) {
      return '当前执行器无 Lab 工具桥：已跳过 MCP，延期 Skill 无 lab_skill 按需读取通道（完整内联 Skill 正文仍可送达）。';
    }
    if (!capabilities.lab_mcp) {
      return '当前执行器无 Lab MCP 桥：已跳过 MCP，无法经由工具桥调用按需 MCP。';
    }
    if (!capabilities.lab_skill) {
      return '当前执行器无 lab_skill 通道：超预算延期的 Skill 无法按需读取。';
    }
    return null;
  }
  const hasSkippedMcp = resources.some(item => item.kind === 'mcp' && item.status === 'skipped');
  const hasBlockedSkill = resources.some(
    item => item.kind === 'skill' && item.status === 'deferred' && item.on_demand_available === false,
  );
  if (hasSkippedMcp && hasBlockedSkill) {
    return '执行器缺少 Lab 工具桥：MCP 已跳过，延期 Skill 无 lab_skill 按需读取通道。';
  }
  if (hasSkippedMcp) return '执行器缺少 Lab MCP 桥：自动选择已跳过 MCP。';
  if (hasBlockedSkill) return '执行器缺少 lab_skill 通道：延期 Skill 无法按需读取。';
  return null;
}

function summarizeUsageList(entries: ExtendedUsageView[], finished: boolean): { value: string; tone: StateTone } {
  if (!entries.length) {
    return { value: finished ? '未调用' : '尚未调用', tone: 'neutral' };
  }
  const invocations = entries.filter(entry => resolveOperation(entry) === 'lab_mcp_call');
  const discoveries = entries.filter(entry => resolveOperation(entry) === 'lab_mcp_tools');
  const reads = entries.filter(entry => resolveOperation(entry) === 'lab_skill');

  const succeededCalls = invocations.reduce((sum, e) => sum + resolveSucceededCalls(e), 0);
  const runningCalls = invocations.filter(e => resolveExecutionState(e) === 'running').reduce((sum, e) => sum + e.calls, 0);
  const succeededReads = reads.reduce((sum, e) => sum + resolveSucceededCalls(e), 0);
  const runningReads = reads.filter(e => resolveExecutionState(e) === 'running').reduce((sum, e) => sum + e.calls, 0);
  const succeededDiscoveries = discoveries.reduce((sum, e) => sum + resolveSucceededCalls(e), 0);

  const states = entries.map(resolveExecutionState);
  const hasAwaiting = states.includes('awaiting_approval');
  const hasApproved = states.includes('approved');
  const hasClaimed = states.includes('claimed');
  const hasUnknown = states.includes('outcome_unknown');
  const hasDenied = states.includes('denied');
  const hasCancelled = states.includes('cancelled');
  const hasFailed = states.includes('failed');

  if (runningCalls > 0 || runningReads > 0) {
    return { value: runningCalls > 0 ? `调用中 ×${runningCalls}` : `读取中 ×${runningReads}`, tone: 'live' };
  }
  if (hasAwaiting) {
    return { value: '待批准', tone: 'warning' };
  }
  if (hasClaimed) {
    return { value: '已领取待确认', tone: 'warning' };
  }
  if (hasApproved) {
    return { value: '已批准待领取', tone: 'warning' };
  }
  if (succeededCalls > 0) {
    return { value: `已调用 ×${succeededCalls}`, tone: 'ok' };
  }
  if (succeededReads > 0) {
    return { value: `已读正文 ×${succeededReads}`, tone: 'ok' };
  }
  if (hasUnknown) {
    return { value: '结果待核对', tone: 'warning' };
  }
  if (succeededDiscoveries > 0) {
    return {
      value: hasDenied || hasFailed || hasCancelled ? '仅查列表 · 调用未通过' : `仅查列表 ×${succeededDiscoveries}`,
      tone: hasDenied || hasFailed || hasCancelled ? 'warning' : 'neutral',
    };
  }
  if (hasDenied) {
    return { value: '已拒绝', tone: 'danger' };
  }
  if (hasCancelled) {
    return { value: '执行前失效', tone: 'warning' };
  }
  if (hasFailed) {
    return { value: '调用失败', tone: 'danger' };
  }
  return { value: '进行中', tone: 'live' };
}

function buildResourceDimensions(
  item: ExtendedRoutedResource,
  delivery: ResourceDeliveryState | null,
  capabilities: ExecutorCapabilities | null | undefined,
  matchedUsage: ExtendedUsageView[],
  finished: boolean,
): ResourceDimensionCell[] {
  const noSkillBridge = item.on_demand_available === false || capabilities?.lab_skill === false;
  const noMcpBridge = item.status === 'skipped' || item.on_demand_available === false || capabilities?.lab_mcp === false;

  // 1. 选择可行
  const feasible: ResourceDimensionCell = item.status === 'skipped'
    ? { key: 'feasible', label: '选择可行', value: '已跳过（无桥）', tone: 'warning' }
    : item.selection_feasible === false
      ? {
          key: 'feasible',
          label: '选择可行',
          value: item.kind === 'skill' && noSkillBridge ? '不可行（无 lab_skill）' : '不可行',
          tone: 'warning',
        }
      : item.status === 'failed'
        ? { key: 'feasible', label: '选择可行', value: '不可用', tone: 'danger' }
        : item.selection_feasible === true
          ? { key: 'feasible', label: '选择可行', value: '可行', tone: 'ok' }
          : { key: 'feasible', label: '选择可行', value: '待确认', tone: 'neutral' };

  // 2. 正文已送达（仅完整核心 SKILL.md 随输入交付并确认才标已送达）
  let body: ResourceDimensionCell;
  if (item.kind === 'mcp') {
    body = { key: 'body', label: '正文已送达', value: '仅服务入口', tone: 'neutral' };
  } else {
    const delivered = resolveBodyDelivered(item, delivery);
    const sizeText = item.content_bytes != null ? ` (${formatBytes(item.content_bytes)})` : '';
    const digestTitle = item.content_digest ? `核心 SKILL.md SHA-256: ${item.content_digest.slice(0, 12)}` : undefined;
    if (delivered === true) {
      body = { key: 'body', label: '正文已送达', value: `已送达${sizeText}`, tone: 'ok', title: digestTitle };
    } else if (item.status === 'injected') {
      if (delivered === null) {
        body = { key: 'body', label: '正文已送达', value: '待核对', tone: 'warning', title: digestTitle };
      } else if (delivery === 'failed') {
        body = { key: 'body', label: '正文已送达', value: '送达失败', tone: 'danger' };
      } else {
        body = { key: 'body', label: '正文已送达', value: `待送达${sizeText}`, tone: 'live', title: digestTitle };
      }
    } else if (item.status === 'deferred') {
      body = {
        key: 'body',
        label: '正文已送达',
        value: noSkillBridge ? '未内联 · 无按需读取' : '未内联 · 按需读取',
        tone: 'warning',
      };
    } else if (item.status === 'failed') {
      body = { key: 'body', label: '正文已送达', value: '读取失败', tone: 'danger' };
    } else {
      body = { key: 'body', label: '正文已送达', value: '未注入', tone: 'neutral' };
    }
  }

  // 3. MCP 桥已提供
  let bridge: ResourceDimensionCell;
  if (item.kind === 'mcp') {
    const provided = resolveMcpBridgeProvided(item);
    if (noMcpBridge) {
      bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '无 Lab 桥', tone: 'warning' };
    } else if (provided === true) {
      bridge = {
        key: 'bridge',
        label: 'MCP 桥已提供',
        value: '已提供（未预连接）',
        tone: 'ok',
        title: '最新启动尝试已投影 Lab 工具桥；外部 MCP 仅在实际调用时连接。',
      };
    } else if (provided === false) {
      bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '桥未启用', tone: 'warning' };
    } else {
      bridge = {
        key: 'bridge',
        label: 'MCP 桥已提供',
        value: '待确认',
        tone: 'neutral',
        title: '尚未检测到本次运行最新启动尝试的 Lab 桥投影，不能从已选定推断已提供桥。',
      };
    }
  } else if (item.status === 'injected') {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '已内联无需桥', tone: 'neutral' };
  } else if (noSkillBridge) {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '无 lab_skill 桥', tone: 'warning' };
  } else if (item.on_demand_available === true || capabilities?.lab_skill === true) {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: 'lab_skill 可用', tone: 'neutral' };
  } else {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '不适用', tone: 'neutral' };
  }

  // 4. 实际调用
  const usageSummary = summarizeUsageList(matchedUsage, finished);
  const usage: ResourceDimensionCell = {
    key: 'usage',
    label: '实际调用',
    value: usageSummary.value,
    tone: usageSummary.tone,
  };

  return [feasible, body, bridge, usage];
}

function buildOverviewDimensions(routing: ExtendedRoutingView, finished: boolean): ResourceDimensionCell[] {
  const resources = routing.resources;
  const skills = resources.filter(item => item.kind === 'skill');
  const mcps = resources.filter(item => item.kind === 'mcp');
  const skippedOrInfeasible = resources.filter(
    item => item.status === 'skipped' || item.selection_feasible === false,
  ).length;
  const failed = resources.filter(item => item.status === 'failed').length;
  const feasibleCount = resources.length - skippedOrInfeasible - failed;

  // 1. 选择可行
  let feasibleCell: ResourceDimensionCell;
  if (routing.mode === 'none' && !resources.length) {
    feasibleCell = { key: 'feasible', label: '选择可行', value: '本次跳过', tone: 'neutral' };
  } else if (!resources.length) {
    feasibleCell = { key: 'feasible', label: '选择可行', value: '未选定', tone: 'neutral' };
  } else if (skippedOrInfeasible > 0 || failed > 0) {
    feasibleCell = {
      key: 'feasible',
      label: '选择可行',
      value: `${feasibleCount}/${resources.length} 可行`,
      tone: 'warning',
      title: `共 ${resources.length} 项：${feasibleCount} 项可行，${skippedOrInfeasible} 项跳过或无读取桥，${failed} 项失败`,
    };
  } else {
    feasibleCell = { key: 'feasible', label: '选择可行', value: `${resources.length} 项可行`, tone: 'ok' };
  }

  // 2. 正文已送达
  const deliveredSkills = skills.filter(item => resolveBodyDelivered(item, routing.delivery) === true).length;
  const preparedSkills = skills.filter(item => item.status === 'injected').length;
  const deferredSkills = skills.filter(item => item.status === 'deferred').length;
  let bodyCell: ResourceDimensionCell;
  if (!skills.length) {
    bodyCell = { key: 'body', label: '正文已送达', value: '无 Skill', tone: 'neutral' };
  } else if (deliveredSkills > 0 && deliveredSkills === skills.length) {
    bodyCell = { key: 'body', label: '正文已送达', value: `${deliveredSkills}/${skills.length} 已送达`, tone: 'ok' };
  } else if (deliveredSkills > 0) {
    bodyCell = {
      key: 'body',
      label: '正文已送达',
      value: `${deliveredSkills}/${skills.length} 已送达`,
      tone: deferredSkills > 0 ? 'warning' : 'live',
    };
  } else if (preparedSkills > 0) {
    bodyCell = {
      key: 'body',
      label: '正文已送达',
      value: routing.delivery === 'failed'
        ? '送达失败'
        : routing.delivery === 'reconcile'
          ? '待核对'
          : `${preparedSkills} 项待送达`,
      tone: routing.delivery === 'failed' ? 'danger' : routing.delivery === 'reconcile' ? 'warning' : 'live',
    };
  } else {
    bodyCell = {
      key: 'body',
      label: '正文已送达',
      value: deferredSkills > 0 ? `0/${skills.length}（未内联）` : '未送达',
      tone: 'warning',
    };
  }

  // 3. MCP 桥已提供
  const activeMcps = mcps.filter(item => item.status !== 'skipped');
  const skippedMcps = mcps.filter(item => item.status === 'skipped').length;
  const providedMcps = activeMcps.filter(item => resolveMcpBridgeProvided(item) === true).length;
  const disabledBridgeMcps = activeMcps.filter(item => resolveMcpBridgeProvided(item) === false).length;
  let bridgeCell: ResourceDimensionCell;
  if (!mcps.length) {
    if (routing.executor_capabilities && !routing.executor_capabilities.lab_mcp) {
      bridgeCell = { key: 'bridge', label: 'MCP 桥已提供', value: '无 Lab 桥', tone: 'warning' };
    } else {
      bridgeCell = { key: 'bridge', label: 'MCP 桥已提供', value: '无 MCP', tone: 'neutral' };
    }
  } else if (activeMcps.length === 0 && skippedMcps > 0) {
    bridgeCell = { key: 'bridge', label: 'MCP 桥已提供', value: `无桥 · 跳过 ${skippedMcps}`, tone: 'warning' };
  } else if (providedMcps > 0) {
    bridgeCell = {
      key: 'bridge',
      label: 'MCP 桥已提供',
      value: `${providedMcps}/${activeMcps.length} 已提供`,
      tone: skippedMcps > 0 || providedMcps < activeMcps.length ? 'warning' : 'ok',
    };
  } else if (disabledBridgeMcps > 0) {
    bridgeCell = { key: 'bridge', label: 'MCP 桥已提供', value: '桥未启用', tone: 'warning' };
  } else {
    bridgeCell = { key: 'bridge', label: 'MCP 桥已提供', value: '待确认', tone: 'neutral' };
  }

  // 4. 实际调用
  const usageOverall = summarizeUsageList(routing.usage, finished);
  const usageCell: ResourceDimensionCell = {
    key: 'usage',
    label: '实际调用',
    value: usageOverall.value,
    tone: usageOverall.tone,
  };

  return [feasibleCell, bodyCell, bridgeCell, usageCell];
}

export function hasVisibleResourceRouting(
  routing: RunResourceRoutingView | null | undefined,
): routing is RunResourceRoutingView {
  if (!routing) return false;
  const ext = routing as ExtendedRoutingView;
  const hasNoBridgeNotice = Boolean(
    ext.executor_capabilities && (!ext.executor_capabilities.lab_mcp || !ext.executor_capabilities.lab_skill),
  );
  return (
    routing.resources.length > 0
    || routing.usage.length > 0
    || Boolean(routing.notice)
    || routing.mode === 'none'
    || hasNoBridgeNotice
  );
}

export interface FormattedWorkerResourceSummary {
  text: string;
  title: string;
  warning: boolean;
}

export function formatWorkerResourceSummary(
  summary: WorkerResourceSummary | null | undefined,
): FormattedWorkerResourceSummary | null {
  if (!summary) return null;
  const ext = summary as ExtendedWorkerSummary;
  const skippedCount = ext.skipped_count ?? 0;
  const hasAnyCount =
    summary.skill_count > 0
    || summary.mcp_count > 0
    || summary.skill_read_count > 0
    || summary.mcp_used_count > 0
    || skippedCount > 0;
  if (!hasAnyCount && !summary.has_notice && summary.mode !== 'none') return null;

  const warning = summary.has_notice || summary.failed_count > 0 || skippedCount > 0;
  if (summary.mode === 'none' && !hasAnyCount) {
    return {
      text: '不用资源',
      title: summary.has_notice ? '本次运行跳过按需资源选择（包含提醒）' : '本次运行跳过按需资源选择',
      warning,
    };
  }

  const deliveredCount = ext.body_delivered_count;
  const bridgeProvidedCount = ext.mcp_bridge_provided_count;
  const mcpSucceededCount = ext.mcp_succeeded_count;

  const parts: string[] = [];
  if (summary.skill_count > 0) {
    const details = [
      deliveredCount !== undefined
        ? deliveredCount > 0
          ? `${deliveredCount} 已送达`
          : summary.injected_count > 0
            ? `${summary.injected_count} 待送达`
            : ''
        : summary.injected_count > 0
          ? `${summary.injected_count} 注入`
          : '',
      summary.skill_read_count > 0 ? `已读 ${summary.skill_read_count}` : '',
    ].filter(Boolean);
    parts.push(`${summary.skill_count} Skill${details.length ? `（${details.join('，')}）` : ''}`);
  } else if (summary.skill_read_count > 0) {
    parts.push(`临时读取 ${summary.skill_read_count} Skill`);
  }

  if (summary.mcp_count > 0) {
    const mcpDetails = [
      bridgeProvidedCount !== undefined && bridgeProvidedCount > 0 ? `桥 ${bridgeProvidedCount}` : '',
      mcpSucceededCount !== undefined
        ? mcpSucceededCount > 0
          ? `已调用 ${mcpSucceededCount}`
          : ''
        : summary.mcp_used_count > 0
          ? `活动 ${summary.mcp_used_count}`
          : '',
    ].filter(Boolean);
    parts.push(`${summary.mcp_count} MCP${mcpDetails.length ? `（${mcpDetails.join('，')}）` : ''}`);
  } else if (mcpSucceededCount !== undefined && mcpSucceededCount > 0) {
    parts.push(`临时调用 ${mcpSucceededCount} MCP`);
  } else if (mcpSucceededCount === undefined && summary.mcp_used_count > 0) {
    parts.push(`临时访问 ${summary.mcp_used_count} MCP`);
  }

  if (skippedCount > 0) {
    parts.push(`无桥跳过 ${skippedCount}`);
  }
  if (summary.failed_count > 0) {
    parts.push(`${summary.failed_count} 项失败`);
  }

  const text = parts.length > 0 ? `资源：${parts.join(' · ')}` : '资源选择有提醒';
  const titleParts = [
    `模式：${MODE_LABELS[summary.mode]}`,
    summary.skill_count > 0
      ? `Skill ${summary.skill_count} 项（${deliveredCount !== undefined ? `正文已送达 ${deliveredCount}，` : ''}准备注入 ${summary.injected_count}，按需 ${summary.deferred_count}，已读 ${summary.skill_read_count}）`
      : summary.skill_read_count > 0
        ? `临时读取 Skill ${summary.skill_read_count} 项`
        : '',
    summary.mcp_count > 0
      ? `MCP ${summary.mcp_count} 项（${bridgeProvidedCount !== undefined ? `桥已提供 ${bridgeProvidedCount}，` : ''}${mcpSucceededCount !== undefined ? `实际调用成功 ${mcpSucceededCount}` : `服务活动 ${summary.mcp_used_count}`}）`
      : mcpSucceededCount !== undefined && mcpSucceededCount > 0
        ? `临时调用成功 MCP ${mcpSucceededCount} 项`
        : summary.mcp_used_count > 0
          ? `临时访问 MCP ${summary.mcp_used_count} 项`
          : '',
    skippedCount > 0 ? `无桥跳过 ${skippedCount} 项` : '',
    summary.failed_count > 0 ? `失败 ${summary.failed_count} 项` : '',
    summary.has_notice ? '包含资源路由提醒' : '',
  ].filter(Boolean);

  return { text, title: titleParts.join(' · '), warning };
}

function routingCountSummary(routing: ExtendedRoutingView): string {
  const activeResources = routing.resources.filter(item => item.status !== 'skipped');
  const skills = activeResources.filter(item => item.kind === 'skill');
  const delivered = skills.filter(item => resolveBodyDelivered(item, routing.delivery) === true).length;
  const mcps = activeResources.filter(item => item.kind === 'mcp');
  const skipped = routing.resources.filter(item => item.status === 'skipped').length;
  const failed = activeResources.filter(item => item.status === 'failed').length;
  const invokedIds = new Set(
    routing.usage
      .filter(item => {
        const exec = resolveExecutionState(item);
        const op = resolveOperation(item);
        if (op === 'lab_mcp_tools') return false;
        return exec === 'running' || exec === 'succeeded';
      })
      .map(item => `${item.kind}:${item.resource_id}`),
  );
  const pendingApprovalOrClaim = routing.usage.some(item => {
    const exec = resolveExecutionState(item);
    return exec === 'awaiting_approval' || exec === 'approved' || exec === 'claimed';
  });

  if (routing.mode === 'none' && routing.resources.length === 0 && routing.usage.length === 0) {
    return '已跳过本次按需选择';
  }

  const parts: string[] = [];
  if (skills.length > 0) {
    parts.push(`${skills.length} Skill${delivered > 0 ? `（${delivered} 已送达）` : ''}`);
  }
  if (mcps.length > 0) {
    parts.push(`${mcps.length} MCP`);
  }
  if (skipped > 0) {
    parts.push(`${skipped} 项无桥跳过`);
  }
  if (invokedIds.size > 0) {
    parts.push(`实际调用 ${invokedIds.size} 项`);
  } else if (pendingApprovalOrClaim) {
    parts.push('有待确认调用');
  } else if (routing.usage.length > 0) {
    parts.push(`使用记录 ${routing.usage.length} 条`);
  }
  if (failed > 0) {
    parts.push(`${failed} 项失败`);
  }
  return parts.join(' · ') || '本次未选定资源';
}

function StatusIcon({ status }: { status: ExtendedRoutedStatus }) {
  if (status === 'injected') return <CheckCircle2 size={12} aria-hidden/>;
  if (status === 'deferred') return <Clock3 size={12} aria-hidden/>;
  if (status === 'skipped') return <ShieldAlert size={12} aria-hidden/>;
  if (status === 'failed') return <X size={12} aria-hidden/>;
  return null;
}

export default function RunResourceLifecycle({
  routing,
  finished = false,
}: {
  routing: RunResourceRoutingView;
  finished?: boolean;
}) {
  if (!hasVisibleResourceRouting(routing)) return null;

  const ext = routing as ExtendedRoutingView;
  const resourceNames = new Map(ext.resources.map(item => [item.id, item.name]));
  const usageByResource = new Map<string, ExtendedUsageView[]>();
  for (const entry of ext.usage) {
    const key = `${entry.kind}:${entry.resource_id}`;
    const list = usageByResource.get(key);
    if (list) list.push(entry);
    else usageByResource.set(key, [entry]);
  }

  const capabilityNotice = executorCapabilityNotice(ext.executor_capabilities, ext.resources);
  const overviewDimensions = buildOverviewDimensions(ext, finished);
  const showUsageStage =
    ext.usage.length > 0
    || ext.resources.some(
      item => (item.kind === 'mcp' && item.status !== 'skipped') || item.status === 'deferred' || item.status === 'selected',
    );
  const selectedTime = formatObservedTime(ext.selected_at_ms);
  const submeta = [
    ext.selection_method ? SELECTION_METHOD_LABELS[ext.selection_method] : null,
    selectedTime ? `选定于 ${selectedTime}` : null,
    ext.bridge_attempt_id ? '桥状态按最新启动尝试投影' : null,
  ]
    .filter(Boolean)
    .join(' · ');

  return (
    <section className="run-resource-lifecycle" aria-label="本次按需资源">
      <div className="run-resource-header">
        <div className="run-resource-heading">
          <Sparkles size={14} aria-hidden/>
          <strong>本次按需资源</strong>
          <span className={`run-resource-pill is-mode is-mode-${ext.mode}`}>
            {MODE_LABELS[ext.mode]}
          </span>
          <span className="run-resource-pill is-revision">v{ext.revision}</span>
          {ext.delivery && (
            <span className={`run-resource-pill is-delivery is-delivery-${ext.delivery}`}>
              {DELIVERY_LABELS[ext.delivery]}
            </span>
          )}
        </div>
        <span className="run-resource-counts">{routingCountSummary(ext)}</span>
      </div>

      {submeta && <p className="run-resource-submeta">{submeta}</p>}

      <div className="run-resource-overview" role="list" aria-label="资源四态总览">
        {overviewDimensions.map(cell => (
          <div key={cell.key} role="listitem" className={`run-resource-overview-cell is-${cell.tone}`} title={cell.title}>
            <span className="run-resource-overview-label">{cell.label}</span>
            <span className="run-resource-overview-value">{cell.value}</span>
          </div>
        ))}
      </div>

      {capabilityNotice && (
        <div className="run-resource-notice is-capability" role="status">
          <ShieldAlert size={12} aria-hidden/>
          <span>{capabilityNotice}</span>
        </div>
      )}

      {ext.notice && (
        <div className="run-resource-notice" role="status">
          <AlertTriangle size={12} aria-hidden/>
          <span>{ext.notice}</span>
        </div>
      )}

      {ext.mode === 'none' && ext.resources.length === 0 ? (
        <p className="run-resource-empty">
          本次运行不使用按需资源。
        </p>
      ) : ext.resources.length > 0 ? (
        <div className="run-resource-stage">
          <div className="run-resource-stage-heading">
            <h4>选定、交付与桥状态</h4>
            <span>{ext.resources.length} 项</span>
          </div>
          <ul className="run-resource-list">
            {ext.resources.map(item => {
              const matchedUsage = Array.isArray(item.actual_use)
                ? item.actual_use
                : (usageByResource.get(`${item.kind}:${item.id}`) ?? []);
              const origin = sourceLabel(item.source);
              const dimensions = buildResourceDimensions(
                item,
                ext.delivery,
                ext.executor_capabilities,
                matchedUsage,
                finished,
              );
              const statusBadgeClass = item.status === 'injected' && resolveBodyDelivered(item, ext.delivery) !== true
                ? 'deferred'
                : item.status;
              return (
                <li key={item.id} className="run-resource-item" data-status={item.status}>
                  <div className="run-resource-row">
                    <span className={`run-resource-kind is-${item.kind}`}>
                      {item.kind === 'mcp' ? <Plug size={12} aria-hidden/> : <Sparkles size={12} aria-hidden/>}
                      {item.kind === 'mcp' ? 'MCP' : 'Skill'}
                    </span>
                    <strong className="run-resource-name">{item.name}</strong>
                    {item.version && <span className="run-resource-meta-tag">v{item.version}</span>}
                    {origin && <span className="run-resource-meta-tag">{origin}</span>}
                    <span className={`run-resource-status is-${statusBadgeClass}`}>
                      <StatusIcon status={item.status}/>
                      {routedStatusLabel(item, ext.delivery, ext.executor_capabilities)}
                    </span>
                  </div>
                  <div className="run-resource-dimensions" aria-label={`${item.name} 四态明细`}>
                    {dimensions.map(dim => (
                      <span key={dim.key} className={`run-resource-dim is-${dim.tone}`} title={dim.title}>
                        <span className="run-resource-dim-label">{dim.label}</span>
                        <span className="run-resource-dim-value">{dim.value}</span>
                      </span>
                    ))}
                  </div>
                  {item.reason && <p className="run-resource-reason">{item.reason}</p>}
                  {item.detail && <p className="run-resource-detail">{item.detail}</p>}
                  {matchedUsage.length > 0 && (
                    <div className="run-resource-inline-usage" aria-label={`${item.name} 实际使用`}>
                      {matchedUsage.map((entry, idx) => {
                        const chipClass = usageChipClass(entry);
                        const okCalls = resolveSucceededCalls(entry);
                        const callText = okCalls > 0 && okCalls < entry.calls
                          ? `${okCalls}/${entry.calls} 成功`
                          : `×${entry.calls}`;
                        return (
                          <span
                            key={`${entry.operation ?? ''}:${entry.tool_name}:${entry.execution_state ?? entry.status}:${idx}`}
                            className={`run-resource-usage-chip is-${chipClass}`}
                          >
                            <span>{usageToolLabel(entry)}</span>
                            <span className="run-resource-calls">{callText}</span>
                            <span>· {usageStatusLabel(entry)}</span>
                          </span>
                        );
                      })}
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      ) : null}

      {showUsageStage && (
        <div className="run-resource-stage">
          <div className="run-resource-stage-heading">
            <h4>实际调用记录</h4>
            {ext.usage.length > 0 && <span>{ext.usage.length} 条记录</span>}
          </div>
          {ext.usage.length > 0 ? (
            <ul className="run-resource-usage-list">
              {ext.usage.map((entry, idx) => {
                const displayName = resourceNames.get(entry.resource_id) ?? entry.resource_id;
                const op = resolveOperation(entry);
                const chipClass = usageChipClass(entry);
                const okCalls = resolveSucceededCalls(entry);
                const callText = okCalls > 0 && okCalls < entry.calls
                  ? `${okCalls}/${entry.calls} 成功`
                  : `×${entry.calls}`;
                const isBuiltinLabTool = op === 'lab_skill' || op === 'lab_mcp_tools';
                return (
                  <li
                    key={`${entry.resource_id}:${op}:${entry.tool_name}:${idx}`}
                    className="run-resource-usage-item"
                    data-status={chipClass}
                  >
                    <div className="run-resource-row">
                      <span className={`run-resource-kind is-${entry.kind}`}>
                        {entry.kind === 'mcp' ? <Plug size={12} aria-hidden/> : <Sparkles size={12} aria-hidden/>}
                        {entry.kind === 'mcp' ? 'MCP' : 'Skill'}
                      </span>
                      <strong className="run-resource-name">{displayName}</strong>
                      {!entry.selected_initially && (
                        <span className="run-resource-adhoc">
                          {entry.kind === 'skill' ? '临时按需读取' : '临时调用'}
                        </span>
                      )}
                      {op === 'lab_mcp_tools' && (
                        <span className="run-resource-op-tag">工具发现</span>
                      )}
                      {isBuiltinLabTool ? (
                        <span className="run-resource-tool">{usageToolLabel(entry)}</span>
                      ) : (
                        <code className="run-resource-tool-code">{entry.tool_name}</code>
                      )}
                      <span className="run-resource-calls">{callText}</span>
                      <span className={`run-resource-usage-status is-${chipClass}`}>
                        {usageStatusLabel(entry)}
                      </span>
                    </div>
                    {entry.detail && <p className="run-resource-detail">{entry.detail}</p>}
                  </li>
                );
              })}
            </ul>
          ) : (
            <p className="run-resource-empty">
              {finished ? '本次运行未发生额外读取或 MCP 调用' : '尚未发生按需读取或 MCP 调用'}
            </p>
          )}
        </div>
      )}
    </section>
  );
}
