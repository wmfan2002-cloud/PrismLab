import { useEffect, useRef, useState } from 'react';
import { newId } from '../api';
import {
  getServiceStreamStatus,
  subscribeServiceEvent,
  subscribeServiceStreamStatus,
} from '../events/serviceEventStream';
import { AgentConfigError, asConfigError, type AgentConfigApi } from './api';
import type { CheckView, CheckWrite, OperationState, ScanView } from './types';
import { useWrite } from './useWrite';

/** Read cadence for a `sending` operation: one read per second for about a minute, then stop and offer a manual read. */
export const POLL_LIMITS = { interval: 1000, attempts: 60 };
const LIVE_OPERATION_FALLBACK_MS = 5000;

/**
 * Re-reads a recorded operation while it is `sending`. Subscribes to push `operation`/`agents` events for instant
 * completion while keeping bounded read-only fallback polling (never re-submits the command). After a bounded number
 * of reads it stops and reports `stalled`; `refresh` reads once more on request.
 */
export function useOperationPoll<T extends { state: OperationState }>(key: string | null, initial: T | null, read: () => Promise<T>) {
  const [value, setValue] = useState<T | null>(initial); const [stalled, setStalled] = useState(false); const [error, setError] = useState<AgentConfigError | null>(null);
  const reader = useRef(read); reader.current = read;
  const generation = useRef(0);
  useEffect(() => { setValue(initial); setStalled(false); setError(null); }, [key]);
  const sending = !!key && value?.state === 'sending';
  useEffect(() => {
    if (!sending) return;
    const mine = ++generation.current;
    let attempts = 0;
    let timer: number | undefined;
    let inFlight = false;
    let pendingPush = false;

    const clearTimer = () => {
      if (timer !== undefined) {
        window.clearTimeout(timer);
        timer = undefined;
      }
    };
    const isHidden = () => typeof document !== 'undefined' && (document.visibilityState === 'hidden' || document.hidden === true);
    const armNext = () => {
      clearTimer();
      if (generation.current !== mine || isHidden() || attempts >= POLL_LIMITS.attempts) return;
      const delay = getServiceStreamStatus() === 'live' ? LIVE_OPERATION_FALLBACK_MS : POLL_LIMITS.interval;
      timer = window.setTimeout(() => {
        timer = undefined;
        void tick();
      }, delay);
    };
    const tick = async () => {
      if (generation.current !== mine) return;
      if (inFlight) {
        pendingPush = true;
        return;
      }
      clearTimer();
      inFlight = true;
      attempts += 1;
      try {
        const next = await reader.current();
        if (generation.current !== mine) return;
        setError(null);
        setValue(next);
        if (next.state !== 'sending') return;
      } catch (failure) {
        if (generation.current !== mine) return;
        setError(asConfigError(failure));
      } finally {
        inFlight = false;
      }
      if (generation.current !== mine) return;
      if (attempts >= POLL_LIMITS.attempts) {
        setStalled(true);
        return;
      }
      if (pendingPush && !isHidden()) {
        pendingPush = false;
        void tick();
        return;
      }
      pendingPush = false;
      armNext();
    };
    const triggerPush = () => {
      if (generation.current !== mine || isHidden()) return;
      void tick();
    };
    const onVisibilityChange = () => {
      if (generation.current !== mine) return;
      if (isHidden()) {
        clearTimer();
      } else {
        void tick();
      }
    };

    const unsubOp = subscribeServiceEvent('operation', payload => {
      if (!payload.id || payload.id === key) triggerPush();
    });
    const unsubAgents = subscribeServiceEvent('agents', triggerPush);
    const unsubResync = subscribeServiceEvent('resync', triggerPush);
    const unsubStatus = subscribeServiceStreamStatus(() => {
      if (generation.current === mine && !inFlight) armNext();
    });
    document.addEventListener('visibilitychange', onVisibilityChange);
    armNext();

    return () => {
      generation.current += 1;
      clearTimer();
      unsubOp();
      unsubAgents();
      unsubResync();
      unsubStatus();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [sending, key]);
  async function refresh() {
    if (!key) return;
    try { const next = await reader.current(); setError(null); setStalled(false); setValue(next); } catch (failure) { setError(asConfigError(failure)); }
  }
  return { value, setValue, stalled, error, refresh };
}

/** One explicit check: submit once under a fresh command, then only read its recorded status. */
export function useCheckRun(api: AgentConfigApi, onFailure?: (error: AgentConfigError) => void) {
  const write = useWrite(api, onFailure);
  const [started, setStarted] = useState<CheckView | null>(null);
  const poll = useOperationPoll<CheckView>(started?.check_id ?? null, started, () => api.check(started!.check_id));
  function start(body: Omit<CheckWrite, 'command_id'>) {
    const command = { ...body, command_id: newId('check') };
    write.run(command.command_id, client => client.runCheck(command), operation => operation.kind === 'check' && operation.receipt.command_id === command.command_id ? operation.receipt : null, setStarted);
  }
  function reset() { if (!write.locked) { write.clear(); setStarted(null); } }
  // The poll adopts a new check one render later; until then show the accepted receipt, so a just-started check is
  // never momentarily absent (which would briefly re-enable its trigger) and a reset never shows the previous result.
  const view = started && poll.value?.check_id === started.check_id ? poll.value : started;
  return { write, start, reset, view, stalled: poll.stalled, readError: poll.error, refresh: poll.refresh };
}

export function useScanPoll(api: AgentConfigApi, initial: ScanView | null) {
  return useOperationPoll<ScanView>(initial?.command_id ?? null, initial, async () => {
    const operation = await api.operation(initial!.command_id);
    if (operation.kind !== 'scan') throw new AgentConfigError('command_conflict', '此命令编号已用于其他操作。', 409);
    return operation.receipt;
  });
}
