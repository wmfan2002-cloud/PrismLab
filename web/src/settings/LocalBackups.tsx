import { useEffect, useMemo, useState } from 'react';
import { Archive, Check, Copy, History, RefreshCw, RotateCcw, ShieldCheck } from 'lucide-react';
import { asApiError, type ApiClient, type ApiError } from '../api';
import { Button, IconButton, InlineLoading, Notice, TextButton } from '../ui';
import { ErrorNotice } from './ErrorNotice';
import { useCommand, useLatest } from '../chat/useCommand';
import CommandNotice from '../chat/CommandNotice';
import { ConfigPath } from './ConfigPath';
import { currentPlatform } from './labels';
import type { BackupPreview, BackupSelection, ConfigRestoreSummary, LocalBackupList, LocalRestorePreview, LocalRestoreReceipt } from './localBackupTypes';

const selectedLabel = (selection: BackupSelection) => [selection.configuration && '配置', selection.lab_state && 'Lab 状态'].filter(Boolean).join(' · ');
const RESTORE_STATUS: Record<LocalRestoreReceipt['status'], string> = {
  preparing: '恢复尚未完成。',
  needs_attention: '恢复需要处理，详情见下。',
  complete: '恢复已完成。',
  partial: '仅部分内容已恢复，详情见下。',
  rolled_back: '已回退到恢复前的状态。',
};
const size = (value: string) => { const bytes = Number(value); return bytes >= 1024 ** 3 ? `${(bytes / 1024 ** 3).toFixed(2)} GiB` : bytes >= 1024 ** 2 ? `${(bytes / 1024 ** 2).toFixed(1)} MiB` : bytes >= 1024 ? `${(bytes / 1024).toFixed(1)} KiB` : `${bytes} B`; };
const date = (value: string) => new Intl.DateTimeFormat('zh-CN', { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(Number(value)));

function CopyCommand({ command, label }: { command: string; label: string }) {
  const [copied, setCopied] = useState(false); const [error, setError] = useState('');
  useEffect(() => { setCopied(false); setError(''); }, [command]);
  async function copy() { try { await navigator.clipboard.writeText(command); setCopied(true); setError(''); } catch { setError('请在下方选中完整命令复制。'); } }
  return <div className="local-backup-command"><header><strong>{label}</strong><IconButton size="sm" label={`复制${label}`} icon={copied ? <Check size={16}/> : <Copy size={16}/>} onClick={() => void copy()}/></header>
    <textarea aria-label={label} value={command} readOnly spellCheck={false} rows={3} onFocus={event => event.currentTarget.select()}/>
    {copied && <span role="status">已复制命令</span>}{error && <span role="status">{error}</span>}
  </div>;
}

function ConfigurationSummary({ value, onOpenChannels, onOpenResources }: { value: ConfigRestoreSummary; onOpenChannels?: () => void; onOpenResources?: () => void }) {
  const pending = value.items.filter(item => item.outcome === 'needs_values' || item.outcome === 'kept_current');
  const retained = value.items.filter(item => item.outcome === 'restored_with_current_values' || item.outcome === 'kept_current_private_snapshot');
  return <div className="local-backup-config-summary"><p><ShieldCheck size={12}/>{value.status === 'complete' ? '公开配置可完整恢复' : '公开配置有待补充项'}{retained.length > 0 && `；${retained.length} 项沿用本机私有值或冻结版本`}</p>
    {pending.length > 0 && <><Notice compact tone="warning">按清单补充缺值，并核对原冻结版本。</Notice>
      <ul>{pending.map(item => <li key={`${item.kind}:${item.id}`}><strong>{item.name}</strong><span>{item.outcome === 'kept_current' ? '保留当前配置' : '待补充'}</span><p>{item.required_fields.join('、')}</p><code>{item.id}</code></li>)}</ul>
      <div className="local-backup-actions">{onOpenChannels && pending.some(item => item.kind === 'channel') && <TextButton onClick={onOpenChannels}>补充渠道</TextButton>}{onOpenResources && pending.some(item => item.kind !== 'channel') && <TextButton onClick={onOpenResources}>核对资源</TextButton>}</div></>}
    {!value.binding_key_available && pending.length > 0 && <p>本机连接证明已丢失，未合并敏感值。</p>}
  </div>;
}

export default function LocalBackups({ api, connected, disabled = false, onFailure, onOpenChannels, onOpenResources }: {
  api: ApiClient; connected: boolean; disabled?: boolean; onFailure?: (error: ApiError) => void;
  onOpenChannels?: () => void; onOpenResources?: () => void;
}) {
  const backups = useMemo(() => api.localBackups(), [api]);
  const [value, setValue] = useState<LocalBackupList | null>(null); const [loading, setLoading] = useState(false); const [error, setError] = useState(''); const [refresh, setRefresh] = useState(0);
  const [selection, setSelection] = useState<BackupSelection>({ configuration: true, lab_state: true });
  const [preview, setPreview] = useState<BackupPreview | null>(null); const [restore, setRestore] = useState<LocalRestorePreview | null>(null);
  const [message, setMessage] = useState(''); const [action, setAction] = useState('');
  const failure = useLatest(onFailure); const command = useCommand(error => { if (error.status === 401 || error.status === 403 || error.status === 0) failure.current?.(error); });
  const locked = !connected || disabled || command.locked;
  const restoreTerminalHint = currentPlatform() === 'windows'
    ? '在 PowerShell 中运行下面的命令；核对终端的最新漂移预览，按 Enter 才恢复。'
    : '在终端中运行下面的命令；核对终端的最新漂移预览，按 Enter 才恢复。';
  useEffect(() => {
    if (!connected) { setLoading(false); return; }
    let current = true; const controller = new AbortController(); setLoading(true); setError('');
    backups.list(controller.signal).then(next => { if (current) { setValue(next); if (!next.configuration_available) setSelection(selection => ({ ...selection, configuration: false })); } }).catch(error => {
      if (!current) return; const next = asApiError(error); setError(next.message); if (next.status === 401 || next.status === 403 || next.status === 0) failure.current?.(next);
    }).finally(() => { if (current) setLoading(false); });
    return () => { current = false; controller.abort(); };
  }, [backups, connected, refresh, failure]);
  useEffect(() => {
    if (!command.uncertain || !preview) return;
    const receipt = value?.items.find(item => item.backup_id === `backup-${preview.preview_id}`);
    if (receipt) command.confirmResult(receipt);
  }, [command.uncertain, value, preview]);
  function changeSelection(key: keyof BackupSelection, checked: boolean) { if (locked) return; setSelection(selection => ({ ...selection, [key]: checked })); setPreview(null); setMessage(''); command.clear(); }
  function prepare() { if (locked || (!selection.configuration && !selection.lab_state)) return; setAction('preview'); setMessage(''); command.execute(() => backups.preview({ ...selection }), result => { setPreview(result); setRestore(null); }); }
  function create() { if (locked || !preview) return; const id = preview.preview_id; setAction('create'); setMessage(''); command.execute(() => backups.create(id), result => { setMessage(`已保存${selectedLabel(result.selection)}备份 · ${result.file_count} 个文件 · ${size(result.bytes)}`); setPreview(null); setRefresh(count => count + 1); }); }
  function previewRestore(id: string) { if (locked) return; setAction(`restore:${id}`); setMessage(''); command.execute(() => backups.restorePreview(id), result => { setRestore(result); setPreview(null); }); }
  return <section className="local-backups" aria-labelledby="local-backups-title"><header className="local-backups-heading"><div><h2 id="local-backups-title"><Archive size={20}/>备份与恢复</h2></div><IconButton label="刷新备份" icon={<RefreshCw size={16}/>} busy={loading} disabled={!connected || disabled || command.locked || loading} onClick={() => setRefresh(count => count + 1)}/></header>
    {!connected && <Notice compact tone="warning">恢复连接后可读取备份或创建新备份。</Notice>}
    {loading && !value && <InlineLoading>正在读取备份…</InlineLoading>}{error && <ErrorNotice compact role="alert" summary="无法读取备份。" detail={error}/>}
    {value && <><div className="local-backup-location"><span>备份目录</span><ConfigPath path={value.directory}/></div>
      <div className="local-backup-new"><h3>新建备份</h3><div className="local-backup-choices"><label><input type="checkbox" checked={selection.configuration} disabled={locked || !value.configuration_available} onChange={event => changeSelection('configuration', event.target.checked)}/><span><strong>配置</strong><small>渠道、资源、Skills、模板与并发设置</small></span></label><label><input type="checkbox" checked={selection.lab_state} disabled={locked} onChange={event => changeSelection('lab_state', event.target.checked)}/><span><strong>Lab 状态</strong><small>计划、任务、消息、登记会话、资料版本与草稿</small></span></label></div>
        {!value.configuration_available && <p>配置尚未载入，只能备份 Lab 状态。</p>}
        <p>凭据值和 Agent 原生目录不进入备份；恢复时保留本机凭据，缺值会逐项列出。</p>
        <Button icon={<Archive size={16}/>} disabled={locked || (!selection.configuration && !selection.lab_state)} busy={command.busy && action === 'preview'} onClick={prepare}>预览备份范围</Button>
      </div>
      {preview && <div className="local-backup-preview"><h3>确认保存{selectedLabel(preview.selection)}</h3><p>{preview.projects.length} 个登记项目 · {preview.file_count} 个候选文件 · 当前主文件约 {size(preview.estimated_source_bytes)}</p>
        <details><summary>查看项目与数据库格式</summary><ul>{preview.projects.map(project => <li key={project.project_id}><strong>{project.name}</strong><ConfigPath path={project.workspace}/></li>)}</ul><ul>{Object.entries(preview.schemas).map(([path, schema]) => <li key={path}><ConfigPath path={path}/><span>{schema ? `schema ${schema.schema}` : '原文件不存在'}</span></li>)}</ul></details>
        <div className="local-backup-actions"><Button variant="primary" icon={<Check size={16}/>} busy={command.busy && action === 'create'} disabled={locked} onClick={create}>确认保存备份</Button><Button variant="quiet" disabled={command.locked} onClick={() => setPreview(null)}>取消</Button></div>
      </div>}
      {message && <Notice compact tone="success" role="status">{message}</Notice>}
      {value.last_restore && <div className="local-backup-last"><h3><History size={16}/>最近一次恢复</h3><Notice compact tone={value.last_restore.status === 'partial' || value.last_restore.status === 'needs_attention' ? 'warning' : 'info'} detail={value.last_restore.message}>{RESTORE_STATUS[value.last_restore.status]}</Notice>
        {value.last_restore.configuration && <ConfigurationSummary value={value.last_restore.configuration} onOpenChannels={onOpenChannels} onOpenResources={onOpenResources}/>}
        <ConfigPath path={value.last_restore.receipt_path}/><details><summary>原状态回退命令</summary><p>正常退出 Lab 后执行；回退会先核对后续修改。</p><CopyCommand command={value.last_restore.rollback_command} label="回退命令"/></details>
      </div>}
      <div className="local-backup-history"><h3>已保存的备份 <span>{value.items.length}</span></h3>{!value.items.length ? <p>还没有备份。</p> : <ul>{value.items.map(item => <li key={item.backup_id}><div><strong>{selectedLabel(item.selection)}</strong><time dateTime={new Date(Number(item.created_at_ms)).toISOString()}>{date(item.created_at_ms)}</time><span>{item.file_count} 个文件 · {size(item.bytes)} · v{item.product_version}</span>{item.excluded_sensitive_files > 0 && <span>{item.excluded_sensitive_files} 份含凭据资料未复制，原版本信息保留</span>}</div><Button size="sm" icon={<RotateCcw size={14}/>} disabled={locked} busy={command.busy && action === `restore:${item.backup_id}`} onClick={() => previewRestore(item.backup_id)}>预览恢复</Button><ConfigPath path={item.manifest_path}/></li>)}</ul>}</div>
      {restore && <div className="local-backup-restore"><header><h3>恢复{selectedLabel(restore.selection)}</h3><Button variant="quiet" size="sm" onClick={() => setRestore(null)}>收起</Button></header><p>{restore.selection.lab_state ? '恢复后工作保持暂停；原输入送达和未知副作用记录保留。' : '只恢复配置，Lab 工作状态保持。'}</p>
        {restore.configuration && <ConfigurationSummary value={restore.configuration} onOpenChannels={onOpenChannels} onOpenResources={onOpenResources}/>}
        {restore.excluded_sensitive_files > 0 && <Notice compact tone="warning">{restore.excluded_sensitive_files} 份含凭据资料没有进入备份，恢复会保留本机现存内容。</Notice>}
        <details><summary>查看 {restore.files.length} 个恢复目标</summary><ul className="local-backup-targets">{restore.files.map(file => <li key={file.path}><ConfigPath path={file.path}/><span>{file.operation === 'block_unmatched_frozen_snapshot' ? '停用不匹配的原冻结引用；原字节保留回退' : file.operation === 'restore_absence' ? '恢复为原不存在' : file.operation.includes('keep_current') ? '保留当前内容' : '恢复备份内容'}{file.backup_schema != null && ` · schema ${file.current_schema ?? '无'} → ${file.backup_schema}`}</span></li>)}</ul></details>
        <ol><li>从服务菜单正常退出所属 Lab。</li><li>{restoreTerminalHint}</li><li>用原启动入口重新打开 Lab，查看恢复回执和待补充项。</li></ol>
        <CopyCommand command={restore.restore_command} label="恢复命令"/>
      </div>}
    </>}
    <CommandNotice command={command} connected={connected}/>{command.uncertain && <Button size="sm" disabled={loading || !connected} onClick={() => setRefresh(count => count + 1)}>核对已保存备份</Button>}
  </section>;
}
