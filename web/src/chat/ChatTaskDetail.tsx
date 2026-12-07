import { useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, RefreshCw } from 'lucide-react';
import { ApiClient, asApiError, type Action, type ApiError, type CommandResponse, type TaskDetail } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import TaskDetailPanel from '../TaskDetailPanel';
import TaskEditor, { type EditorMode } from '../TaskEditor';
import TaskExecution from '../TaskExecution';
import { Button, IconButton, InlineLoading, Notice, ToastHost, publishToast } from '../ui';
import { ContextSurface } from '../ui/ContextSurface';
import { useLabActivity, useLabReconnect } from '../labActivity';
import type { ConfigurationSettingsRequest } from '../shell/useConfigurationReturn';
import type { AgentInstance } from './types';
import { useLatest } from './useCommand';
import type { WorkspaceFileTarget } from '../files/types';

export type ChatTaskTarget = { taskId: string; runId?: string };
const TASK_POLL_ACTIVE_MS = 3_000;
const TASK_POLL_SETTLED_MS = 10_000;
const TASK_POLL_MAX_BACKOFF_MS = 30_000;
const TASK_POLL_LIVE_SAFETY_MS = 45_000;
const TASK_POLL_PUSH_DEBOUNCE_MS = 400;
function taskPollBackoff(failures: number): number {
  return Math.min(TASK_POLL_MAX_BACKOFF_MS, TASK_POLL_ACTIVE_MS * 2 ** Math.max(0, failures - 1));
}
function isSettledTaskStatus(status: TaskDetail['status'] | null | undefined): boolean {
  return status === 'completed' || status === 'cancelled';
}
function newest(current: TaskDetail | null, next: TaskDetail) {
  return current?.id === next.id && BigInt(current.version) > BigInt(next.version) ? current : next;
}

/** A task inspector whose tabs and scroll position survive opening a Run or an editor. */
export default function ChatTaskDetail({ api, projectId, target, instances, connected, visible = true, embedded = false, onPendingChange, returnLabel, onClose, onTask, onRun, onFailure, onRefresh, onConfigureChannels, onOpenFile, onReferenceFile }: {
  api: ApiClient; projectId: string; target: ChatTaskTarget; instances: AgentInstance[]; connected: boolean; visible?: boolean;
  embedded?: boolean; onPendingChange?: (pending: boolean) => void; returnLabel?: string;
  onClose: () => void; onTask: (taskId: string, runId?: string) => void; onRun: (taskId: string, runId: string) => void;
  onFailure: (error: ApiError) => void; onRefresh: () => Promise<void>;
  onConfigureChannels?: (request: ConfigurationSettingsRequest) => void;
  onOpenFile?: (target: WorkspaceFileTarget) => void; onReferenceFile?: (target: WorkspaceFileTarget) => string | void;
}) {
  const active = useLabActivity();
  const reconnect = useLabReconnect();
  const client = useMemo(() => api.forProject(projectId), [api, projectId]);
  const failure = useLatest(onFailure);
  const [task, setTask] = useState<TaskDetail | null>(null);
  const [error, setError] = useState<ApiError | null>(null); const [reading, setReading] = useState(false);
  const [editor, setEditor] = useState<EditorMode | null>(null);
  const [configurationSuspended, setConfigurationSuspended] = useState(false);
  const [executionPending, setExecutionPending] = useState(false); const [panelPending, setPanelPending] = useState(false);
  const pending = !!editor || executionPending || panelPending || configurationSuspended;
  const pendingChange = useLatest(onPendingChange);
  useEffect(() => { pendingChange.current?.(pending); return () => pendingChange.current?.(false); }, [pending, pendingChange]);
  const surfaceVisible = visible && !configurationSuspended;
  const read = useRef<() => Promise<void>>(async () => undefined);
  const taskStatusRef = useRef<{ taskId: string; status: TaskDetail['status'] } | null>(null);
  useEffect(() => {
    if (!active || !surfaceVisible) { setReading(false); return; }
    let live = true;
    let flight: Promise<void> | null = null;
    let timer: number | undefined;
    let pushTimer: number | undefined;
    let failures = 0;
    let authBlocked = false;
    const clearTimer = () => {
      if (timer !== undefined) {
        window.clearTimeout(timer);
        timer = undefined;
      }
    };
    const clearPushTimer = () => {
      if (pushTimer !== undefined) {
        window.clearTimeout(pushTimer);
        pushTimer = undefined;
      }
    };
    const schedule = () => {
      clearTimer();
      if (!live || !connected || authBlocked || document.visibilityState === 'hidden') return;
      const settled = taskStatusRef.current?.taskId === target.taskId && isSettledTaskStatus(taskStatusRef.current.status);
      const delay = failures > 0
        ? taskPollBackoff(failures)
        : getServiceStreamStatus() === 'live'
          ? TASK_POLL_LIVE_SAFETY_MS
          : settled
            ? TASK_POLL_SETTLED_MS
            : TASK_POLL_ACTIVE_MS;
      timer = window.setTimeout(() => {
        timer = undefined;
        if (live && connected && !authBlocked && document.visibilityState !== 'hidden') {
          void load();
        }
      }, delay);
    };
    const schedulePushLoad = () => {
      if (!live || !connected || authBlocked || document.visibilityState === 'hidden') return;
      clearPushTimer();
      pushTimer = window.setTimeout(() => {
        pushTimer = undefined;
        if (live && connected && !authBlocked && document.visibilityState !== 'hidden') {
          void load();
        }
      }, TASK_POLL_PUSH_DEBOUNCE_MS);
    };
    const load = (manual = false) => {
      if (!live) return Promise.resolve();
      if (flight) return flight;
      if (manual) {
        authBlocked = false;
        failures = 0;
      }
      clearTimer();
      clearPushTimer();
      setReading(true);
      flight = client.task(target.taskId).then(next => {
        if (!live) return;
        failures = 0;
        authBlocked = false;
        taskStatusRef.current = { taskId: next.id, status: next.status };
        setTask(current => newest(current, next));
        setError(null);
      }).catch(cause => {
        if (!live) return;
        const next = asApiError(cause);
        if (next.status === 401) {
          authBlocked = true;
        } else {
          failures += 1;
        }
        setError(next);
        failure.current(next);
      }).finally(() => {
        flight = null;
        if (live) {
          setReading(false);
          schedule();
        }
      });
      return flight;
    };
    read.current = () => load(true);
    if (!connected) {
      setReading(false);
      return () => {
        live = false;
        clearTimer();
        clearPushTimer();
        read.current = async () => undefined;
      };
    }
    if (document.visibilityState !== 'hidden') void load();
    const wake = () => {
      if (!live || !connected || authBlocked) return;
      if (document.visibilityState === 'hidden') {
        clearTimer();
        clearPushTimer();
        return;
      }
      failures = 0;
      void load();
    };
    const unsubConv = subscribeServiceEvent('conversation', payload => {
      if (payload.project_id === projectId) schedulePushLoad();
    });
    const unsubResync = subscribeServiceEvent('resync', () => {
      schedulePushLoad();
    });
    const unsubStatus = subscribeServiceStreamStatus(() => {
      if (live && !flight) schedule();
    });
    window.addEventListener('focus', wake);
    document.addEventListener('visibilitychange', wake);
    return () => {
      live = false;
      clearTimer();
      clearPushTimer();
      unsubConv();
      unsubResync();
      unsubStatus();
      read.current = async () => undefined;
      window.removeEventListener('focus', wake);
      document.removeEventListener('visibilitychange', wake);
    };
  }, [client, projectId, target.taskId, active, surfaceVisible, connected, failure]);
  async function refresh() { await Promise.all([read.current(), onRefresh()]); }
  function updated(next: TaskDetail, message: string) {
    taskStatusRef.current = { taskId: next.id, status: next.status };
    setTask(current => newest(current, next));
    publishToast({ id: 'chat-task-saved', message, tone: 'success', durationMs: 5000 });
    void onRefresh().catch(() => undefined);
  }
  function action(value: Action) {
    if (!task || !connected || pending || !surfaceVisible) return;
    setEditor(value === 'revise' ? { kind: 'revise', task } : { kind: 'control', task, action: value });
  }
  function saved(response: CommandResponse) {
    updated(response.task, editor?.kind === 'revise' ? `新修订 r${response.task.current_revision.number} 已保存` : '任务控制已保存');
    setEditor(null);
  }
  function close() { if (!pending) onClose(); }
  return <>
    <ContextSurface embedded={embedded} title="任务详情" active={surfaceVisible} wide className="chat-task-detail-modal" onClose={close} closeDisabled={pending}
      actions={<Button size="sm" variant="quiet" icon={<ArrowLeft size={14}/>} onClick={close} disabled={pending}>{returnLabel ?? (embedded ? '返回' : '返回对话')}</Button>}>
      {error && <div className="chat-task-feedback"><Notice tone="error" role="alert">{error.message}<IconButton size="xs" label="重新读取任务" icon={<RefreshCw size={14}/>} busy={reading} disabled={!active || reading} onClick={() => void read.current()}/></Notice></div>}
      {task ? <TaskDetailPanel inDialog embedded={embedded} visible={surfaceVisible} onPendingChange={setPanelPending} task={task} api={client} projectId={projectId} instances={instances} initialRunId={target.runId}
        onOpenFile={onOpenFile} onReferenceFile={onReferenceFile}
        connected={connected && active && !editor} onClose={close} onAction={action} onFailure={onFailure} onOpenTask={onTask} onOpenRun={onTask} onInspectRun={runId => onRun(task.id, runId)}
        onTaskSaved={next => updated(next, '本次运行的追加用量授权已保存')}
        execution={<TaskExecution api={client} projectId={projectId} task={task} instances={instances} connected={connected && active && !editor} onConfigureChannels={onConfigureChannels} onConfigurationSuspended={setConfigurationSuspended} onPendingChange={setExecutionPending}
          onSaved={(response, value) => updated(response.task, value === 'deliver_revision' ? '新修订已排队，送达与采用状态见运行记录' : value === 'dispatch' ? '当前修订已派发' : '验收结论已保存')}
          onGovernanceSaved={(response, kind) => updated(response.task, { policy: '执行设置已保存', side_effect_check: '副作用核对已保存', authorization_revoke: '未使用的派发授权已撤回' }[kind])} onFailure={onFailure}/>}/>
        : !error && <div className="chat-task-feedback"><InlineLoading>正在读取任务…</InlineLoading></div>}
    </ContextSurface>
    {editor && <TaskEditor mode={editor} api={client} connected={connected && active} authenticationRequired={!!reconnect && (error?.status === 401 || error?.status === 403)} onClose={() => setEditor(null)} onSaved={saved} onFailure={onFailure} onRefresh={refresh} onReconnect={reconnect ?? (() => void refresh())}/>}
    <ToastHost fallback/>
  </>;
}
