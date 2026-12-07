import { useEffect, useRef } from 'react';
import { Button, Field, Notice } from '../ui';
import type { AgentInstance } from './types';

/** The opening instance revision owns this draft; concurrent edits require an explicit rebase. */
export default function InstanceInstructionsEditor({ base, current, value, onChange, disabled, busy, onSave, onCancel, onAdopt }: {
  base: AgentInstance; current?: AgentInstance; value: string; onChange: (value: string) => void;
  disabled: boolean; busy: boolean; onSave: () => void; onCancel: () => void; onAdopt: (useSaved: boolean) => void;
}) {
  const input = useRef<HTMLTextAreaElement>(null); const changed = !current || current.version !== base.version;
  useEffect(() => { input.current?.focus({ preventScroll: true }); }, []);
  return <section className="instance-instructions-editor"><header><strong>{base.label} · 常驻说明</strong></header>
    <Field label="每轮工作沿用的说明" hint="例如研究方向、写作风格或本实例的分工约定。保存后从下一轮起生效。"><textarea ref={input} rows={6} maxLength={16000} value={value} disabled={disabled} onChange={event => onChange(event.target.value)} placeholder="输入这个实例需要一直记住的工作说明…"/></Field>
    {changed && <Notice compact tone="warning">{current ? '实例已更新，请核对后再保存。' : '实例暂未在当前列表中，重新读取团队后继续保存。'}{current && <><Button size="sm" variant="quiet" disabled={disabled} onClick={() => onAdopt(false)}>保留填写并重新核对</Button><Button size="sm" variant="quiet" disabled={disabled} onClick={() => onAdopt(true)}>使用已保存说明</Button></>}</Notice>}
    <footer><Button size="sm" variant="quiet" onClick={onCancel} disabled={busy}>取消</Button><Button size="sm" variant="primary" onClick={onSave} busy={busy} disabled={disabled || changed || value.trim() === (base.instructions ?? '')}>保存说明</Button></footer>
  </section>;
}
