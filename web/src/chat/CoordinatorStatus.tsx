import { ChevronDown } from 'lucide-react';
import { useState } from 'react';
import type { ApiClient, ApiError } from '../api';
import NativeProcessResources from '../processes/NativeProcessResources';
import NativeBackgroundWork from '../processes/NativeBackgroundWork';
import NativeQuotaWindows from '../processes/NativeQuotaWindows';
import { CoordinatorProcessLine } from './RestartPrompt';
import type { CoordinatorProcess } from './types';
import type { NativeHeaderObservation } from '../api';
import NativeHeaderCaptureNotice from './NativeHeaderCaptureNotice';

/**
 * How the header prints a state (styling only): healthy idle and finished states print nothing, work in progress gets
 * the live dot, exceptions are amber or red text. The label itself stays in the live region either way.
 */
function stateTone(label: string, process?: CoordinatorProcess | null) {
  if (/失败/.test(label)) return 'danger';
  if (process?.state === 'needs_attention' || process?.state === 'stopping' || /待核对|需核对|预算限制|暂停|等待问题|等待执行审批|待恢复|尚未确认|未确认|已中断|停止中|故障后|等待重试|自动继续已用完|结果未知/.test(label)) return 'warning';
  if (/排队中|等待在途费用结算|等待原生启动|Agent 正在重试/.test(label)) return 'quiet';
  if (/已完成|已结束|已收到原生输出|原生会话已登记/.test(label)) return 'quiet';
  if (process?.state === 'running' || process?.state === 'starting' || process?.state === 'restarting' || /^正在|^执行中/.test(label)) return 'live';
  return undefined;
}

function isIdleHealthyHeaderState(
  label: string,
  process?: CoordinatorProcess | null,
  headerCapture?: NativeHeaderObservation | null,
) {
  if (headerCapture?.gaps?.length) return false;
  if (process && process.state !== 'ready' && process.state !== 'not_started') return false;
  if (process?.reason) return false;
  const trimmed = label.trim();
  if (!trimmed) return true;
  return /^(?:该轮)?(?:已完成|已结束)$|^已收到原生输出$|^原生会话已登记$|^已选定 · 尚未启动$/.test(trimmed);
}

/** The observable conversation state is primary; native process details are available on demand. */
export default function CoordinatorStatus({ label, process, explain = false, compact = true, api, projectId, connected = false, visible = true, instanceId, onFailure, headerCapture }: { label: string; process?: CoordinatorProcess | null; explain?: boolean; compact?: boolean; api?: ApiClient; projectId?: string; connected?: boolean; visible?: boolean; instanceId?: string | null; onFailure?: (error: ApiError) => void; headerCapture?: NativeHeaderObservation | null }) {
  const [open, setOpen] = useState(false);
  const tone = stateTone(label, process);
  const disconnected = Boolean(api && projectId && !connected);
  const processHealthyIdle = !process || process.state === 'ready' || process.state === 'not_started';
  if (compact && !disconnected && tone !== 'danger' && tone !== 'warning' && tone !== 'live' && (processHealthyIdle && !explain || isIdleHealthyHeaderState(label, process, headerCapture))) {
    return null;
  }
  const resources = api && projectId && <>
    <NativeProcessResources api={api} projectId={projectId} scope={{ kind: 'coordinator' }} connected={connected} visible={open && visible} instanceId={instanceId} sessionId={process?.session_id} refreshKey={process?.state} onFailure={onFailure}/>
    <NativeBackgroundWork api={api} projectId={projectId} scope={{ kind: 'coordinator' }} connected={connected} visible={open && visible} instanceId={instanceId} sessionId={process?.session_id} refreshKey={process?.state} onFailure={onFailure}/>
    <NativeQuotaWindows api={api} projectId={projectId} scope={{ kind: 'coordinator' }} connected={connected} visible={open && visible} instanceId={instanceId} sessionId={process?.session_id} refreshKey={process?.state} onFailure={onFailure}/>
    <NativeHeaderCaptureNotice value={headerCapture}/>
  </>;
  if (!process) return <span className="conversation-state" data-tone={tone} role="status" title={label}>{label}</span>;
  return <details className="conversation-status-details" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary aria-label={`查看主控状态：${label}`} title={label}><span className={`conversation-state state-${process.state}`} data-tone={tone} role="status"><i aria-hidden/>{label}</span><ChevronDown size={12} aria-hidden/></summary>
    <div className="conversation-status-popover"><strong>原生进程</strong><CoordinatorProcessLine process={process}/>{resources}</div>
  </details>;
}
