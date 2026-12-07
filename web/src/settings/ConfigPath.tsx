import { useEffect, useId, useState } from 'react';
import { Check, ChevronDown, Copy } from 'lucide-react';
import { displayPath } from '../chat/labels';
import { Hint, IconButton } from '../ui';

/** Keep the file name visible; expansion and copying always use the complete native path. */
export function ConfigPath({ path }: { path: string }) {
  const value = displayPath(path); const id = useId();
  const [expanded, setExpanded] = useState(false); const [status, setStatus] = useState('');
  useEffect(() => { setExpanded(false); setStatus(''); }, [path]);
  const split = Math.max(value.lastIndexOf('/'), value.lastIndexOf('\\')) + 1;
  async function copy() {
    try { await navigator.clipboard.writeText(value); setStatus('已复制完整路径'); }
    catch { setExpanded(true); setStatus('无法访问剪贴板，请选择完整路径复制。'); }
  }
  return <div className="config-path">
    <div className="config-path-controls"><Hint label={value}><button type="button" className="config-path-toggle" aria-label={expanded ? '收起完整路径' : '查看完整路径'} aria-expanded={expanded} aria-controls={id} onClick={() => setExpanded(!expanded)}>
      <code><span>{value.slice(0, split)}</span><span>{value.slice(split)}</span></code><ChevronDown size={14} aria-hidden/>
    </button></Hint><IconButton size="sm" label="复制完整路径" icon={status === '已复制完整路径' ? <Check size={16}/> : <Copy size={16}/>} onClick={() => void copy()}/></div>
    <code id={id} className="config-path-full" hidden={!expanded}>{value}</code>
    {status && <span className="config-path-status" role="status">{status}</span>}
  </div>;
}
