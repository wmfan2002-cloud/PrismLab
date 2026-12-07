import { useRef, useState } from 'react';
import { ApiClient, asApiError, type ApiError } from '../api';
import { useLabWork } from '../labActivity';
import type { LocalResourceImport, RemoteSkillImport, ResourceDelete, ResourceReceipt, ResourceWrite } from './types';

type Pending = { id: string; body: ResourceWrite | ResourceDelete | LocalResourceImport | RemoteSkillImport; remove: boolean; local?: boolean; remote?: boolean; onSuccess: (receipt: ResourceReceipt) => void };
const NOT_EXECUTED = new Set(['agent_config_not_configured', 'agent_config_starting', 'agent_config_unavailable', 'busy']);

export function useResourceMutation(api: ApiClient) {
  const latestApi = useRef(api); latestApi.current = api;
  const pending = useRef<Pending | null>(null); const flight = useRef(false); const unknown = useRef(false);
  const [busy, setBusy] = useState(false); const [uncertain, setUncertain] = useState(false);
  const [error, setError] = useState<ApiError | null>(null); const [note, setNote] = useState('');
  useLabWork('资源库保存正在处理', 'pending', busy);
  useLabWork('资源库保存结果尚未确认', 'uncertain', uncertain);

  async function perform(reconcile = false) {
    const request = pending.current; if (!request || flight.current) return;
    flight.current = true; setBusy(true); setError(null); setNote('');
    try {
      const result = reconcile ? await latestApi.current.resourceOperation(request.body.command_id)
        : request.local ? await latestApi.current.importLocalResource(request.body as LocalResourceImport)
        : request.remote ? await latestApi.current.resourceExtensions().importRemoteSkill(request.body as RemoteSkillImport)
        : request.remove ? await latestApi.current.deleteResource(request.id, request.body as ResourceDelete)
        : await latestApi.current.putResource(request.id, request.body as ResourceWrite);
      if (result.command_id !== request.body.command_id || (request.remove ? result.deleted_id !== request.id || result.resource !== null : result.resource?.resource_id !== request.id || result.deleted_id !== null)) {
        unknown.current = true; setUncertain(true); setNote('返回记录与此请求不一致，请核对原请求。'); return;
      }
      pending.current = null; unknown.current = false; setUncertain(false); request.onSuccess(result);
    } catch (value) {
      const failure = asApiError(value);
      if (reconcile) { setNote(failure.code === 'not_found' ? '未找到原请求记录，可以重试同一请求；当前草稿仍保留。' : failure.message); return; }
      // A retry failure describes only that attempt. It cannot prove that an
      // earlier request with a lost response did not already commit.
      unknown.current = unknown.current || failure.status === 0 || failure.status >= 500 && !NOT_EXECUTED.has(failure.code);
      setUncertain(unknown.current); setError(failure);
      if (!unknown.current) pending.current = null;
    } finally { flight.current = false; setBusy(false); }
  }
  function execute(id: string, body: ResourceWrite | ResourceDelete, remove: boolean, onSuccess: Pending['onSuccess']) {
    if (flight.current || unknown.current) return;
    pending.current = { id, body: structuredClone(body), remove, onSuccess }; void perform();
  }
  function clear() { if (!flight.current && !unknown.current) { setError(null); setNote(''); pending.current = null; } }
  function importLocal(body: LocalResourceImport, onSuccess: Pending['onSuccess']) {
    if (flight.current || unknown.current) return;
    pending.current = { id: body.resource_id, body: structuredClone(body), remove: false, local: true, onSuccess }; void perform();
  }
  function importRemote(body: RemoteSkillImport, onSuccess: Pending['onSuccess']) {
    if (flight.current || unknown.current) return;
    pending.current = { id: body.resource_id, body: structuredClone(body), remove: false, remote: true, onSuccess }; void perform();
  }
  return { execute, importLocal, importRemote, retry: () => void perform(), reconcile: () => void perform(true), clear, busy, uncertain, error, note, locked: busy || uncertain };
}
