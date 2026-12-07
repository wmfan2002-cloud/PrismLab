import { useEffect, useId, useRef, useState } from 'react';
import { ArrowLeft, Code2, FileText, Plus, Trash2 } from 'lucide-react';
import { ApiClient, newId } from '../api';
import { Button, Field, IconButton, Modal, ModalFooter, Notice, StatusChip } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { duplicateRows, mcpDraftJson, mcpDraftOf, mcpInput, mergeMcpDraft, parseMcpJson, projectMcpTransport, type McpDraft, type McpIssue, type SecretRow } from './mcpDraft';
import { RESOURCE_SECRET_MASK as MASK, type ResourceInput, type ResourceReceipt, type ResourceView } from './types';
import { useResourceMutation } from './useResourceMutation';

const PRIVATE_NETWORK_WARNING = '开启后，此服务及其 OAuth 可访问局域网/私网地址和代理 Fake-IP（198.18.0.0/15），请只对可信服务开启。';

export default function ResourceEditor({ api, connected, kind, initial, template, others, onClose, onSaved }: {
  api: ApiClient; connected: boolean; kind: 'prompt' | 'mcp'; initial?: ResourceView; others: ResourceView[];
  /** A new MCP definition starts from this draft (a built-in template); the user still reviews and saves it. */
  template?: McpDraft; onClose: () => void; onSaved: (receipt: ResourceReceipt) => void;
}) {
  const [resourceId] = useState(() => initial?.resource_id ?? newId('resource'));
  const [base, setBase] = useState(initial); const [latest, setLatest] = useState<(Omit<ResourceView, 'definition'> & { definition: Exclude<ResourceView['definition'], { kind: 'skill' }> }) | null>(null);
  const [loadingLatest, setLoadingLatest] = useState(false); const [loadNote, setLoadNote] = useState('');
  const [conflicted, setConflicted] = useState(false);
  const [prompt, setPrompt] = useState(() => initial?.definition.kind === 'prompt' ? initial.definition : { kind: 'prompt' as const, name: '', description: '', body: '' });
  const [mcp, setMcp] = useState(() => template ?? mcpDraftOf(initial?.definition.kind === 'mcp' ? initial.definition : undefined));
  const [mode, setMode] = useState<'form' | 'json'>('form'); const [json, setJson] = useState(() => mcpDraftJson(mcp));
  const [issue, setIssue] = useState<McpIssue | null>(null); const [preview, setPreview] = useState<Exclude<ResourceInput, { kind: 'skill' }> | null>(null);
  const form = useRef<HTMLFormElement>(null); const uid = useId(); const write = useResourceMutation(api);
  const previous = base?.definition.kind === 'mcp' ? base.definition : undefined;
  const names = others.filter(item => item.resource_id !== resourceId && item.definition.kind === kind).map(item => item.definition.name);
  const jsonParsed = mode === 'json' ? parseMcpJson(json) : null;
  const liveIssue = mode === 'json' && json.trim() ? jsonParsed?.issue ?? null : null;
  const currentIssue = issue ?? liveIssue;
  const conflict = conflicted || write.error?.code === 'version_conflict';
  useEffect(() => { if (write.error?.code === 'version_conflict') setConflicted(true); }, [write.error]);
  useEffect(() => { if (preview) form.current?.querySelector<HTMLButtonElement>('button[type="submit"]')?.focus(); }, [preview]);
  useEffect(() => { if (issue) form.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus(); }, [issue]);
  function updateMcp(next: McpDraft) { setMcp(next); setIssue(null); setPreview(null); write.clear(); }
  function updatePrompt(change: Partial<typeof prompt>) { setPrompt(value => ({ ...value, ...change })); setIssue(null); setPreview(null); write.clear(); }
  function switchMode(next: 'form' | 'json') {
    if (mode === next) return;
    if (next === 'form') {
      const parsed = parseMcpJson(json); if (!parsed.draft) { setIssue(parsed.issue); return; }
      setMcp(value => mergeMcpDraft(value, parsed.draft!));
    } else {
      const active = projectMcpTransport(mcp);
      if (duplicateRows(active.env) || duplicateRows(active.headers)) { setIssue({ field: duplicateRows(active.env) ? 'env' : 'headers', message: '字段名称重复，请先修改。' }); return; }
      setJson(mcpDraftJson(mcp));
    }
    setMode(next); setIssue(null);
  }
  function inspect() {
    setIssue(null); setLoadNote('');
    if (kind === 'prompt') {
      if (!prompt.name.trim() || prompt.name.trim() !== prompt.name || /[\u0000-\u001f\u007f]/.test(prompt.name)) { setIssue({ field: 'name', message: '请填写提示词名称，不要包含首尾空白或控制字符。' }); return; }
      if (!prompt.body.trim()) { setIssue({ field: 'json', message: '请填写提示词正文。' }); return; }
      if (names.some(name => name.toLocaleLowerCase() === prompt.name.toLocaleLowerCase())) { setIssue({ field: 'name', message: '资源库已有同名提示词，请换一个名称。' }); return; }
      setPreview({ ...prompt }); return;
    }
    let draft = projectMcpTransport(mcp);
    if (mode === 'json') {
      const parsed = parseMcpJson(json); if (!parsed.draft) { setIssue(parsed.issue); return; } draft = parsed.draft;
    }
    const result = mcpInput(draft, previous, names);
    if (!result.input) { setIssue(result.issue); return; }
    setPreview(result.input);
  }
  function save() {
    if (!preview || !connected || write.locked || conflict || latest) return;
    write.execute(resourceId, { command_id: newId('resource-command'), expected_version: base?.version ?? '0', definition: preview }, false, onSaved);
  }
  async function loadLatest() {
    if (loadingLatest) return; setLoadingLatest(true); setLoadNote('');
    try {
      const collection = await api.resources(); const item = collection.items.find(item => item.resource_id === resourceId);
      if (!item) { setLoadNote('资源已被移除，当前编辑仍保留。'); return; }
      if (item.definition.kind === 'skill') { setLoadNote('资源类型已经变化，请从资源库重新打开编辑器。'); return; }
      setLatest({ ...item, definition: item.definition });
    } catch { setLoadNote('最新版本没有载入，请重试。'); }
    finally { setLoadingLatest(false); }
  }
  function acceptLatest(replace: boolean) {
    if (!latest) return;
    setBase(latest);
    if (replace) {
      if (latest.definition.kind === 'prompt') setPrompt(latest.definition);
      else if (latest.definition.kind === 'mcp') { const draft = mcpDraftOf(latest.definition); setMcp(draft); setJson(mcpDraftJson(draft)); }
    }
    setLatest(null); setPreview(null); setIssue(null); setConflicted(false); write.clear(); setLoadNote('已采用最新版本号，请重新核对保存摘要。');
  }
  const name = preview?.name ?? (kind === 'prompt' ? prompt.name : mode === 'json' ? jsonParsed?.draft?.name : mcp.name);
  return <Modal title={initial ? `编辑${kind === 'prompt' ? '提示词' : ' MCP'} · ${initial.definition.name}` : kind === 'prompt' ? '新建提示词' : '添加 MCP'} onClose={onClose} closeDisabled={write.locked} wide className="resource-editor">
    <form ref={form} className="editor-form" onSubmit={event => { event.preventDefault(); if (preview) save(); else inspect(); }} noValidate>
      <div className="modal-body resource-editor-body">
        {!connected && <Notice tone="warning" compact>连接中断，当前编辑仍保留。</Notice>}
        {write.error && <ErrorNotice tone="error" role="alert" title={write.uncertain ? '保存结果尚未确认' : conflict ? '资源已在别处修改' : '未能保存'} summary={write.uncertain ? '请先核对原请求，再决定是否重试。' : conflict ? '编辑内容已保留，请核对最新版本。' : '请检查后重试。'} detail={write.error}/>}
        {write.uncertain && <div className="resource-recovery-actions"><Button onClick={write.reconcile} disabled={!connected || write.busy}>核对原请求</Button><Button onClick={write.retry} disabled={!connected || write.busy}>重试同一请求</Button></div>}
        {conflict && !latest && <Button onClick={() => void loadLatest()} disabled={!connected || loadingLatest} busy={loadingLatest}>载入最新版本</Button>}
        {(write.note || loadNote) && <p role="status" className="resource-feedback">{write.note || loadNote}</p>}
        {latest && <section className="resource-conflict" aria-label="最新资源版本"><h3>最新保存版本 v{latest.version}</h3><p>{latest.definition.name} · {latest.definition.description || '无用途说明'}</p>{latest.definition.kind === 'prompt' ? <pre className="resource-latest-body">{latest.definition.body}</pre> : <p>{latest.definition.command || latest.definition.url}{latest.definition.transport === 'http' && latest.definition.allow_private_network ? ' · 允许内网/私网访问' : ''} · {latest.definition.args.length} 项参数 · 环境变量 {Object.keys(latest.definition.env).join('、') || '无'} · 请求头 {Object.keys(latest.definition.headers).join('、') || '无'}</p>}<div className="resource-recovery-actions"><Button onClick={() => acceptLatest(false)}>保留当前编辑</Button><Button onClick={() => acceptLatest(true)}>改用最新内容</Button></div></section>}
        {preview ? <section className="resource-save-summary" aria-label="保存摘要"><header className="resource-save-summary-head"><h3>{name}</h3>{preview.description && <p>{preview.description}</p>}</header><dl><div><dt>存放范围</dt><dd>本机 PrismLab 私有资源库</dd></div><div><dt>Agent 原生配置</dt><dd>不改写</dd></div>{preview.kind === 'prompt' ? <div><dt>正文</dt><dd className="tabular-nums">{preview.body.length} 字符</dd></div> : <><div><dt>传输方式</dt><dd>{preview.transport === 'stdio' ? '本地程序 · stdio' : 'HTTP'}</dd></div><div><dt>{preview.transport === 'stdio' ? '程序' : '地址'}</dt><dd className="resource-summary-endpoint">{preview.command || preview.url}</dd></div>{preview.transport === 'http' && <div><dt>网络范围</dt><dd>{preview.allow_private_network ? <StatusChip tone="amber">允许内网/私网访问</StatusChip> : <StatusChip tone="neutral">仅公网地址</StatusChip>}</dd></div>}<div><dt>私有字段</dt><dd className="tabular-nums">{preview.args.op === 'keep' ? `保留 ${previous?.args.length ?? 0} 项参数` : `${preview.args.op === 'set' ? preview.args.value.length : 0} 项参数`} · {Object.keys(preview.env).length} 个环境变量 · {Object.keys(preview.headers).length} 个请求头</dd></div><div><dt>可用性与加载</dt><dd>保存后需另行允许调用</dd></div></>}</dl>{preview.kind === 'mcp' && preview.transport === 'http' && preview.allow_private_network && <Notice tone="warning" compact>{PRIVATE_NETWORK_WARNING}</Notice>}</section> : <fieldset className="resource-form-fields" disabled={write.locked || !!latest}>
          {kind === 'prompt' ? <><Field label="提示词名称"><input data-autofocus value={prompt.name} onChange={event => updatePrompt({ name: event.target.value })} maxLength={120} aria-invalid={currentIssue?.field === 'name'}/></Field><Field label="用途说明"><input value={prompt.description} onChange={event => updatePrompt({ description: event.target.value })} maxLength={500}/></Field><Field label="提示词正文"><textarea rows={10} value={prompt.body} onChange={event => updatePrompt({ body: event.target.value })} maxLength={16000} aria-invalid={currentIssue?.field === 'json'}/></Field></> : <>
            <div className="resource-format-tabs" role="tablist" aria-label="MCP 配置格式"><button type="button" role="tab" id={`${uid}-form-tab`} aria-selected={mode === 'form'} aria-controls={`${uid}-form-panel`} onClick={() => switchMode('form')}><FileText size={14} aria-hidden/>表单</button><button type="button" role="tab" id={`${uid}-json-tab`} aria-selected={mode === 'json'} aria-controls={`${uid}-json-panel`} onClick={() => switchMode('json')}><Code2 size={14} aria-hidden/>JSON</button></div>
            {mode === 'json' ? <div role="tabpanel" id={`${uid}-json-panel`} aria-labelledby={`${uid}-json-tab`}><Field label="MCP JSON 配置"><textarea data-autofocus className="resource-json" rows={13} value={json} spellCheck={false} onChange={event => { setJson(event.target.value); setIssue(null); write.clear(); }} aria-invalid={!!currentIssue} aria-describedby={currentIssue ? `${uid}-issue` : undefined}/></Field><p className="field-hint">每次一项；掩码保留原值，删除字段则移除。</p></div> : <div role="tabpanel" id={`${uid}-form-panel`} aria-labelledby={`${uid}-form-tab`}><McpFields value={mcp} onChange={updateMcp} issue={currentIssue} issueId={`${uid}-issue`}/></div>}
          </>}
        </fieldset>}
        {currentIssue && !preview && <p id={`${uid}-issue`} className="resource-field-error" role="alert">{currentIssue.message}</p>}
      </div>
      <ModalFooter context={!preview && kind === 'mcp' ? '私有字段保存后只显示掩码。' : undefined}>
        {preview ? <Button icon={<ArrowLeft size={14}/>} onClick={() => { setPreview(null); write.clear(); }} disabled={write.locked}>返回编辑</Button> : <Button onClick={onClose} disabled={write.locked}>取消</Button>}
        <Button type="submit" variant="primary" disabled={!connected || write.locked || !!latest || !!conflict} busy={write.busy}>{preview ? '确认保存到资源库' : '查看保存摘要'}</Button>
      </ModalFooter>
    </form>
  </Modal>;
}

function McpFields({ value, onChange, issue, issueId }: { value: McpDraft; onChange: (value: McpDraft) => void; issue: McpIssue | null; issueId: string }) {
  const update = (patch: Partial<McpDraft>) => onChange({ ...value, ...patch });
  const feedback = (field: McpIssue['field']) => ({ 'aria-invalid': issue?.field === field, 'aria-describedby': issue?.field === field ? issueId : undefined });
  return <div className="form-fields"><div className="field-columns"><Field label="MCP 名称"><input data-autofocus value={value.name} onChange={event => update({ name: event.target.value })} maxLength={120} {...feedback('name')}/></Field><Field label="传输方式"><select value={value.transport} onChange={event => update({ transport: event.target.value as McpDraft['transport'] })}><option value="stdio">本地程序 · stdio</option><option value="http">HTTP</option></select></Field></div><p className="field-hint">只保存当前传输方式的配置。</p>
    <Field label="用途说明"><input value={value.description} onChange={event => update({ description: event.target.value })} maxLength={500}/></Field>
    {value.transport === 'stdio' ? <><Field label="可执行程序"><input value={value.command} onChange={event => update({ command: event.target.value })} placeholder="例如 node 或程序的绝对路径" autoComplete="off" {...feedback('command')}/></Field><Field label="命令参数" hint="每行一项，修改时需完整替换。"><textarea value={value.arguments} onChange={event => update({ arguments: event.target.value })} rows={3} spellCheck={false} autoComplete="off" {...feedback('args')}/></Field><PrivateFields label="环境变量" rows={value.env} onChange={env => update({ env })} invalid={issue?.field === 'env'} issueId={issueId}/></> : <><Field label="服务地址"><input value={value.url} onChange={event => update({ url: event.target.value })} type="url" placeholder="https://example.com/mcp" autoComplete="off" {...feedback('url')}/></Field><div className="resource-private-network" data-private={value.allowPrivateNetwork ? 'true' : 'false'}><div className="resource-private-network-head"><span className="resource-private-network-title">网络访问范围</span><StatusChip tone={value.allowPrivateNetwork ? 'amber' : 'neutral'}>{value.allowPrivateNetwork ? '允许内网/私网访问' : '仅公网地址'}</StatusChip></div><label className="profile-check"><input type="checkbox" checked={value.allowPrivateNetwork} onChange={event => update({ allowPrivateNetwork: event.target.checked })}/><span>允许访问内网/私网地址</span></label>{value.allowPrivateNetwork && <Notice tone="warning" compact>{PRIVATE_NETWORK_WARNING}</Notice>}</div><PrivateFields label="请求头" rows={value.headers} onChange={headers => update({ headers })} invalid={issue?.field === 'headers'} issueId={issueId}/></>}
  </div>;
}

function PrivateFields({ label, rows, onChange, invalid, issueId }: { label: string; rows: SecretRow[]; onChange: (value: SecretRow[]) => void; invalid: boolean; issueId: string }) {
  return <fieldset className="resource-private-fields"><legend>{label}</legend>{rows.map((row, index) => <div className="resource-secret-row" key={index}><input aria-label={`${label} ${index + 1} 名称`} value={row.name} onChange={event => onChange(rows.map((value, position) => position === index ? { ...value, name: event.target.value } : value))} placeholder="名称" autoComplete="off" aria-invalid={invalid} aria-describedby={invalid ? issueId : undefined}/><input aria-label={`${label} ${index + 1} 值`} type="password" value={row.value} onChange={event => onChange(rows.map((value, position) => position === index ? { ...value, value: event.target.value } : value))} placeholder="私有值" autoComplete="new-password"/><IconButton label={`移除${label} ${index + 1}`} icon={<Trash2 size={16}/>} onClick={() => onChange(rows.filter((_, position) => position !== index))}/>{row.value === MASK && <span className="resource-secret-kept">保留已保存值</span>}</div>)}<Button size="sm" variant="quiet" icon={<Plus size={14}/>} onClick={() => onChange([...rows, { name: '', value: '' }])}>添加{label}</Button></fieldset>;
}
