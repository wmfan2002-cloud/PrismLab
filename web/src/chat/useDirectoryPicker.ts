import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { asApiError, newId, type ApiClient, type ApiError, type DirectoryPickerResult } from '../api';
import { useLabActivity, useLabWork } from '../labActivity';
import {
  getDesktopCapabilities,
  isTauriDesktop,
  pickDesktopDirectory,
  subscribeDesktopCapabilities,
} from '../shell/desktopBridge';
import { useLatest } from './useCommand';

export type DirectoryPickerApi = Pick<ApiClient, 'directoryPickerSupport' | 'startDirectoryPicker' | 'directoryPicker'>;
export type DirectoryIntent = 'open' | 'parent';

/** A system dialog is a short command plus polling; it never holds an HTTP request open while the user browses. */
export function useDirectoryPicker(api: DirectoryPickerApi | undefined, connected: boolean, onSelected: (path: string, intent: DirectoryIntent) => void, onFailure?: (error: ApiError) => void) {
  const active = useLabActivity();
  const desktopCapabilities = useSyncExternalStore(
    subscribeDesktopCapabilities,
    getDesktopCapabilities,
    getDesktopCapabilities,
  );
  const nativePickerAvailable = isTauriDesktop() && desktopCapabilities.pickers;
  const [supported, setSupported] = useState<boolean | null>(null);
  const [request, setRequest] = useState<{ id: string; intent: DirectoryIntent } | null>(null);
  const [error, setError] = useState('');
  const [checking, setChecking] = useState(false);
  const [generation, setGeneration] = useState(0);
  const inFlight = useRef(false);
  const currentRequest = useRef<typeof request>(null);
  const mounted = useRef(true);
  const selected = useLatest(onSelected); const failure = useLatest(onFailure); const client = useLatest(api);
  const usable = useLatest(active && connected);
  const effectiveSupported = nativePickerAvailable ? true : supported;
  useLabWork('目录选择器尚未关闭', 'dialog', !!request);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; }; }, []);
  useEffect(() => {
    if (nativePickerAvailable) {
      setSupported(true);
      setError('');
      return;
    }
    if (!api || !active || !connected) return;
    let live = true;
    api.directoryPickerSupport().then(value => {
      if (live) { setSupported(value.supported === true); setError(''); }
    }).catch(problem => {
      if (!live) return;
      const next = asApiError(problem);
      if (next.status === 404) setSupported(false);
      else { setError('无法读取目录选择器。'); failure.current?.(next); }
    });
    return () => { live = false; };
  }, [api, active, connected, generation, failure, nativePickerAvailable]);

  function consume(value: DirectoryPickerResult, expected: NonNullable<typeof request>) {
    if (!mounted.current || !usable.current || currentRequest.current?.id !== expected.id) return;
    if (value.request_id !== expected.id) { setError('目录选择结果不属于本次请求，请重新核对。'); return; }
    if (value.state === 'pending') return;
    currentRequest.current = null; setRequest(null);
    if (value.state === 'selected' && value.directory) { setError(''); selected.current(value.directory, expected.intent); }
    else if (value.state === 'cancelled') setError('');
    else setError(value.message || '无法打开目录选择器，请重试或输入路径。');
  }
  async function read(start: boolean, expected: NonNullable<typeof request>) {
    if (!client.current || inFlight.current) return;
    inFlight.current = true; setChecking(true); setError('');
    try {
      const value = start ? await client.current.startDirectoryPicker({ request_id: expected.id }) : await client.current.directoryPicker(expected.id);
      consume(value, expected);
    } catch (problem) {
      if (!mounted.current || currentRequest.current?.id !== expected.id) return;
      const next = asApiError(problem);
      if (next.status === 404 && !start) { setError('目录选择记录未读到，请重试本次选择。'); }
      else if (next.status !== 0 && next.status < 500 && next.status !== 401 && next.status !== 403) {
        currentRequest.current = null; setRequest(null); setError(next.message);
      } else { setError('目录选择状态尚未确认，恢复连接后重试本次选择。'); failure.current?.(next); }
    } finally { inFlight.current = false; if (mounted.current) setChecking(false); }
  }
  useEffect(() => {
    if (nativePickerAvailable || !api || !request || !active || !connected || error) return;
    const timer = window.setInterval(() => { void read(false, request); }, 500);
    return () => window.clearInterval(timer);
  }, [api, request, active, connected, error, nativePickerAvailable]);
  async function chooseNative(expected: NonNullable<typeof request>) {
    inFlight.current = true;
    setChecking(true);
    setError('');
    try {
      const title = expected.intent === 'parent' ? '选择父目录' : '打开文件夹';
      const picked = await pickDesktopDirectory(title);
      if (!mounted.current || currentRequest.current?.id !== expected.id) return;
      currentRequest.current = null;
      setRequest(null);
      if (typeof picked === 'string' && picked.length > 0) {
        if (usable.current) {
          setError('');
          selected.current(picked, expected.intent);
        }
      } else {
        setError('');
      }
    } catch {
      if (!mounted.current || currentRequest.current?.id !== expected.id) return;
      currentRequest.current = null;
      setRequest(null);
      setError('无法打开目录选择器，请重试或输入路径。');
    } finally {
      inFlight.current = false;
      if (mounted.current) setChecking(false);
    }
  }
  function choose(intent: DirectoryIntent) {
    if (!effectiveSupported || !active || !connected || currentRequest.current) return;
    if (nativePickerAvailable) {
      const next = { id: newId('directory'), intent };
      currentRequest.current = next;
      setRequest(next);
      void chooseNative(next);
      return;
    }
    if (!api) return;
    const next = { id: newId('directory'), intent };
    currentRequest.current = next; setRequest(next); void read(true, next);
  }
  function retry() {
    if (!active || !connected) return;
    if (nativePickerAvailable) {
      setError('');
      return;
    }
    if (currentRequest.current) void read(true, currentRequest.current);
    else { setError(''); setGeneration(value => value + 1); }
  }
  return { supported: effectiveSupported, pending: !!request, checking, error, choose, retry };
}
