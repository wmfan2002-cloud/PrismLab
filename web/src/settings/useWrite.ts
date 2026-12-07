import { useRef, useState } from 'react';
import { useLabWork } from '../labActivity';
import { asConfigError, AgentConfigError, type AgentConfigApi } from './api';
import type { Operation } from './types';
import { pairedConfig } from './labels';

// 5xx codes answered before any handler ran (availability guard) or before anything was persisted (busy). These
// cannot leave an unknown result; every other 5xx and every network failure can.
const NOT_EXECUTED = new Set(['agent_config_starting', 'agent_config_unavailable', 'agent_config_not_configured', 'busy']);
export function resultUnknown(error: AgentConfigError) { return error.status === 0 || (error.status >= 500 && !NOT_EXECUTED.has(error.code)); }
/** Local outcomes of a reconciled native write that stopped part-way; WriteStatus call sites show the same sentence. */
export const NATIVE_PENDING = '写入中断，请关闭窗口后在该 Agent 配置中预览撤销。';
export const NATIVE_ABORTED = '写入未完成，原配置已保留，请重新预览。';

type Pending<T> = { commandId: string; send: (api: AgentConfigApi) => Promise<T>; accept: (operation: Operation) => T | null; done: (result: T) => void };

/**
 * One idempotent command (`command_id` + exact body). A definite failure clears it; an unknown result keeps the same
 * request so it can only be retried unchanged or reconciled through `/operations/{command_id}` — never re-issued under a
 * new identity behind the user's back.
 */
export function useWrite(api: AgentConfigApi, onFailure?: (error: AgentConfigError) => void) {
  const client = useRef(api); client.current = api; const failureHandler = useRef(onFailure); failureHandler.current = onFailure;
  const [busy, setBusy] = useState(false); const [error, setError] = useState<AgentConfigError | null>(null);
  const [uncertain, setUncertain] = useState(false); const [note, setNote] = useState(''); const [missing, setMissing] = useState(false);
  const pending = useRef<Pending<never> | null>(null); const flight = useRef(false); const ambiguous = useRef(false);
  useLabWork('渠道配置提交正在处理', 'pending', busy);
  useLabWork('渠道配置提交结果尚未确认', 'uncertain', uncertain);

  async function perform() {
    const current = pending.current; if (!current || flight.current) return;
    flight.current = true; setBusy(true); setError(null); setNote(''); setMissing(false);
    let result: unknown;
    try { result = await current.send(client.current); }
    catch (failure) {
      const next = asConfigError(failure);
      ambiguous.current = resultUnknown(next) || (ambiguous.current && (next.status === 401 || next.status === 403));
      if (!ambiguous.current) pending.current = null;
      setUncertain(ambiguous.current); setError(next); failureHandler.current?.(next); return;
    } finally { flight.current = false; setBusy(false); }
    finish(current, result as never);
  }
  function finish(current: Pending<never>, result: never) {
    pending.current = null; ambiguous.current = false; setUncertain(false); setError(null); setNote(''); setMissing(false); current.done(result);
  }
  function run<T>(commandId: string, send: (api: AgentConfigApi) => Promise<T>, accept: (operation: Operation) => T | null, done: (result: T) => void) {
    if (flight.current || ambiguous.current) return;
    pending.current = { commandId, send, accept, done } as unknown as Pending<never>; void perform();
  }
  async function reconcile() {
    const current = pending.current; if (!current || flight.current) return;
    flight.current = true; setBusy(true); setNote(''); setMissing(false);
    try {
      const operation = await client.current.operation(current.commandId);
      if ((operation.kind === 'native_aborted' || operation.kind === 'native_pending' && pairedConfig(operation.receipt.runtime)) && operation.receipt.command_id === current.commandId) {
        pending.current = null; ambiguous.current = false; setUncertain(false);
        const interrupted = operation.kind === 'native_pending';
        setError(new AgentConfigError(interrupted ? 'native_pending' : 'native_aborted', interrupted ? NATIVE_PENDING : NATIVE_ABORTED, 409));
        return;
      }
      const result = current.accept(operation);
      if (result !== null) { finish(current, result as never); return; }
      setNote(operation.kind === 'native_pending' ? '写入已开始但尚未完成核对，请勿手动修改该文件，稍后再核对。' : '该命令编号已用于其他操作，原请求没有完成。');
    } catch (failure) {
      const next = asConfigError(failure);
      setMissing(next.code === 'not_found'); setNote(next.code === 'not_found' ? '服务中没有这个命令的记录，重试同一请求不会重复执行。' : '暂时无法核对结果，请稍后再试。');
      failureHandler.current?.(next);
    } finally { flight.current = false; setBusy(false); }
  }
  /** Only for a confirmed-missing command: the user drops the request instead of retrying it. */
  function abandon() { if (flight.current) return; pending.current = null; ambiguous.current = false; setUncertain(false); setError(null); setNote(''); setMissing(false); }
  function clear() { if (!flight.current && !ambiguous.current) { pending.current = null; setError(null); setNote(''); } }
  return { run, retry: perform, reconcile, abandon, clear, busy, error, uncertain, note, missing, locked: busy || uncertain };
}
export type WriteState = ReturnType<typeof useWrite>;
