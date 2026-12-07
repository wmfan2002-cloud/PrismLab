import { Plus, Trash2 } from 'lucide-react';
import { newId } from '../api';
import { Button, Field, IconButton } from '../ui';
import type { ApiAuth, ChannelView, SecretUpdate } from './types';

export type HeaderDraft = { id: string; name: string; value: string; mode: 'keep' | 'set' | 'clear'; saved: boolean };

export function headerDrafts(channel?: ChannelView): HeaderDraft[] {
  return Object.keys(channel?.header_masks ?? {}).map(name => ({ id: newId('header'), name, value: '', mode: 'keep', saved: true }));
}

/** Unedited values follow the freshly reviewed channel; typed replacements remain explicit. */
export function rebaseHeaderDrafts(rows: HeaderDraft[], latest: ChannelView): HeaderDraft[] {
  const masks = latest.header_masks ?? {};
  const next = rows.filter(row => row.mode === 'set' || Object.hasOwn(masks, row.name.toLowerCase()))
    .map(row => ({ ...row, saved: Object.hasOwn(masks, row.name.toLowerCase()) }));
  const names = new Set(next.map(row => row.name.toLowerCase()));
  return [...next, ...headerDrafts(latest).filter(row => !names.has(row.name))];
}

export function headerUpdates(rows: HeaderDraft[]): Record<string, SecretUpdate> {
  return Object.fromEntries(rows.map(row => [row.name.toLowerCase(), row.mode === 'set' ? { op: 'set', value: row.value } : { op: row.mode }]));
}

export function headerProblem(rows: HeaderDraft[], auth: ApiAuth): string | null {
  const names = new Set<string>();
  let bytes = 0;
  if (rows.filter(row => row.mode !== 'clear').length > 64) return '额外请求头最多 64 项。';
  for (const row of rows) {
    const name = row.name.toLowerCase();
    if (!name || name.length > 128 || !/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(name)) return '请填写有效的 HTTP 请求头名称。';
    if (names.has(name)) return '请求头名称重复（不区分大小写）。';
    names.add(name);
    if (row.mode === 'clear') continue;
    if (['host', 'connection', 'content-length', 'transfer-encoding', 'trailer', 'te', 'upgrade', 'proxy-authorization', 'proxy-authenticate', 'accept-encoding', 'content-type', 'accept', 'anthropic-version'].includes(name)
      || (auth === 'bearer' && name === 'authorization') || (auth === 'x-api-key' && name === 'x-api-key')) return name === 'anthropic-version' ? 'anthropic-version 由原协议设置，额外请求头不能覆盖。' : '此请求头与协议、传输或所选认证冲突。认证请使用渠道的认证方式和密钥。';
    if (row.mode === 'set') {
      if (row.value.length > 16_384 || row.value.trim() !== row.value || /[^\x20-\x7e]/.test(row.value)) return '请求头值须为可打印 ASCII 字面值，不能含换行、控制字符或首尾空白。';
      bytes += name.length + row.value.length;
    }
  }
  return bytes > 65_536 ? '额外请求头总大小超过 64 KiB。' : null;
}

export function ChannelHeaders({ rows, onChange, disabled, invalid, describedBy }: {
  rows: HeaderDraft[]; onChange: (rows: HeaderDraft[]) => void; disabled: boolean; invalid?: boolean; describedBy?: string;
}) {
  function update(id: string, patch: Partial<HeaderDraft>) {
    onChange(rows.map(row => row.id === id ? { ...row, ...patch } : row));
  }
  return <section className="channel-headers" aria-label="额外请求头">
    <div className="channel-headers-heading"><strong>额外请求头</strong><Button size="sm" variant="quiet" icon={<Plus size={14}/>} disabled={disabled || rows.filter(row => row.mode !== 'clear').length >= 64} onClick={() => onChange([...rows, { id: newId('header'), name: '', value: '', mode: 'set', saved: false }])}>添加请求头</Button></div>
    {rows.map((row, index) => <div className="channel-header-row" key={row.id} data-cleared={row.mode === 'clear' || undefined}>
      <Field label={`请求头名称 ${index + 1}`}><input data-channel-field="headers" value={row.name} readOnly={row.saved} disabled={disabled} placeholder="User-Agent" spellCheck={false} autoComplete="off" maxLength={128} aria-invalid={invalid || undefined} aria-describedby={describedBy} onChange={event => update(row.id, { name: event.target.value })}/></Field>
      <Field label={`请求头值 ${index + 1}`}><input type="password" value={row.value} disabled={disabled || row.mode !== 'set'} placeholder={row.mode === 'keep' ? '已保存 ••••••••' : row.mode === 'clear' ? '保存后移除' : '填写字面值'} spellCheck={false} autoCapitalize="off" autoComplete="new-password" maxLength={16_384} aria-invalid={invalid || undefined} aria-describedby={describedBy} onChange={event => update(row.id, { value: event.target.value })}/></Field>
      {row.saved ? <Field label={`请求头操作 ${index + 1}`}><select value={row.mode} disabled={disabled} onChange={event => update(row.id, { mode: event.target.value as HeaderDraft['mode'], value: '' })}><option value="keep">保留现有值</option><option value="set">替换为新值</option><option value="clear">移除请求头</option></select></Field> : <span className="channel-header-new">新请求头</span>}
      <IconButton size="sm" label={row.saved ? `移除请求头 ${row.name}` : `移除请求头行 ${index + 1}`} icon={<Trash2 size={16}/>} disabled={disabled || row.mode === 'clear'} onClick={() => row.saved ? update(row.id, { mode: 'clear', value: '' }) : onChange(rows.filter(item => item.id !== row.id))}/>
    </div>)}
  </section>;
}
