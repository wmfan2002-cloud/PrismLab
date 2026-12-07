import { useEffect, useState } from 'react';
import { FolderOpen, HardDrive, RefreshCw } from 'lucide-react';
import { asApiError, type ApiClient, type ApiError } from '../api';
import { IconButton, InlineLoading, Notice } from '../ui';
import { ConfigPath } from './ConfigPath';
import { ErrorNotice } from './ErrorNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import CommandNotice from '../chat/CommandNotice';
import type { StorageLocation, StorageLocations as Locations, StorageOpenWrite } from './types';

const LABELS: Record<StorageLocation['kind'], string> = { catalog: '资源目录', agent_config: '渠道配置', workspace: '项目工作区', project_state: '项目状态' };
const STATUS: Record<StorageLocation['status'], string> = { available: '可打开', missing: '尚未创建', unreadable: '无法读取' };
const keyOf = (item: StorageLocation) => JSON.stringify([item.kind, item.project_id]);

/** The service chooses each directory. The client only copies its path or explicitly asks to open that registered root. */
export default function StorageLocations({ api, projectId, connected, disabled, onFailure, openRequest = 0 }: {
  api: ApiClient; projectId?: string; connected: boolean; disabled: boolean; onFailure?: (error: ApiError) => void; openRequest?: number;
}) {
  const [open, setOpen] = useState(false); const [value, setValue] = useState<Locations | null>(null);
  useEffect(() => { if (openRequest) setOpen(true); }, [openRequest]);
  const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [request, setRequest] = useState(0);
  const [opening, setOpening] = useState<string | null>(null); const [message, setMessage] = useState('');
  const failure = useLatest(onFailure); const apiRef = useLatest(api); const command = useCommand(error => { if (error.status === 401 || error.status === 403 || error.status === 0) failure.current?.(error); });
  useEffect(() => {
    if (!open || !connected) { setLoading(false); return; }
    let current = true; const controller = new AbortController(); setLoading(true); setError('');
    api.storageLocations(controller.signal).then(next => { if (current) setValue(next); }).catch(failed => {
      if (!current) return;
      const next = asApiError(failed); setError(next.message); if (next.status === 401 || next.status === 403 || next.status === 0) failure.current?.(next);
    }).finally(() => { if (current) setLoading(false); });
    return () => { current = false; controller.abort(); };
  }, [api, open, connected, request, failure]);
  function openDirectory(item: StorageLocation) {
    if (!connected || disabled || command.locked || item.status !== 'available') return;
    const body: StorageOpenWrite = { kind: item.kind, ...(item.project_id ? { project_id: item.project_id } : {}) };
    setOpening(keyOf(item)); setMessage('');
    command.execute(() => apiRef.current.openStorageLocation(body), next => setMessage(next.message));
  }
  const items = [...value?.items ?? []].sort((left, right) => Number(!!left.project_id && left.project_id !== projectId) - Number(!!right.project_id && right.project_id !== projectId));
  return <details className="storage-locations" open={open} onToggle={event => setOpen(event.currentTarget.open)}><summary><HardDrive size={14}/><span>存储位置</span></summary><div className="storage-locations-content">
    <header><IconButton size="sm" label="刷新存储位置" icon={<RefreshCw size={16}/>} disabled={!connected || loading || command.locked || disabled} busy={loading} onClick={() => setRequest(count => count + 1)}/></header>
    {!connected && <Notice compact tone="warning">连接恢复后可读取或打开目录。</Notice>}
    {loading && !value && <InlineLoading>正在读取存储位置…</InlineLoading>}{error && <ErrorNotice compact role="alert" summary={value ? '刷新失败，已保留上次读取的位置。' : '无法读取存储位置，请重试。'} detail={error}/>}
    {value?.truncated && <Notice compact tone="warning">已达读取上限，部分项目目录未列出。</Notice>}
    {value && !items.length && <p className="choice-help">暂无可显示的目录。</p>}
    <ul>{items.map(item => <li key={keyOf(item)}><header><div><strong>{LABELS[item.kind]}</strong>{item.project_id && <small>{item.project_name ?? item.project_id}{item.project_id === projectId && ' · 当前项目'}</small>}</div><span className={item.status === 'available' ? 'storage-location-state' : 'storage-location-state unavailable'}>{STATUS[item.status]}</span><IconButton size="sm" label={`打开 ${item.project_name ? `${item.project_name} · ` : ''}${LABELS[item.kind]}`} icon={<FolderOpen size={16}/>} busy={command.busy && opening === keyOf(item)} disabled={!connected || disabled || command.locked || item.status !== 'available'} onClick={() => openDirectory(item)}/></header><ConfigPath path={item.path}/></li>)}</ul>
    <CommandNotice command={command} connected={connected}/>{message && <p className="storage-open-message" role="status">{message}</p>}
  </div></details>;
}
