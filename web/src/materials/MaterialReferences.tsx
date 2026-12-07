import { useEffect, useState } from 'react';
import { ArrowUpRight, RefreshCw } from 'lucide-react';
import { ApiClient, ApiError, asApiError } from '../api';
import { Button, IconButton } from '../ui';
import { useLatest } from '../chat/useCommand';
import { materialKey, materialSourceSummary } from './presentation';
import type { MaterialRef, MaterialView } from './types';

type Resolution = { value: MaterialView } | { unavailable: true };

/** Exact-reference reads report the current local version without changing the saved input or following shared provenance. */
export default function MaterialReferences({ api, projectId, values, materials, connected, disabled, onOpen, onFailure }: {
  api: ApiClient; projectId: string; values: MaterialRef[]; materials: MaterialView[]; connected: boolean; disabled: boolean;
  onOpen: (value: MaterialRef) => void; onFailure: (error: ApiError) => void;
}) {
  const scope = JSON.stringify([projectId, api.conversationId ?? null, values]);
  const knownVersions = JSON.stringify(values.map(ref => materials.find(item => item.material_id === ref.material_id)?.latest_version ?? null));
  const [resolved, setResolved] = useState<{ api: ApiClient; scope: string; items: Record<string, Resolution> } | null>(null);
  const [refresh, setRefresh] = useState(0); const failure = useLatest(onFailure);
  useEffect(() => {
    const focus = () => { if (document.visibilityState !== 'hidden') setRefresh(value => value + 1); };
    window.addEventListener('focus', focus); return () => window.removeEventListener('focus', focus);
  }, []);
  useEffect(() => {
    if (!connected) return;
    let active = true; let cursor = 0; const refs = (JSON.parse(scope) as [string, string | null, MaterialRef[]])[2];
    setResolved({ api, scope, items: {} });
    const store = (ref: MaterialRef, result: Resolution) => { if (active) setResolved(current => current?.api === api && current.scope === scope ? { ...current, items: { ...current.items, [materialKey(ref)]: result } } : current); };
    async function read() {
      while (active && cursor < refs.length) {
        const ref = refs[cursor++];
        try {
          const value = await api.material(projectId, ref.material_id, ref.version);
          if (!active) return;
          if (value.material_id !== ref.material_id || value.version !== ref.version || !/^[1-9]\d*$/.test(value.latest_version) || BigInt(value.latest_version) < BigInt(ref.version)) throw new ApiError('material_version_mismatch', '返回的输入资料版本不一致，请重新核对。', 409);
          store(ref, { value });
        } catch (error) { if (active) { store(ref, { unavailable: true }); failure.current(asApiError(error)); } }
      }
    }
    // Read every saved reference, with bounded concurrency independent of library pagination.
    for (let worker = 0; worker < Math.min(4, refs.length); worker++) void read();
    return () => { active = false; };
  }, [api, projectId, scope, knownVersions, connected, refresh, failure]);
  const items = resolved?.api === api && resolved.scope === scope ? resolved.items : {};
  const pending = connected && values.some(ref => !items[materialKey(ref)]);
  const updated = connected ? values.filter(ref => { const result = items[materialKey(ref)]; return result && 'value' in result && result.value.latest_version !== ref.version; }).length : 0;
  return <section className="material-inputs" aria-label="输入资料版本">
    <header><h5>使用的资料</h5><IconButton label="重新核对输入版本" icon={<RefreshCw size={14}/>} disabled={!connected || disabled || pending} onClick={() => setRefresh(value => value + 1)}/></header>
    {updated > 0 && <p className="material-input-updates" role="status">{updated} 份输入有新版本</p>}
    <ul>{values.map(ref => {
      const result = items[materialKey(ref)]; const checked = connected && result && 'value' in result ? result.value : null;
      const value = result && 'value' in result ? result.value : materials.find(item => item.material_id === ref.material_id && item.version === ref.version);
      const newer = !!checked && checked.latest_version !== ref.version; const unavailable = !connected || !!result && 'unavailable' in result;
      return <li key={materialKey(ref)}><strong>{value?.title ?? '资料标题未载入'}</strong>
        <p className={`material-input-version${newer ? ' updated' : ''}`}>使用 v{ref.version}{checked ? newer ? ` · 当前 v${checked.latest_version}` : ' · 仍是当前版本' : unavailable ? ' · 无法核对当前版本' : ' · 正在核对当前版本…'}</p>
        {value?.shared_source && <small>{materialSourceSummary(value.shared_source)} · 按本对话副本核对</small>}
        <div className="material-input-actions"><Button size="sm" variant="quiet" icon={<ArrowUpRight size={14}/>} disabled={disabled} onClick={() => onOpen(ref)}>查看使用的 v{ref.version}</Button>{newer && <Button size="sm" variant="quiet" icon={<ArrowUpRight size={14}/>} disabled={disabled} onClick={() => onOpen({ material_id: ref.material_id, version: checked.latest_version })}>查看当前 v{checked.latest_version}</Button>}</div>
      </li>;
    })}</ul>
  </section>;
}
