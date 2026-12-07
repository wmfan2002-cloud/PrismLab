import { useEffect, useRef, useState } from 'react';
import { asApiError } from '../api';
import { Button, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { readResourceSnapshot } from './resourceReads';
import type { SkillFinding } from './types';

type File = { path: string; byte_length?: number | null; text?: string | null; limitation?: string | null };

/** Full file text and line-addressable static evidence share one reader. */
export default function SkillEvidence({ files, findings, sourceKey, getText }: { files: File[]; findings: SkillFinding[]; sourceKey: string; getText?: (path: string) => Promise<string> }) {
  const [path, setPath] = useState('SKILL.md'); const [line, setLine] = useState<number | null>(null);
  const [text, setText] = useState<string | null>(null); const [error, setError] = useState(''); const [reading, setReading] = useState(false);
  const [retry, setRetry] = useState(0); const reader = useRef<HTMLPreElement>(null);
  const selected = files.find(file => file.path === path) ?? files.find(file => file.path === 'SKILL.md') ?? files[0];
  const load = useRef(getText); load.current = getText;
  useEffect(() => {
    let active = true; setText(null); setError(''); setReading(false);
    if (!selected) return;
    if (selected.limitation) return;
    if (typeof selected.text === 'string') { setText(selected.text); return; }
    if (!load.current) return;
    const read = load.current;
    setReading(true);
    void readResourceSnapshot(() => read(selected.path), () => !active).then(value => { if (active) setText(value); }).catch(value => { if (active) setError(asApiError(value).message); }).finally(() => { if (active) setReading(false); });
    return () => { active = false; };
  }, [sourceKey, selected?.path, selected?.text, selected?.limitation, retry]);
  useEffect(() => {
    if (line && text !== null) { reader.current?.querySelector('mark')?.scrollIntoView({ block: 'center' }); reader.current?.focus({ preventScroll: true }); }
  }, [line, text, sourceKey]);
  function locate(finding: SkillFinding) { setPath(finding.path); setLine(finding.line); }
  const lines = text?.split('\n'); const marked = line && lines && line <= lines.length ? line - 1 : null;
  return <section className="skill-evidence" aria-label="技能完整内容与静态证据">
    <h3>文件与正文 <span>{files.length} 项</span></h3>
    <ul className="skill-evidence-files">{files.map(file => <li key={file.path}><div><button type="button" className="text-button" onClick={() => { setPath(file.path); setLine(null); }}>{file.path}</button><span>{file.byte_length === null ? '字节数未报告' : `${file.byte_length ?? new TextEncoder().encode(file.text ?? '').length} 字节`}</span></div>{file.limitation && <p>{file.limitation}</p>}</li>)}</ul>
    {findings.length > 0 && <section className="skill-evidence-findings" aria-label="高风险静态命中"><h4>高风险命中 · {findings.length} 处</h4><ul>{findings.map((finding, index) => <li key={`${finding.path}/${finding.line}/${finding.code}/${index}`}><button type="button" className="text-button" onClick={() => locate(finding)}>{finding.path}:{finding.line}</button><span>{finding.reason}</span></li>)}</ul></section>}
    {selected && <div className="skill-evidence-reader"><label>查看完整文件 <select value={selected.path} onChange={event => { setPath(event.target.value); setLine(null); }}>{files.map(file => <option key={file.path} value={file.path}>{file.path}</option>)}</select></label>
      {selected.limitation ? <Notice tone="warning" compact>{selected.limitation}</Notice> : reading ? <p role="status">正在读取…</p> : text !== null ? <pre ref={reader} tabIndex={0} aria-label={`${selected.path}完整正文`}>
        {marked !== null && lines ? <>{lines.slice(0, marked).join('\n')}{marked > 0 ? '\n' : ''}<mark>{lines[marked]}</mark>{marked < lines.length - 1 ? '\n' : ''}{lines.slice(marked + 1).join('\n')}</> : text}
      </pre> : !error && <p>此文件正文尚未取得。</p>}
      {error && <ErrorNotice tone="error" compact summary="文件内容没有载入，请重试。" detail={error} action={<Button size="sm" onClick={() => setRetry(value => value + 1)}>重新读取</Button>}/>}
    </div>}
  </section>;
}
