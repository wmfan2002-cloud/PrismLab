import { AlertTriangle, Check, ChevronDown, ChevronRight, Clock3, Plug, ShieldAlert, Sparkles, X } from 'lucide-react';
import ChatMessage from './ChatMessage';
import { messageRetirement } from './messageDelivery';
import type { Message } from './types';

type ResourceState = 'selected' | 'injected' | 'deferred' | 'failed' | 'skipped';
type ExecutorCapabilities = {
  lab_mcp: boolean;
  lab_skill: boolean;
};
type RoutedResource = {
  id: string;
  kind: 'skill' | 'mcp';
  name: string;
  version: string | null;
  source: string | null;
  reason: string;
  status: ResourceState;
  detail: string | null;
  selectionFeasible: boolean | null;
  onDemandAvailable: boolean | null;
  contentDigest: string | null;
  contentBytes: number | null;
};
type ResourceRouting = {
  instanceId: string;
  mode: 'automatic' | 'manual' | 'none';
  revision: number;
  resources: RoutedResource[];
  notice: string | null;
  selectedAt: number | null;
  selectionMethod: 'local_match' | 'explicit' | 'none' | null;
  executorCapabilities: ExecutorCapabilities | null;
  receipt: 'pending' | 'sending' | 'received' | 'failed' | 'uncertain' | 'retired';
};
type SkillInjection = {
  id: string;
  name: string;
  version: string | null;
  reason: string;
  body: string;
  contentDigest: string | null;
  contentBytes: number | null;
};
type DimensionTone = 'ok' | 'live' | 'warning' | 'danger' | 'neutral';
type ResourceDimension = {
  key: 'feasible' | 'body' | 'bridge' | 'usage';
  label: string;
  value: string;
  tone: DimensionTone;
  title?: string;
};

const recordOf = (value: unknown): value is Record<string, unknown> => !!value && typeof value === 'object' && !Array.isArray(value);
const text = (value: unknown, maximum: number): value is string => typeof value === 'string' && value.trim().length > 0 && value.length <= maximum && !/[\u0000-\u001f\u007f]/.test(value);
const optionalBool = (value: unknown): boolean | null | undefined =>
  value === undefined ? undefined : value === null ? null : typeof value === 'boolean' ? value : undefined;
const validOptionalBool = (value: unknown): boolean => value === undefined || value === null || typeof value === 'boolean';
const validOptionalBytes = (value: unknown): boolean =>
  value === undefined || value === null || (Number.isSafeInteger(value) && (value as number) >= 0);
const ROUTING_FIELDS = new Set([
  'kind',
  'version',
  'task_id',
  'run_id',
  'instance_id',
  'revision',
  'mode',
  'resources',
  'injections',
  'notice',
  'selected_at_ms',
  'selection_method',
  'executor_capabilities',
]);
const RESOURCE_FIELDS = new Set([
  'id',
  'kind',
  'name',
  'version',
  'source',
  'reason',
  'status',
  'detail',
  'selection_feasible',
  'on_demand_available',
  'content_digest',
  'content_bytes',
]);
const INJECTION_FIELDS = new Set(['id', 'name', 'version', 'reason', 'body', 'content_digest', 'content_bytes']);
const CAPABILITY_FIELDS = new Set(['lab_mcp', 'lab_skill']);

function parseExecutorCapabilities(value: unknown): ExecutorCapabilities | null | false {
  if (value === undefined || value === null) return null;
  if (!recordOf(value) || Object.keys(value).some(key => !CAPABILITY_FIELDS.has(key))) return false;
  if (typeof value.lab_mcp !== 'boolean' || typeof value.lab_skill !== 'boolean') return false;
  return { lab_mcp: value.lab_mcp, lab_skill: value.lab_skill };
}

/** Recognize only the versioned Lab record bound to this exact Task and Run. */
export function resourceRoutingMessage(message: Message): ResourceRouting | null {
  if (message.author !== 'lab' || message.kind !== 'status' || !message.task_id || !message.run_id
    || (message.target_run != null && message.target_run !== message.run_id) || message.text.length > 1024 * 1024) return null;
  try {
    const value: unknown = JSON.parse(message.text);
    if (!recordOf(value) || value.kind !== 'resource_routing' || value.version !== 1
      || Object.keys(value).some(key => !ROUTING_FIELDS.has(key))
      || value.task_id !== message.task_id || value.run_id !== message.run_id
      || !text(value.instance_id, 512)
      || message.recipient !== value.instance_id || !message.delivery_applicable
      || !Number.isInteger(value.revision) || (value.revision as number) < 1
      || !['automatic', 'manual', 'none'].includes(String(value.mode))
      || value.notice != null && !text(value.notice, 4096)
      || value.selected_at_ms != null && (!Number.isSafeInteger(value.selected_at_ms) || (value.selected_at_ms as number) < 0 || (value.selected_at_ms as number) > 8.64e15)
      || value.selection_method != null && !['local_match', 'explicit', 'none'].includes(String(value.selection_method))
      || !Array.isArray(value.resources)
      || (value.mode === 'none' && value.resources.length > 0)
      || (value.injections !== undefined && (!Array.isArray(value.injections) || value.injections.length > value.resources.length))) return null;
    const executorCapabilities = parseExecutorCapabilities(value.executor_capabilities);
    if (executorCapabilities === false) return null;

    const resources: RoutedResource[] = [];
    const resourceIds = new Set<string>();
    for (const item of value.resources) {
      if (!recordOf(item) || Object.keys(item).some(key => !RESOURCE_FIELDS.has(key))
        || !text(item.id, 96) || !text(item.name, 240)
        || !['skill', 'mcp'].includes(String(item.kind))
        || item.version !== null && !text(item.version, 64)
        || item.source != null && !text(item.source, 2048)
        || !text(item.reason, 2048)
        || !['selected', 'injected', 'deferred', 'failed', 'skipped'].includes(String(item.status))
        || item.detail !== null && !text(item.detail, 2048)
        || !validOptionalBool(item.selection_feasible)
        || !validOptionalBool(item.on_demand_available)
        || (item.content_digest != null && !text(item.content_digest, 128))
        || !validOptionalBytes(item.content_bytes)
        || item.kind === 'mcp' && item.status === 'injected'
        || resourceIds.has(item.id)) return null;
      resourceIds.add(item.id);
      resources.push({
        id: item.id,
        kind: item.kind as RoutedResource['kind'],
        name: item.name,
        version: item.version as string | null,
        source: item.source as string | null | undefined ?? null,
        reason: item.reason,
        status: item.status as ResourceState,
        detail: item.detail as string | null,
        selectionFeasible: optionalBool(item.selection_feasible) ?? null,
        onDemandAvailable: optionalBool(item.on_demand_available) ?? null,
        contentDigest: (item.content_digest as string | null | undefined) ?? null,
        contentBytes: (item.content_bytes as number | null | undefined) ?? null,
      });
    }
    // `injections` carries complete Skill bodies to the executor. Validate the
    // receipt, then deliberately discard the bodies before rendering anything.
    if (value.injections !== undefined) {
      const injections: SkillInjection[] = [];
      const injectionIds = new Set<string>();
      for (const item of value.injections) {
        if (!recordOf(item) || Object.keys(item).some(key => !INJECTION_FIELDS.has(key))
          || !text(item.id, 96) || !text(item.name, 240)
          || item.version !== null && !text(item.version, 64)
          || !text(item.reason, 2048) || typeof item.body !== 'string'
          || !item.body.length
          || (item.content_digest != null && !text(item.content_digest, 128))
          || !validOptionalBytes(item.content_bytes)
          || injectionIds.has(item.id)) return null;
        injectionIds.add(item.id);
        injections.push({
          id: item.id,
          name: item.name,
          version: item.version as string | null,
          reason: item.reason,
          body: item.body,
          contentDigest: (item.content_digest as string | null | undefined) ?? null,
          contentBytes: (item.content_bytes as number | null | undefined) ?? null,
        });
      }
      const injected = resources.filter(item => item.kind === 'skill' && item.status === 'injected');
      if (injected.length !== injections.length || injected.some(resource => !injections.some(skill =>
        skill.id === resource.id && skill.version === resource.version && skill.reason === resource.reason))) return null;
    }
    if (value.injections === undefined && resources.some(item => item.status === 'injected')) return null;
    const receipt: ResourceRouting['receipt'] = message.delivery === 'accepted' || message.delivery === 'processed'
      ? 'received'
      : message.delivery === 'failed' ? 'failed'
      : message.delivery === 'reconcile' ? 'uncertain'
      : message.delivery === 'writing' ? 'sending'
      : messageRetirement(message) ? 'retired' : 'pending';
    return {
      instanceId: value.instance_id,
      mode: value.mode as ResourceRouting['mode'],
      revision: value.revision as number,
      resources,
      notice: value.notice as string | null | undefined ?? null,
      selectedAt: value.selected_at_ms as number | null | undefined ?? null,
      selectionMethod: value.selection_method as ResourceRouting['selectionMethod'] | undefined ?? null,
      executorCapabilities,
      receipt,
    };
  } catch {
    return null;
  }
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  return kb < 100 ? `${kb.toFixed(1)} KB` : `${Math.round(kb)} KB`;
}

function bridgeCapabilityNotice(
  capabilities: ExecutorCapabilities | null,
  resources: RoutedResource[],
): string | null {
  if (capabilities) {
    if (!capabilities.lab_mcp && !capabilities.lab_skill) {
      return '当前执行器无 Lab 工具桥：已跳过 MCP，延期 Skill 无 lab_skill 按需读取通道。';
    }
    if (!capabilities.lab_mcp) {
      return '当前执行器无 Lab MCP 桥：已跳过 MCP，无法调用按需 MCP。';
    }
    if (!capabilities.lab_skill) {
      return '当前执行器无 lab_skill 通道：延期 Skill 无法按需读取。';
    }
    return null;
  }
  const hasSkippedMcp = resources.some(item => item.kind === 'mcp' && item.status === 'skipped');
  const hasBlockedDeferredSkill = resources.some(
    item => item.kind === 'skill' && item.status === 'deferred' && item.onDemandAvailable === false,
  );
  if (hasSkippedMcp && hasBlockedDeferredSkill) {
    return '执行器缺少 Lab 工具桥：部分 MCP 已跳过，延期 Skill 无 lab_skill 读取通道。';
  }
  if (hasSkippedMcp) return '执行器缺少 Lab MCP 桥：已跳过不可调用的 MCP。';
  if (hasBlockedDeferredSkill) return '执行器缺少 lab_skill 通道：延期 Skill 无法按需读取。';
  return null;
}

function statusCopy(
  item: RoutedResource,
  receipt: ResourceRouting['receipt'],
  capabilities: ExecutorCapabilities | null,
) {
  if (item.status === 'skipped') {
    return item.kind === 'mcp' ? '已跳过 · 执行器无 Lab MCP 桥' : '已跳过';
  }
  if (item.status === 'failed') return item.kind === 'skill' ? '未注入 · 正文读取失败' : 'MCP 入口不可用';
  if (item.status === 'deferred') {
    if (item.kind === 'skill') {
      const noSkillBridge = item.onDemandAvailable === false || capabilities?.lab_skill === false;
      return noSkillBridge ? '未注入 · 无 lab_skill 按需读取通道' : '未注入 · 留待需要时读取';
    }
    return 'MCP 入口未提供';
  }
  if (receipt === 'failed') return '发送失败 · 尚未送达';
  if (receipt === 'uncertain') return '送达结果待核对';
  if (receipt === 'retired') return '未送达 · 原运行已结束';
  if (item.status === 'injected') return receipt === 'received' ? '已注入 · 完整 SKILL.md 已送达' : '完整 SKILL.md 已准备 · 待送达';
  if (item.status === 'selected') return item.kind === 'mcp'
    ? receipt === 'received' ? '服务入口已送达 · 派发时未连接' : '服务入口已准备 · 待送达'
    : '已选 · 正文未注入';
  return '已选';
}

function resourceDimensions(
  item: RoutedResource,
  receipt: ResourceRouting['receipt'],
  capabilities: ExecutorCapabilities | null,
): ResourceDimension[] {
  const noSkillBridge = item.onDemandAvailable === false || capabilities?.lab_skill === false;
  const noMcpBridge = item.status === 'skipped' || item.onDemandAvailable === false || capabilities?.lab_mcp === false;

  const feasible: ResourceDimension = item.status === 'skipped'
    ? { key: 'feasible', label: '选择可行', value: '已跳过（无桥）', tone: 'warning' }
    : item.selectionFeasible === false
      ? {
          key: 'feasible',
          label: '选择可行',
          value: item.kind === 'skill' && noSkillBridge ? '不可行（无 lab_skill）' : '不可行',
          tone: 'warning',
        }
      : item.status === 'failed'
        ? { key: 'feasible', label: '选择可行', value: '读取失败', tone: 'danger' }
        : item.selectionFeasible === true
          ? { key: 'feasible', label: '选择可行', value: '可行', tone: 'ok' }
          : { key: 'feasible', label: '选择可行', value: '待确认', tone: 'neutral' };

  let body: ResourceDimension;
  if (item.kind === 'mcp') {
    body = { key: 'body', label: '正文已送达', value: '仅服务入口', tone: 'neutral' };
  } else if (item.status === 'injected') {
    const sizeText = item.contentBytes != null ? ` · ${formatBytes(item.contentBytes)}` : '';
    const digestTitle = item.contentDigest ? `完整 SKILL.md SHA-256: ${item.contentDigest.slice(0, 12)}` : undefined;
    if (receipt === 'received') {
      body = { key: 'body', label: '正文已送达', value: `已送达${sizeText}`, tone: 'ok', title: digestTitle };
    } else if (receipt === 'failed') {
      body = { key: 'body', label: '正文已送达', value: '发送失败', tone: 'danger' };
    } else if (receipt === 'uncertain') {
      body = { key: 'body', label: '正文已送达', value: '待核对', tone: 'warning' };
    } else if (receipt === 'retired') {
      body = { key: 'body', label: '正文已送达', value: '未送达', tone: 'warning' };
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
    body = { key: 'body', label: '正文已送达', value: '未送达', tone: 'danger' };
  } else {
    body = { key: 'body', label: '正文已送达', value: '未注入', tone: 'neutral' };
  }

  let bridge: ResourceDimension;
  if (item.kind === 'mcp') {
    if (noMcpBridge) {
      bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '无 Lab 桥', tone: 'warning' };
    } else if (item.status === 'failed' || item.status === 'deferred') {
      bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '未提供', tone: 'warning' };
    } else if (receipt === 'received') {
      bridge = {
        key: 'bridge',
        label: 'MCP 桥已提供',
        value: '待确认 · 见运行投影',
        tone: 'neutral',
        title: '派发时仅送达服务入口，不能从已送达推断已提供 Lab 桥；请查看运行资源记录。',
      };
    } else if (receipt === 'failed') {
      bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '未送达', tone: 'danger' };
    } else {
      bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '待送达', tone: 'neutral' };
    }
  } else if (item.status === 'injected') {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '正文已内联', tone: 'neutral' };
  } else if (noSkillBridge) {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '无 lab_skill 桥', tone: 'warning' };
  } else if (item.onDemandAvailable === true || capabilities?.lab_skill === true) {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: 'lab_skill 可用', tone: 'neutral' };
  } else {
    bridge = { key: 'bridge', label: 'MCP 桥已提供', value: '不适用', tone: 'neutral' };
  }

  const usage: ResourceDimension = item.status === 'skipped' || item.status === 'failed'
    ? { key: 'usage', label: '实际调用', value: '未调用', tone: 'neutral' }
    : { key: 'usage', label: '实际调用', value: '见运行详情', tone: 'neutral' };

  return [feasible, body, bridge, usage];
}

function counts(resources: RoutedResource[], mode: ResourceRouting['mode']) {
  const skills = resources.filter(item => item.kind === 'skill');
  const mcps = resources.filter(item => item.kind === 'mcp');
  const skipped = resources.filter(item => item.status === 'skipped').length;
  const activeSkills = skills.filter(item => item.status !== 'skipped');
  const activeMcps = mcps.filter(item => item.status !== 'skipped');
  const notInjected = activeSkills.filter(item => item.status !== 'injected').length;
  const mcpsNotProvided = activeMcps.filter(item => item.status === 'failed' || item.status === 'deferred').length;
  const noMatch = mode === 'automatic' ? '未匹配到适用资源' : mode === 'manual' ? '未选择资源' : '本次跳过资源选择';
  if (!resources.length) return noMatch;
  const heading = [skills.length ? `${skills.length} 个 Skill` : '', mcps.length ? `${mcps.length} 个 MCP` : ''].filter(Boolean).join('、');
  const parts = [
    skipped ? `${skipped} 项无桥跳过` : '',
    notInjected ? `${notInjected} 个 Skill 未注入` : '',
    mcpsNotProvided ? `${mcpsNotProvided} 个 MCP 入口未提供` : '',
  ].filter(Boolean);
  return `${heading}${parts.length ? ` · ${parts.join(' · ')}` : ''}`;
}

/** Compact Run record; selection, full Skill injection, bridge availability, and actual use remain distinct. */
export default function ResourceRoutingMessage({ messageId, value, recipientLabel, taskLabel, onOpenTask }: {
  messageId: string; value: ResourceRouting; recipientLabel?: string; taskLabel?: string; onOpenTask?: () => void;
}) {
  const title = `查看资源 · r${value.revision}`;
  const resources = value.resources;
  const summary = !resources.length && value.notice ? '本次资源选择未完成' : counts(resources, value.mode);
  const delivery = `${receiptLabel(value.receipt)} · ${recipientLabel ?? '执行者'}`;
  const capabilityNotice = bridgeCapabilityNotice(value.executorCapabilities, resources);
  const hasFeasibilityWarning = resources.some(
    item => item.status === 'failed'
      || item.status === 'deferred'
      || item.status === 'skipped'
      || item.selectionFeasible === false,
  );
  const hasWarnings = Boolean(value.notice) || hasFeasibilityWarning || (Boolean(capabilityNotice) && resources.length > 0);
  const isRoutine = value.receipt === 'received' && !hasWarnings;

  const auditLine = [
    value.selectionMethod === 'local_match' ? '按任务匹配' : value.selectionMethod === 'explicit' ? '按指定清单选择' : value.selectionMethod === 'none' ? '跳过本次选择' : '',
    value.selectedAt !== null ? `选择时间 ${new Date(value.selectedAt).toLocaleString('zh-CN', { hour12: false })}` : '',
  ].filter(Boolean).join(' · ');

  const resourceList = resources.length > 0 && <ul>
    {resources.map(item => {
      const dims = resourceDimensions(item, value.receipt, value.executorCapabilities);
      const liState = item.status === 'injected' && value.receipt !== 'received'
        ? 'pending'
        : item.selectionFeasible === false && item.status !== 'failed'
          ? 'skipped'
          : item.status;
      return <li key={item.id} data-state={liState}>
        <div className="resource-routing-row">
          {item.status === 'injected' && value.receipt === 'received'
            ? <Check size={14} aria-hidden/>
            : item.status === 'skipped'
              ? <ShieldAlert size={14} aria-hidden/>
              : item.status === 'deferred' || item.status === 'injected'
                ? <Clock3 size={14} aria-hidden/>
                : item.status === 'failed'
                  ? <X size={14} aria-hidden/>
                  : item.kind === 'mcp'
                    ? <Plug size={14} aria-hidden/>
                    : <Sparkles size={14} aria-hidden/>}
          <strong>{item.name}</strong>
          <span>{item.kind === 'skill' ? 'Skill' : 'MCP'}{item.version ? ` · v${item.version}` : ''}{item.source ? ` · ${sourceLabel(item.source)}` : ''}</span>
        </div>
        <p>{statusCopy(item, value.receipt, value.executorCapabilities)}</p>
        <div className="resource-routing-dimensions" aria-label={`${item.name} 四态状态`}>
          {dims.map(dim => (
            <span key={dim.key} className={`resource-routing-dim is-${dim.tone}`} title={dim.title}>
              <span className="resource-routing-dim-label">{dim.label}</span>
              <span className="resource-routing-dim-value">{dim.value}</span>
            </span>
          ))}
        </div>
        <p className="resource-routing-reason">{item.reason}</p>
        {item.detail && <p className="resource-routing-detail">{item.detail}</p>}
      </li>;
    })}
  </ul>;

  if (isRoutine) {
    const injectedSkills = resources.filter(item => item.kind === 'skill' && item.status === 'injected');
    const selectedSkills = resources.filter(item => item.kind === 'skill' && item.status !== 'injected');
    const mcps = resources.filter(item => item.kind === 'mcp');
    const prefix = value.mode === 'manual' ? '指定' : '按需';
    const stripParts = [
      injectedSkills.length > 0 ? `正文已送达 ${injectedSkills.length} Skill` : '',
      selectedSkills.length > 0 ? `选用 ${selectedSkills.length} Skill` : '',
      mcps.length > 0 ? `提供入口 ${mcps.length} MCP` : '',
    ].filter(Boolean);
    const stripLabel = stripParts.length > 0
      ? `${prefix} · ${stripParts.join(' · ')}`
      : value.mode === 'automatic'
        ? '按需资源 · 未匹配到适用资源'
        : value.mode === 'manual'
          ? '指定资源 · 未选择资源'
          : '本次跳过资源选择';

    return <details className="resource-routing-strip" data-transcript-anchor={`message:${messageId}`}>
      <summary className="resource-routing-strip-summary">
        {mcps.length > 0 && injectedSkills.length === 0 && selectedSkills.length === 0 ? <Plug size={12} aria-hidden/> : <Sparkles size={12} aria-hidden/>}
        <span className="resource-routing-strip-label">{stripLabel}</span>
        <span className="resource-routing-strip-action">查看<ChevronRight size={12} aria-hidden/></span>
      </summary>
      <div className="resource-routing-strip-body">
        <p className="resource-routing-audit">{[modeLabel(value.mode), delivery, `r${value.revision}`, auditLine].filter(Boolean).join(' · ')}</p>
        {capabilityNotice && <p className="resource-routing-capability-note" role="status"><AlertTriangle size={12} aria-hidden/><span>{capabilityNotice}</span></p>}
        {resourceList}
        {onOpenTask && <button type="button" className="text-button message-task-link" onClick={onOpenTask}>{taskLabel ? `查看任务 · ${taskLabel}` : '查看相关任务'}</button>}
      </div>
    </details>;
  }

  return <ChatMessage
    anchorKey={`message:${messageId}`}
    author={modeLabel(value.mode)}
    role="system"
    eventKind="status"
    content={summary}
    statusLabel={delivery}
    relatedWork={taskLabel}
    onOpenWork={onOpenTask}
    contentView={<>
      <p className="resource-routing-summary">{summary}</p>
      {capabilityNotice && <p className="resource-routing-capability-note" role="status"><AlertTriangle size={12} aria-hidden/><span>{capabilityNotice}</span></p>}
      {value.notice && <p className="resource-routing-notice">{value.notice}</p>}
      {(resources.length > 0 || value.selectedAt !== null || value.selectionMethod !== null) && <details className="resource-routing-details">
          <summary><ChevronDown size={14} aria-hidden/>{title}</summary>
          {auditLine && <p className="resource-routing-audit">{auditLine}</p>}
          {resourceList}
      </details>}
    </>}
  />;
}

function modeLabel(mode: ResourceRouting['mode']) {
  return mode === 'automatic' ? '自动资源选择' : mode === 'manual' ? '指定资源' : '本次资源选择';
}

function sourceLabel(source: string) {
  return source === 'builtin' ? '内置' : source === 'saved' ? '已保存' : source;
}

function receiptLabel(receipt: ResourceRouting['receipt']) {
  if (receipt === 'received') return '已送达';
  if (receipt === 'failed') return '发送失败';
  if (receipt === 'uncertain') return '送达待核对';
  if (receipt === 'sending') return '发送中';
  if (receipt === 'retired') return '未送达 · 原运行已结束';
  return '待发送';
}
