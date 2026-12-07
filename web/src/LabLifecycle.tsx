import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { ArrowLeft, Check, DoorOpen, LoaderCircle, Power, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError, newId } from './api';
import { getRuntimeConnection, useRuntimeConnection } from './runtimeConnection';
import { LabActivityContext, type LabWork } from './labActivity';
import type { ServiceSnapshot, ShutdownFinish, ShutdownRecord, ShutdownRetry, ShutdownWrite } from './serviceTypes';
import { Modal, Prism } from './ui';
import { useDesktopExit, type DesktopExitRequest, type DesktopExitState } from './desktopExit';
import { isDesktopShell, useIsDesktopShell } from './settings/preferences';
import { DesktopCloseDialogHost, type DesktopCloseAction } from './shell/DesktopCloseDialog';
import { rawError } from './settings/ErrorNotice';
import TechnicalDetails from './chat/TechnicalDetails';

type Mode = 'closed' | 'confirm' | 'left' | 'exited' | 'saved';
type Operation =
  | { kind: 'shutdown'; body: ShutdownWrite }
  | { kind: 'finish'; commandId: string; body: ShutdownFinish }
  | { kind: 'retry'; commandId: string; body: ShutdownRetry };

// The project chat and the standalone task workbench share one exit owner when
// nested, while keeping both existing entry points usable independently.
export function LabLifecycleScope({ api, children, onReconnect, checkOnStart = false }: {
  api: ApiClient;
  children: ReactNode;
  onReconnect?: (token: string) => void;
  checkOnStart?: boolean;
}) {
  const current = useContext(LabActivityContext);
  return current ? <>{children}</> : <LabLifecycle api={api} onReconnect={onReconnect} checkOnStart={checkOnStart}>{children}</LabLifecycle>;
}

/** Shown in the web header & system settings; hidden automatically inside the desktop Tauri shell. */
export function LabExitButton() {
  const lifecycle = useContext(LabActivityContext);
  const isDesktop = useIsDesktopShell();
  if (isDesktop || !lifecycle) return null;
  return (
    <button
      type="button"
      className="button quiet lab-exit-button"
      title="退出 Lab"
      onClick={event => lifecycle.openExit(event.currentTarget)}
    >
      <DoorOpen size={16} aria-hidden/>
      <span className="button-label">退出 Lab</span>
    </button>
  );
}

/** Lives below the shell header so the retained draft remains fully readable. */
export function LabRetainedNotice() {
  const lifecycle = useContext(LabActivityContext);
  return lifecycle?.endNotice && (
    <div className="lab-service-ended-notice" role="status">
      <span>本地服务已经结束。草稿和当前页面保留。</span>
      <div>
        <button className="text-button" onClick={event => lifecycle.openExit(event.currentTarget)}>查看退出状态</button>
        {lifecycle.endNotice.dismiss && <button className="text-button" onClick={lifecycle.endNotice.dismiss}>收起提示</button>}
      </div>
    </div>
  );
}

function LabLifecycle({ api, children, onReconnect, checkOnStart }: {
  api: ApiClient;
  children: ReactNode;
  onReconnect?: (token: string) => void;
  checkOnStart: boolean;
}) {
  const apiRef = useRef(api);
  apiRef.current = api;
  const [mode, setMode] = useState<Mode>('closed');
  const [snapshot, setSnapshot] = useState<ServiceSnapshot | null>(null);
  const snapshotRef = useRef<ServiceSnapshot | null>(null);
  const [started, setStarted] = useState(false);
  const startedRef = useRef(false);
  const [reading, setReading] = useState(false);
  const readFlight = useRef(false);
  const readGeneration = useRef(0);
  const queuedRead = useRef<number | null>(null);
  const [writing, setWriting] = useState(false);
  const writeFlight = useRef(false);
  const [readError, setReadError] = useState<ApiError | null>(null);
  const [writeError, setWriteError] = useState<ApiError | null>(null);
  const [uncertain, setUncertain] = useState(false);
  const uncertainRef = useRef(false);
  const [operation, setOperation] = useState<Operation | null>(null);
  const pending = useRef<Operation | null>(null);
  const expectedService = useRef<string | null>(null);
  const autoFinished = useRef<string | null>(null);
  const isDesktop = useIsDesktopShell();
  const runtimeConnection = useRuntimeConnection();
  const [confirmQueued, setConfirmQueued] = useState(false);
  const [work, setWork] = useState<Record<string, LabWork>>({});
  const workRef = useRef(work);
  const [desktopRequest, setDesktopRequest] = useState<DesktopExitRequest | null>(null);
  const desktopRef = useRef<DesktopExitRequest | null>(null);
  const desktopPresented = useRef<string | null>(null);
  const closeOnly = useRef<string | null>(null);
  const openedWhileEnded = useRef(false);
  const [desktopEnded, setDesktopEnded] = useState(false);
  const [desktopQuitting, setDesktopQuitting] = useState(false);
  const desktopQuittingRef = useRef(false);
  const [endNoticeDismissed, setEndNoticeDismissed] = useState(false);
  const observedDesktopEnd = useRef<string | null>(null);
  const pendingDesktopEnd = useRef<string | null>(null);
  const lastReadError = useRef<ApiError | null>(null);
  const lastWriteError = useRef<ApiError | null>(null);
  function reportReadError(error: ApiError | null) { lastReadError.current = error; setReadError(error); }
  function reportWriteError(error: ApiError | null) { lastWriteError.current = error; setWriteError(error); }
  const [connectionToken, setConnectionToken] = useState('');
  const trigger = useRef<HTMLElement | null>(null);
  const exitBody = useRef<HTMLDivElement>(null);
  const exitCancel = useRef<HTMLButtonElement>(null);

  useLayoutEffect(() => {
    const body = exitBody.current;
    const dialog = body?.closest('[role="dialog"]');
    if (!body || !dialog) return;
    const focused = document.activeElement;
    if (focused && dialog.contains(focused) && !focused.matches(':disabled')) return;
    const target = body.querySelector<HTMLElement>('[role="alert"]') ?? body.querySelector<HTMLElement>('[data-exit-focus]');
    target?.focus();
  });

  const updateWork = useCallback((id: string, value: LabWork | null) => {
    const current = workRef.current;
    const previous = current[id];
    if ((!value && !previous) || (value && previous?.kind === value.kind && previous.label === value.label)) return;
    const next = { ...current };
    if (value) next[id] = value;
    else delete next[id];
    workRef.current = next;
    setWork(next);
  }, []);

  const handleDesktopCloseRequest = useCallback(() => {
    desktopQuittingRef.current = false;
    setDesktopQuitting(false);
  }, []);

  const handleDesktopCloseDecision = useCallback(
    ({ action }: { requestId: string; action: DesktopCloseAction; remember: boolean }) => {
      if (action === 'quit') {
        desktopQuittingRef.current = true;
        setDesktopQuitting(true);
        setConfirmQueued(false);
        setMode('closed');
      } else {
        desktopQuittingRef.current = false;
        setDesktopQuitting(false);
      }
    },
    [],
  );

  const active = !started && !desktopEnded && !desktopQuitting && mode !== 'left';
  const entries = Object.values(work);
  const unresolved = entries.some(item => item.kind === 'pending' || item.kind === 'uncertain');
  const hasDraft = entries.some(item => item.kind === 'draft' || item.kind === 'dialog');

  function hasPersistenceFailure(target: ServiceSnapshot | null): boolean {
    return !!target?.shutdown?.projects.some(project => project.error_code === 'lifecycle_record_failed');
  }

  function clearOperation() {
    pending.current = null;
    setOperation(null);
    uncertainRef.current = false;
    setUncertain(false);
    reportWriteError(null);
  }

  function observeDesktopEnd(serviceId: string) {
    const runtime = getRuntimeConnection();
    const service =
      desktopRef.current?.serviceId
      ?? expectedService.current
      ?? snapshotRef.current?.service_id
      ?? (runtime.mode === 'desktop' ? runtime.serviceId : null);
    if (!service) { pendingDesktopEnd.current = serviceId; return; }
    if (service !== serviceId || observedDesktopEnd.current === serviceId) return;
    pendingDesktopEnd.current = null;
    observedDesktopEnd.current = serviceId;
    expectedService.current = serviceId;
    readGeneration.current++;
    queuedRead.current = null;
    setConfirmQueued(false);
    setDesktopEnded(true);
    const cleanDesktopExit =
      (desktopQuittingRef.current
        || (isDesktopShell() && (startedRef.current || snapshotRef.current?.phase === 'exiting')))
      && !pending.current
      && !uncertainRef.current
      && !hasPersistenceFailure(snapshotRef.current);
    if (cleanDesktopExit) {
      // Desktop hides the window immediately and shuts down in background;
      // never bounce into 'saved' or flash LabRetainedNotice on clean exit.
      setEndNoticeDismissed(true);
      setMode(current => (current === 'confirm' || current === 'exited' ? 'closed' : current));
      return;
    }
    setEndNoticeDismissed(false);
    if (!startedRef.current && !pending.current && !uncertainRef.current) {
      openedWhileEnded.current = true;
    }
    setMode(current => {
      if (current === 'exited' && isDesktopShell()) return 'closed';
      return current === 'closed' || current === 'left' || current === 'exited' ? 'saved' : current;
    });
  }

  function apply(next: ServiceSnapshot) {
    const previous = snapshotRef.current;
    if (previous?.service_id === next.service_id && BigInt(next.version) < BigInt(previous.version)) return;
    snapshotRef.current = next;
    setSnapshot(next);
    reportReadError(null);
    if (pendingDesktopEnd.current) {
      const ended = pendingDesktopEnd.current;
      pendingDesktopEnd.current = null;
      if (ended === next.service_id) observeDesktopEnd(ended);
    }
    if (observedDesktopEnd.current !== next.service_id && next.phase !== 'running') {
      expectedService.current = next.service_id;
      startedRef.current = true;
      setStarted(true);
      const cleanDesktopExit =
        !hasPersistenceFailure(next)
        && (desktopQuittingRef.current || (isDesktopShell() && next.phase === 'exiting'));
      if (cleanDesktopExit) {
        // Desktop hides the window immediately and shuts down in background;
        // avoid flashing the full-screen away screen ('exited') on clean exit.
        setMode(current => (current === 'confirm' || current === 'exited' ? 'closed' : current));
      } else {
        setMode(current => (current === 'saved' ? current : next.phase === 'exiting' ? 'exited' : 'confirm'));
      }
    }
    const request = pending.current;
    if (request?.kind === 'shutdown' && next.shutdown?.command_id === request.body.command_id && next.service_id === request.body.service_id) clearOperation();
    if (request?.kind === 'retry' && next.phase !== 'needs_attention' && next.shutdown?.command_id === request.commandId && next.service_id === request.body.service_id) clearOperation();
    if (request?.kind === 'finish' && next.phase === 'exiting' && next.shutdown?.command_id === request.commandId && next.service_id === request.body.service_id) clearOperation();
  }

  async function read() {
    if (readFlight.current) { queuedRead.current = readGeneration.current; return; }
    const client = apiRef.current;
    const generation = readGeneration.current;
    readFlight.current = true;
    setReading(true);
    try {
      const next = await client.service();
      if (client !== apiRef.current || generation !== readGeneration.current) return;
      if (expectedService.current && next.service_id !== expectedService.current) {
        throw new ApiError('service_mismatch', '本地服务已重新启动。旧退出请求不会发送给新服务；请核对新启动的恢复记录。', 409);
      }
      apply(next);
    } catch (error) {
      if (client === apiRef.current && generation === readGeneration.current) {
        reportReadError(asApiError(error));
      }
    } finally {
      readFlight.current = false;
      setReading(false);
      const nextRequested = queuedRead.current === readGeneration.current && generation !== readGeneration.current;
      queuedRead.current = null;
      if ((client !== apiRef.current && generation === readGeneration.current) || nextRequested) {
        void readRef.current();
      }
    }
  }

  const readRef = useRef(read);
  readRef.current = read;
  useEffect(() => { if (checkOnStart) void readRef.current(); }, [api, checkOnStart]);

  const startSilentConfirmRead = useCallback(() => {
    snapshotRef.current = null;
    setSnapshot(null);
    reportReadError(null);
    reportWriteError(null);
    expectedService.current = desktopRef.current?.serviceId ?? null;
    setMode('confirm');
    void readRef.current();
  }, []);

  const openExit = useCallback((origin?: HTMLElement) => {
    trigger.current = origin ?? (document.activeElement as HTMLElement | null);
    setConfirmQueued(false);
    if (desktopEnded) {
      openedWhileEnded.current = !startedRef.current && !pending.current && !uncertainRef.current;
      setMode(snapshotRef.current?.phase === 'exiting' && !isDesktopShell() ? 'exited' : 'confirm');
      return;
    }
    if (startedRef.current) {
      setMode(snapshotRef.current?.phase === 'exiting' && !isDesktopShell() ? 'exited' : 'confirm');
      return;
    }
    openedWhileEnded.current = false;
    startSilentConfirmRead();
  }, [desktopEnded, startSilentConfirmRead]);

  const navigationBlocked = entries.some(item => item.kind !== 'draft');
  const context = useMemo(() => ({
    active,
    serviceEnded: desktopEnded,
    endNotice: mode === 'saved' && desktopEnded && !desktopQuitting && (!endNoticeDismissed || unresolved)
      ? { dismiss: unresolved ? undefined : () => setEndNoticeDismissed(true) }
      : undefined,
    openExit,
    work: updateWork,
    reconnect: onReconnect,
    navigationBlocked,
  }), [active, desktopEnded, desktopQuitting, mode, endNoticeDismissed, unresolved, openExit, updateWork, onReconnect, navigationBlocked]);

  const beforeUnload = !isDesktop && (hasDraft || unresolved);
  useEffect(() => {
    if (mode === 'closed' && !desktopQuittingRef.current) trigger.current?.focus();
    if (mode === 'left' || mode === 'exited') document.querySelector<HTMLButtonElement>('.lab-away-card > button')?.focus();
  }, [mode]);
  useEffect(() => {
    if (mode === 'saved' && desktopEnded && !desktopQuittingRef.current) trigger.current?.focus();
  }, [mode, desktopEnded]);
  useEffect(() => {
    if (!beforeUnload) return;
    const warn = (event: BeforeUnloadEvent) => {
      if (isDesktopShell()) return;
      event.preventDefault();
      event.returnValue = '';
    };
    window.addEventListener('beforeunload', warn);
    return () => window.removeEventListener('beforeunload', warn);
  }, [beforeUnload]);

  async function perform(request: Operation) {
    if (writeFlight.current || desktopEnded || desktopRef.current?.serviceEnded) return;
    readGeneration.current++;
    writeFlight.current = true;
    setWriting(true);
    reportWriteError(null);
    pending.current = request;
    setOperation(request);
    if (request.kind === 'shutdown') {
      expectedService.current = request.body.service_id;
      startedRef.current = true;
      openedWhileEnded.current = false;
      setStarted(true);
      setMode('confirm');
    }
    try {
      const next = await (
        request.kind === 'shutdown'
          ? apiRef.current.shutdown(request.body)
          : request.kind === 'retry'
            ? apiRef.current.retryShutdown(request.commandId, request.body)
            : apiRef.current.finishShutdown(request.commandId, request.body)
      );
      if (next.service_id !== request.body.service_id) {
        throw new ApiError('service_mismatch', '退出响应不属于已确认的本次启动，请核对服务状态。', 409);
      }
      if (pending.current !== request) return;
      readGeneration.current++;
      clearOperation();
      apply(next);
    } catch (error) {
      if (pending.current !== request) return;
      const next = asApiError(error);
      reportWriteError(next);
      const unknown = next.uncertain || (uncertainRef.current && (next.status === 401 || next.status === 403));
      uncertainRef.current = unknown;
      setUncertain(unknown);
      if (request.kind === 'shutdown' && next.code === 'service_stopping') {
        pending.current = null;
        setOperation(null);
        void readRef.current();
      }
      if (request.kind === 'shutdown' && !unknown && next.code !== 'service_stopping') {
        pending.current = null;
        setOperation(null);
        startedRef.current = false;
        setStarted(false);
        setMode(current => (current === 'saved' ? current : 'confirm'));
        if (next.code === 'service_scope_changed' || next.code === 'service_mismatch') {
          snapshotRef.current = null;
          setSnapshot(null);
          expectedService.current = desktopRef.current?.serviceId ?? null;
        }
      }
    } finally {
      writeFlight.current = false;
      setWriting(false);
    }
  }

  const performRef = useRef(perform);
  performRef.current = perform;

  useEffect(() => {
    if (!started || desktopEnded || snapshot?.phase === 'exiting' || readError?.code === 'service_mismatch') return;
    const timer = window.setInterval(() => void readRef.current(), 1500);
    return () => window.clearInterval(timer);
  }, [started, desktopEnded, snapshot?.phase, readError?.code]);

  useEffect(() => {
    const record = snapshot?.shutdown;
    if (
      desktopEnded
      || snapshot?.phase !== 'ready_to_exit'
      || !record
      || record.native_helpers_closed === false
      || record.projects.some(project => project.readiness_closed === false)
      || writing
      || operation
      || readError?.code === 'service_mismatch'
      || autoFinished.current === record.command_id
    ) return;
    autoFinished.current = record.command_id;
    void performRef.current({
      kind: 'finish',
      commandId: record.command_id,
      body: { service_id: snapshot.service_id, acknowledge_unconfirmed: false },
    });
  }, [snapshot, desktopEnded, writing, operation, readError?.code]);

  function shutdownNow(targetSnapshot: ServiceSnapshot) {
    if (
      targetSnapshot.phase !== 'running'
      || unresolved
      || (desktopRef.current && desktopBlocked())
      || writing
      || reading
      || !!readError
      || !!writeError
      || (desktopRef.current && targetSnapshot.service_id !== desktopRef.current.serviceId)
    ) return;
    const body: ShutdownWrite = {
      command_id: newId('shutdown'),
      service_id: targetSnapshot.service_id,
      expected_version: targetSnapshot.version,
      project_ids: [...new Set(targetSnapshot.projects.map(project => project.project_id))],
    };
    void perform({ kind: 'shutdown', body });
  }

  function requestShutdown() {
    if (unresolved || writing || !!readError || !!writeError) return;
    if (!snapshot) {
      if (reading) setConfirmQueued(true);
      return;
    }
    shutdownNow(snapshot);
  }

  useEffect(() => {
    if (!confirmQueued || reading || writing) return;
    setConfirmQueued(false);
    if (snapshot) shutdownNow(snapshot);
  });

  function finish(acknowledge: boolean) {
    if (!snapshot?.shutdown || writing || uncertain) return;
    void perform({
      kind: 'finish',
      commandId: snapshot.shutdown.command_id,
      body: { service_id: snapshot.service_id, acknowledge_unconfirmed: acknowledge },
    });
  }

  function cancelDesktop() {
    desktopRef.current = null;
    desktopPresented.current = null;
    closeOnly.current = null;
    setDesktopRequest(null);
  }

  function dismissExit() {
    setConfirmQueued(false);
    if (!started && !pending.current) {
      readGeneration.current++;
      queuedRead.current = null;
    }
    cancelDesktop();
    setMode(started || desktopEnded ? 'saved' : 'closed');
  }

  function desktopBlocked() {
    const local = Object.values(workRef.current);
    return local.some(item => item.kind === 'pending' || item.kind === 'uncertain')
      || writeFlight.current
      || !!pending.current
      || uncertainRef.current
      || lastReadError.current?.code === 'service_mismatch'
      || lastWriteError.current?.code === 'service_mismatch'
      || hasPersistenceFailure(snapshotRef.current);
  }

  function closeWindowOnly() {
    const request = desktopRef.current;
    if (!request || (!request.serviceEnded && (request.ownership !== 'attached' || started)) || desktopBlocked()) return;
    closeOnly.current = request.requestId;
  }

  const observeDesktopEndRef = useRef(observeDesktopEnd);
  observeDesktopEndRef.current = observeDesktopEnd;

  useEffect(() => {
    if (runtimeConnection.mode !== 'desktop') return;
    const desktopState = runtimeConnection.desktopState;
    if (desktopState?.state === 'ended') {
      const endedId = desktopState.serviceId ?? runtimeConnection.serviceId;
      if (endedId) observeDesktopEndRef.current(endedId);
      return;
    }
    if (
      desktopState?.state === 'connected'
      && observedDesktopEnd.current
      && desktopState.serviceId !== observedDesktopEnd.current
    ) {
      observedDesktopEnd.current = null;
      pendingDesktopEnd.current = null;
      expectedService.current = desktopState.serviceId;
      startedRef.current = false;
      setStarted(false);
      setDesktopEnded(false);
      setEndNoticeDismissed(false);
      setMode(current => (current === 'saved' ? 'closed' : current));
    }
  }, [runtimeConnection]);

  useDesktopExit({
    serviceEnded(input) { observeDesktopEnd(input.serviceId); },
    cancel(id) { if (desktopRef.current?.requestId === id) dismissExit(); },
    request(input, change) {
      if (change !== 'new') {
        if (desktopRef.current?.requestId !== input.requestId) return;
        desktopRef.current = input;
        setDesktopRequest(input);
        if (change === 'ended') {
          setConfirmQueued(false);
          setDesktopEnded(true);
          if (!started && !pending.current) {
            openedWhileEnded.current = true;
            setMode('confirm');
          }
        } else {
          const dialog = exitBody.current?.closest('[role="dialog"]');
          if (dialog && !dialog.contains(document.activeElement)) {
            exitBody.current?.querySelector<HTMLElement>('[data-exit-focus]')?.focus();
          }
        }
        return;
      }
      trigger.current = document.activeElement as HTMLElement | null;
      desktopRef.current = input;
      setDesktopRequest(input);
      desktopPresented.current = null;
      closeOnly.current = null;
      setConfirmQueued(false);
      if (input.serviceEnded) {
        setDesktopEnded(true);
        openedWhileEnded.current = !started && !pending.current && !uncertainRef.current;
        setMode('confirm');
      } else if (started || pending.current) {
        openedWhileEnded.current = false;
        const cleanDesktopExited =
          isDesktopShell()
          && snapshotRef.current?.phase === 'exiting'
          && !hasPersistenceFailure(snapshotRef.current);
        setMode(cleanDesktopExited ? 'closed' : snapshotRef.current?.phase === 'exiting' ? 'exited' : 'confirm');
      } else {
        openedWhileEnded.current = false;
        startSilentConfirmRead();
      }
    },
    status(input): DesktopExitState {
      const current = desktopRef.current;
      if (!current || current.requestId !== input.requestId) return { disposition: 'cancelled' };
      if (desktopPresented.current !== input.requestId) return { disposition: 'opening' };
      if (desktopBlocked()) return { disposition: 'blocked' };
      if (closeOnly.current === input.requestId) return { disposition: 'release', release: { kind: 'window_only' } };
      const next = snapshotRef.current;
      const receipt = next?.shutdown;
      if (
        !openedWhileEnded.current
        && next?.phase === 'exiting'
        && next.service_id === input.serviceId
        && receipt?.service_id === input.serviceId
        && !lastReadError.current
        && !lastWriteError.current
        && !readFlight.current
      ) {
        return { disposition: 'release', release: { kind: 'service_finished', serviceId: input.serviceId, commandId: receipt.command_id } };
      }
      return { disposition: 'presented' };
    },
  });

  const modal = mode === 'confirm';
  const desktopFocusId = desktopRequest?.requestId;
  useEffect(() => {
    if (modal && desktopFocusId) exitCancel.current?.focus();
  }, [modal, desktopFocusId]);
  useLayoutEffect(() => {
    if (
      desktopRef.current
      && (modal || mode === 'exited' || (isDesktopShell() && snapshotRef.current?.phase === 'exiting'))
    ) {
      desktopPresented.current = desktopRef.current.requestId;
    }
  });

  const hidden = mode === 'left' || mode === 'exited';
  const record = snapshot?.shutdown;
  const wrongService = readError?.code === 'service_mismatch' || writeError?.code === 'service_mismatch';
  const persistenceFailure = record?.projects.some(project => project.error_code === 'lifecycle_record_failed');
  const closeBlocked = unresolved || writing || !!operation || uncertain || persistenceFailure || wrongService;

  const activeTurns = (snapshot?.projects ?? []).reduce((sum, item) => sum + item.active_turns, 0);
  const pendingTasks = (snapshot?.projects ?? []).reduce((sum, item) => sum + item.pending_tasks + item.pending_inputs, 0);
  const isClosing = (started || writing || confirmQueued || !!operation) && !desktopEnded;
  const needsAttention = snapshot?.phase === 'needs_attention';
  const serviceEndedAtPrompt = desktopEnded || Boolean(desktopRequest?.serviceEnded);

  const modalTitle = serviceEndedAtPrompt
    ? '后台已结束'
    : needsAttention
      ? '关闭仍未确认'
      : isClosing
        ? (desktopRequest ? '正在安全关闭…' : '正在安全退出…')
        : (desktopRequest ? '关闭 PrismLab？' : '退出 PrismLab？');

  const workSummaryParts = [
    activeTurns > 0 ? `${activeTurns} 个进行中轮次` : '',
    pendingTasks > 0 ? `${pendingTasks} 项待处理任务` : '',
  ].filter(Boolean);

  const primaryConfirmDisabled =
    unresolved
    || !!readError
    || !!writeError
    || (!!snapshot && (snapshot.phase !== 'running' || (!!desktopRequest && snapshot.service_id !== desktopRequest.serviceId)));

  const exitFailure = writeError
    ? exitError(writeError, uncertain ? '原请求编号保留，可安全重试。' : '请查看详情后重试。')
    : readError ? exitError(readError, '请查看详情后重试。') : null;

  return (
    <LabActivityContext.Provider value={context}>
      <div className={`lab-preserved-view${desktopEnded ? ' service-ended' : ''}`} hidden={hidden} inert={modal || hidden} aria-hidden={modal || hidden || undefined}>
        {children}
      </div>
      <DesktopCloseDialogHost
        onRequest={handleDesktopCloseRequest}
        onDecision={handleDesktopCloseDecision}
      />
      {mode === 'saved' && !desktopEnded && (
        <div className="lab-retained-banner" role="status">
          <span>{started ? '后台退出流程已启动，当前页面仅保留内容，不能继续提交。' : '退出请求尚未确认，当前页面保留原内容，请返回核对。'}</span>
          <button className="button secondary small" onClick={event => openExit(event.currentTarget)}>查看退出状态</button>
        </div>
      )}
      {modal && (
        <Modal
          title={modalTitle}
          onClose={dismissExit}
          trackWork={false}
          className="lab-exit-modal"
        >
          <div ref={exitBody} className="modal-body lab-exit-body">
            {serviceEndedAtPrompt ? (
              <p className="lab-exit-summary" data-exit-focus tabIndex={-1}>
                本地服务已结束，可直接关闭窗口；工作区修改与本地配置均已保留。
              </p>
            ) : needsAttention && record ? (
              <div className="lab-exit-attention" data-exit-focus tabIndex={-1}>
                <p className="lab-exit-summary">
                  部分运行或辅助检查尚未确认结束；可重试关闭，或强制退出并保留待核对记录。
                </p>
                <UnconfirmedSummary snapshot={snapshot!} record={record}/>
              </div>
            ) : isClosing ? (
              <p className="lab-exit-closing" role="status" data-exit-focus tabIndex={-1}>
                <LoaderCircle size={14} className="spin" aria-hidden="true"/>
                <span>
                  {uncertain
                    ? '连接已中断，正在核对退出状态，可安全重试。'
                    : '正在保存会话并停止本地服务…'}
                </span>
              </p>
            ) : (
              <>
                <p className="lab-exit-summary" data-exit-focus tabIndex={-1}>
                  {workSummaryParts.length > 0
                    ? `当前仍有${workSummaryParts.join('和')}，停止服务会暂停这些运行并保存现有成果。`
                    : '确认后将停止本地协作服务，工作区文件修改与会话记录保留。'}
                </p>
                {desktopRequest?.ownership === 'attached' && (
                  <p className="lab-exit-subnote">
                    本地服务由多个窗口共享，停止后会同时断开其他关联窗口。
                  </p>
                )}
              </>
            )}

            {((!desktopRequest && hasDraft) || unresolved) && (
              <div className="lab-exit-callout is-warning" role={unresolved ? 'alert' : undefined}>
                <strong>{unresolved ? '仍有提交正在处理或结果未确认' : '有未保存的输入'}</strong>
                <span>
                  {unresolved
                    ? `请先返回原入口核对提交结果，再${serviceEndedAtPrompt ? '关闭窗口' : '停止服务'}。`
                    : '继续关闭会丢失未提交的草稿。'}
                </span>
              </div>
            )}

            {desktopRequest && persistenceFailure && (
              <div className="lab-exit-callout is-warning" role="alert">
                <strong>退出记录保存尚未确认</strong>
                <span>请保留当前页面核对状态，窗口不会自动关闭。</span>
              </div>
            )}

            {exitFailure && (
              <div className="lab-exit-callout is-error" role="alert" tabIndex={-1}>
                <strong>{uncertain ? '连接中断，退出结果未知' : '操作未能完成'}</strong>
                <span>{exitFailure.summary}</span>
                <TechnicalDetails label="详情" values={exitFailure.detail}/>
                {!started && !reading && !writing && !operation && (readError || writeError?.code === 'service_scope_changed') && (
                  <button type="button" className="text-button" onClick={startSilentConfirmRead}>
                    <RefreshCw size={14} aria-hidden/>重新检查服务
                  </button>
                )}
              </div>
            )}

            {onReconnect && [readError?.status, writeError?.status].some(status => status === 401 || status === 403) && (
              <form
                className="lab-exit-reconnect"
                onSubmit={event => {
                  event.preventDefault();
                  if (connectionToken.trim()) {
                    onReconnect(connectionToken.trim());
                    setConnectionToken('');
                  }
                }}
              >
                <label className="field">
                  本次启动密钥
                  <input
                    type="password"
                    autoComplete="off"
                    value={connectionToken}
                    onChange={event => setConnectionToken(event.target.value)}
                  />
                </label>
                <button className="button secondary" disabled={!connectionToken.trim() || writing}>更新连接密钥</button>
              </form>
            )}
          </div>

          <footer className="modal-footer lab-exit-footer">
            <button
              ref={exitCancel}
              type="button"
              data-autofocus={desktopRequest ? true : undefined}
              className="button secondary"
              onClick={dismissExit}
            >
              取消
            </button>

            {serviceEndedAtPrompt ? (
              <button
                type="button"
                className="button primary"
                onClick={closeWindowOnly}
                disabled={closeBlocked}
              >
                关闭窗口
              </button>
            ) : needsAttention && record ? (
              <>
                <button
                  type="button"
                  className="button secondary"
                  disabled={writing || wrongService || desktopEnded}
                  onClick={() => void perform({ kind: 'retry', commandId: record.command_id, body: { service_id: snapshot!.service_id } })}
                >
                  重试关闭
                </button>
                <button
                  type="button"
                  className="button danger"
                  disabled={writing || wrongService || desktopEnded}
                  onClick={() => finish(true)}
                >
                  强制退出
                </button>
              </>
            ) : operation && writeError ? (
              <button
                type="button"
                className="button danger"
                disabled={writing || wrongService || desktopEnded}
                onClick={() => void perform(operation)}
              >
                <RefreshCw size={14} aria-hidden/>重试停止
              </button>
            ) : isClosing ? (
              <button type="button" className="button danger" disabled>
                <LoaderCircle size={14} className="spin" aria-hidden="true"/>正在安全关闭…
              </button>
            ) : (
              <>
                {!desktopRequest ? (
                  <button
                    type="button"
                    className="button quiet"
                    onClick={() => { cancelDesktop(); setMode('left'); }}
                  >
                    仅离开页面
                  </button>
                ) : desktopRequest.ownership === 'attached' ? (
                  <button
                    type="button"
                    className="button secondary"
                    onClick={closeWindowOnly}
                    disabled={closeBlocked}
                  >
                    仅关闭窗口
                  </button>
                ) : null}
                <button
                  type="button"
                  className="button danger"
                  onClick={requestShutdown}
                  disabled={primaryConfirmDisabled}
                >
                  {desktopRequest ? '确认关闭' : '确认退出'}
                </button>
              </>
            )}
          </footer>
        </Modal>
      )}
      {(mode === 'left' || mode === 'exited') && (
        <main className="connection-screen lab-away-screen">
          <div className="connection-brand"><Prism/><strong>PrismLab</strong></div>
          <section className="connection-card lab-away-card" aria-labelledby="lab-away-title">
            <span className="connection-card-icon">{mode === 'left' ? <DoorOpen size={20} aria-hidden/> : <Power size={20} aria-hidden/>}</span>
            <h1 id="lab-away-title">{mode === 'left' ? '已离开当前页面' : '本地服务已停止'}</h1>
            {mode === 'left' ? (
              <>
                <p>后台继续运行，本页已停止刷新，连接与草稿保留。</p>
                <button className="button primary" onClick={() => setMode('closed')}><ArrowLeft size={14} aria-hidden/>返回工作台</button>
              </>
            ) : (
              <>
                <p>工作区文件与会话记录已保存。</p>
                {snapshot && record && record.projects.some(item => item.closure !== 'confirmed' || item.readiness_closed === false) && (
                  <UnconfirmedSummary snapshot={snapshot} record={record}/>
                )}
                {desktopRequest && persistenceFailure && (
                  <div className="lab-exit-callout is-warning" role="alert">
                    <strong>退出记录保存尚未确认</strong>
                    <span>请保留当前页面核对状态，窗口不会自动关闭。</span>
                  </div>
                )}
                <button className="button secondary" onClick={dismissExit}>查看保留的页面</button>
              </>
            )}
            {hasDraft && <p className="lab-draft-reminder">未保存的输入只在本页，关闭标签页后会丢失。</p>}
            {desktopRequest?.serviceEnded && (
              <button className="button secondary" onClick={closeWindowOnly} disabled={closeBlocked}>关闭窗口</button>
            )}
          </section>
        </main>
      )}
    </LabActivityContext.Provider>
  );
}

/** Shown only when shutdown reports unconfirmed projects or pending helpers. */
function UnconfirmedSummary({ snapshot, record }: { snapshot: ServiceSnapshot; record: ShutdownRecord }) {
  const pendingProjects = record.projects.filter(project => project.closure !== 'confirmed' || project.readiness_closed === false);
  const confirmedCount = record.projects.length - pendingProjects.length;
  return (
    <div className="lab-unconfirmed-list">
      {confirmedCount > 0 && (
        <p className="lab-unconfirmed-confirmed">
          <Check size={12} aria-hidden="true"/>已安全停止 {confirmedCount} 个对话
        </p>
      )}
      {record.native_helpers_closed === false && (
        <p className="lab-unconfirmed-note">仍有辅助命令未返回结束回执。</p>
      )}
      {pendingProjects.length > 0 && (
        <ul>
          {pendingProjects.map(project => (
            <li key={`${project.project_id}:${project.conversation_id ?? 'default'}`}>
              <strong>
                {snapshot.projects.find(item => item.project_id === project.project_id && (item.conversation_id ?? 'default') === (project.conversation_id ?? 'default'))?.name ?? project.project_id}
                {project.conversation_name ? ` · ${project.conversation_name}` : ''}
              </strong>
              <span>{project.readiness_closed === false ? '临时检测尚未确认退出' : '运行关闭尚未确认'}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

const EXIT_ERRORS: Record<string, string> = {
  service_scope_changed: '项目状态有更新，请重新检查后再关闭。',
  service_mismatch: '本地服务已重新启动，旧退出请求不会停止新服务。',
  service_stopping: '另一项关闭流程已在进行中，正在同步最终状态。',
  shutdown_not_ready: '后台仍在收尾，尚不能完成退出。',
  unconfirmed_shutdown: '仍有运行未确认结束，可重试或强制退出。',
  readiness_shutdown_unconfirmed: '临时检测仍待关闭，请重试关闭或强制退出。',
  authentication_required: '启动密钥已失效，请更新连接密钥后重试。',
};

/** Known codes read as one sentence; any other failure shows `fallback` and keeps its raw text in the collapsed 「详情」. */
function exitError(error: ApiError, fallback: string): { summary: string; detail: Record<string, string | undefined> } {
  if (Object.prototype.hasOwnProperty.call(EXIT_ERRORS, error.code)) return { summary: EXIT_ERRORS[error.code], detail: {} };
  const { message, code } = rawError(error);
  return { summary: fallback, detail: { 错误: message || undefined, 错误码: code || undefined } };
}
