import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ApiClient, asApiError, type ApiError } from '../api';
import { readNativeResources } from './resourceData';
import { readResourceSnapshot } from './resourceReads';
import type { LocalResourceInventory, NativeResourceReport, ResourceReceipt, ResourceView } from './types';

export function useResourceCatalog(api: ApiClient, projectId: string | undefined, connected: boolean, readNative: boolean, readLocal = false) {
  const [items, setItems] = useState<ResourceView[] | null>(null);
  const [error, setError] = useState<ApiError | null>(null); const [loading, setLoading] = useState(false);
  const [native, setNative] = useState<NativeResourceReport | null>(null);
  const [nativeError, setNativeError] = useState<ApiError | null>(null); const [nativeLoading, setNativeLoading] = useState(false);
  const [local, setLocal] = useState<LocalResourceInventory | null>(null);
  const [localError, setLocalError] = useState<ApiError | null>(null); const [localLoading, setLocalLoading] = useState(false);
  const [revision, setRevision] = useState(0); const scope = useRef(`${projectId}/${api.conversationId ?? ''}`);
  // Receipts contain identity/version only. Hide superseded content until the list supplies that version.
  const [committed, setCommitted] = useState<Record<string, ResourceReceipt['resource']>>({});
  const reload = useCallback(() => setRevision(value => value + 1), []);
  const acceptReceipt = useCallback((receipt: ResourceReceipt) => {
    const id = receipt.resource?.resource_id ?? receipt.deleted_id;
    if (id) setCommitted(previous => ({ ...previous, [id]: receipt.resource }));
    setLoading(true);
    reload();
  }, [reload]);
  useEffect(() => {
    let active = true;
    if (!connected || !readLocal) { setLocalLoading(false); return; }
    setLocalLoading(true); setLocalError(null);
    void readResourceSnapshot(() => api.localResources(), () => !active).then(value => { if (active) setLocal(value); }).catch(value => { if (active) setLocalError(asApiError(value)); }).finally(() => { if (active) setLocalLoading(false); });
    return () => { active = false; };
  }, [api, connected, readLocal, revision]);
  useEffect(() => {
    let active = true;
    if (!connected) { setLoading(false); return; }
    setLoading(true); setError(null);
    void readResourceSnapshot(() => api.resources(), () => !active).then(value => {
      if (!active) return;
      setItems(value.items);
      setCommitted(previous => {
        const resolved = Object.values(previous).filter(receipt => receipt && value.items.some(item => item.resource_id === receipt.resource_id && BigInt(item.version) >= BigInt(receipt.version)));
        if (!resolved.length) return previous;
        const next = { ...previous }; for (const receipt of resolved) delete next[receipt!.resource_id]; return next;
      });
    }).catch(value => { if (active) setError(asApiError(value)); }).finally(() => { if (active) setLoading(false); });
    return () => { active = false; };
  }, [api, connected, revision]);
  useEffect(() => {
    let active = true;
    const nextScope = `${projectId}/${api.conversationId ?? ''}`;
    if (scope.current !== nextScope) { setNative(null); setNativeError(null); scope.current = nextScope; }
    if (!connected || !readNative || !projectId) { setNativeLoading(false); return; }
    setNativeLoading(true); setNativeError(null);
    void readNativeResources(api.forProject(projectId), () => !active).then(value => { if (active) setNative(value); }).catch(value => { if (active) setNativeError(asApiError(value)); }).finally(() => { if (active) setNativeLoading(false); });
    return () => { active = false; };
  }, [api, projectId, connected, readNative, revision]);
  const sameScope = scope.current === `${projectId}/${api.conversationId ?? ''}`;
  const pending = useMemo(() => Object.values(committed).filter((receipt): receipt is NonNullable<ResourceReceipt['resource']> => !!receipt && !items?.some(item => item.resource_id === receipt.resource_id && BigInt(item.version) >= BigInt(receipt.version))).map(receipt => ({ ...receipt, missing: !loading && !error && !!items && !items.some(item => item.resource_id === receipt.resource_id) })), [committed, items, loading, error]);
  const currentItems = useMemo(() => items?.filter(item => !Object.prototype.hasOwnProperty.call(committed, item.resource_id) || committed[item.resource_id] && BigInt(item.version) >= BigInt(committed[item.resource_id]!.version)) ?? null, [committed, items]);
  return { items: currentItems, pending, error, loading, local, localError, localLoading, native: sameScope ? native : null, nativeError: sameScope ? nativeError : null, nativeLoading, reload, acceptReceipt };
}
