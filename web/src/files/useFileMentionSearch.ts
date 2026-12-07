import { useCallback, useRef, useState } from 'react';
import { asApiError, type ApiClient } from '../api';
import { errorDetail } from '../ui';
import type { WorkspaceFileSearch } from './types';

/** A requested file menu is local to this Project; stale responses never become another query's choices. */
export function useFileMentionSearch(api: ApiClient, projectId: string, connected: boolean) {
  const [result, setResult] = useState<{ query: string; data: WorkspaceFileSearch; at: number } | null>(null);
  const [status, setStatus] = useState<'loading' | 'ready' | 'error'>('loading'); const [error, setError] = useState('');
  // The raw text behind `error`, for a caller that shows 「详情」; `error` itself stays a one-sentence summary.
  const [detail, setDetail] = useState('');
  const request = useRef<{ query: string; controller: AbortController } | null>(null);
  const latest = useRef({ api, projectId, connected, result }); latest.current = { api, projectId, connected, result };
  const load = useCallback((query: string, refresh = false) => {
    const now = latest.current;
    if (!now.connected) { setStatus('error'); setError('连接恢复后可选择文件。'); setDetail(''); return; }
    if (request.current?.query === query) return;
    if (!refresh && now.result?.query === query && Date.now() - now.result.at < 10000) { setStatus('ready'); return; }
    request.current?.controller.abort(); const controller = new AbortController(); const flight = { query, controller }; request.current = flight;
    setStatus('loading'); setError(''); setDetail('');
    now.api.workspaceFileSearch(now.projectId, query, controller.signal).then(data => {
      if (request.current !== flight || latest.current.api !== now.api || latest.current.projectId !== now.projectId) return;
      setResult({ query, data, at: Date.now() }); setStatus('ready');
    }).catch(failed => { if (request.current === flight) { setStatus('error'); setError('文件列表没有载入，请重试。'); setDetail(errorDetail(failed) || asApiError(failed).message); } })
      .finally(() => { if (request.current === flight) request.current = null; });
  }, []);
  return { items: result?.data.items ?? [], truncated: result?.data.truncated ?? false, query: result?.query, status, error, errorDetail: detail, load };
}
