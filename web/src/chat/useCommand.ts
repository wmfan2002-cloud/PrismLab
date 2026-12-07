import { useRef, useState } from 'react';
import { asApiError, type ApiError } from '../api';
import { useLabWork } from '../labActivity';

export function useLatest<T>(value: T) { const reference = useRef(value); reference.current = value; return reference; }

export function useCommand(onFailure: (error: ApiError) => void) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  const [uncertain, setUncertain] = useState(false);
  const request = useRef<(() => Promise<unknown>) | null>(null);
  const consume = useRef<((result: unknown) => void) | null>(null);
  const inFlight = useRef(false);
  const ambiguous = useRef(false);
  useLabWork('提交正在处理', 'pending', busy);
  useLabWork('提交结果尚未确认', 'uncertain', uncertain);
  function complete(result: unknown) {
    const done = consume.current; request.current = null; consume.current = null;
    ambiguous.current = false; setUncertain(false); setError(null); done?.(result);
  }
  async function perform() {
    if (!request.current || inFlight.current) return;
    inFlight.current = true; setBusy(true); setError(null);
    let result: unknown;
    try { result = await request.current(); }
    catch (failure) {
      const next = asApiError(failure);
      ambiguous.current = next.uncertain || (ambiguous.current && (next.status === 401 || next.status === 403));
      setUncertain(ambiguous.current); setError(next); onFailure(next); return;
    } finally { inFlight.current = false; setBusy(false); }
    complete(result);
  }
  function execute<T>(operation: () => Promise<T>, onSuccess: (result: T) => void) {
    if (inFlight.current || ambiguous.current) return;
    request.current = operation; consume.current = result => onSuccess(result as T); void perform();
  }
  function clear() { if (!inFlight.current && !ambiguous.current) { request.current = null; consume.current = null; setError(null); } }
  /** The caller must match a durable readback to its frozen command before resolving an uncertain request. */
  function confirmResult<T>(result: T) { if (inFlight.current || !ambiguous.current || !consume.current) return false; complete(result); return true; }
  return { execute, retry: perform, clear, confirmResult, busy, error, uncertain, locked: busy || uncertain,
    conflict: error?.code === 'version_conflict' || error?.code === 'invalid_transition' };
}
export type CommandState = Omit<ReturnType<typeof useCommand>, 'confirmResult'>;
