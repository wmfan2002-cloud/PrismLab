import { useId, useState } from 'react';
import { ApiClient, asApiError, newId } from '../api';
import { Button, Field, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { useResourceMutation } from './useResourceMutation';
import SkillEvidence from './SkillEvidence';
import RemoteSkillImportDialog from './RemoteSkillImportDialog';
import type { ResourceReceipt, ResourceView, SkillBundle, SkillReview } from './types';

// Sentences written here are shown as they are; any other text in `error` is a raw failure and goes to 详情.
const FILE_LIMIT = '请选择 1–64 个文本文件，总大小不超过 512 KiB。';
const FILE_KIND = '技能包仅支持有界文本文件；入口 SKILL.md 最大 64 KiB，其他单文件最大 128 KiB。';
const NEEDS_ENTRY = '技能包根目录必须包含 SKILL.md。';
const DUPLICATE_PATH = '技能包不能包含重复路径。';
const READ_FAILED = '无法读取所选文件。';
const REMOVED = '资源已被移除，当前文件选择仍保留。';
const KIND_CHANGED = '资源类型已经变化，请从资源库重新打开。';
const LOCAL_ERRORS = new Set([FILE_LIMIT, FILE_KIND, NEEDS_ENTRY, DUPLICATE_PATH, READ_FAILED, REMOVED, KIND_CHANGED]);

export async function readSkillFiles(files: File[]): Promise<SkillBundle> {
  if (!files.length || files.length > 64 || files.reduce((total, file) => total + file.size, 0) > 512 * 1024) throw new Error(FILE_LIMIT);
  const bundle = { files: await Promise.all(files.map(async file => {
    const path = file.webkitRelativePath ? file.webkitRelativePath.split('/').slice(1).join('/') : file.name;
    if (!/\.(md|txt|json|ya?ml|toml|csv)$/i.test(path) || file.size > (path === 'SKILL.md' ? 64 : 128) * 1024) throw new Error(FILE_KIND);
    return { path, text: new TextDecoder('utf-8', { fatal: true }).decode(await file.arrayBuffer()) };
  })) };
  if (!bundle.files.some(file => file.path === 'SKILL.md')) throw new Error(NEEDS_ENTRY);
  if (new Set(bundle.files.map(file => file.path.toLowerCase())).size !== bundle.files.length) throw new Error(DUPLICATE_PATH);
  return bundle;
}

export default function SkillImportDialog({ api, connected, initial, onClose, onSaved }: { api: ApiClient; connected: boolean; initial?: ResourceView; onClose: () => void; onSaved: (receipt: ResourceReceipt) => void }) {
  const [name, setName] = useState(initial?.definition.name ?? ''); const [description, setDescription] = useState(initial?.definition.description ?? '');
  const [source, setSource] = useState<'local' | 'remote'>('local'); const [review, setReview] = useState<SkillReview | null>(null);
  const [bundle, setBundle] = useState<SkillBundle | null>(null); const [error, setError] = useState(''); const [reading, setReading] = useState(false);
  const [base, setBase] = useState(initial); const [latest, setLatest] = useState<ResourceView | null>(null);
  const [resourceId] = useState(() => initial?.resource_id ?? newId('skill'));
  const id = useId();
  const mutation = useResourceMutation(api);
  const conflict = mutation.error?.code === 'version_conflict';
  async function choose(files: FileList | null) { setError(''); setBundle(null); setReview(null); if (!files) return; setReading(true); try { const value = await readSkillFiles([...files]); setBundle(value); if (connected) setReview(await api.resourceExtensions().reviewSkill(value)); } catch (error) { setError(error instanceof Error ? error.message : READ_FAILED); } finally { setReading(false); } }
  async function inspect() { if (!bundle || !connected || reading || mutation.locked) return; setReading(true); setError(''); try { setReview(await api.resourceExtensions().reviewSkill(bundle)); } catch (error) { setError(asApiError(error).message); } finally { setReading(false); } }
  function save() { if (!bundle || !review || !name.trim() || !connected || reading || mutation.locked || conflict || latest) return; mutation.execute(resourceId, { command_id: newId('resource-command'), expected_version: base?.version ?? '0', definition: { kind: 'skill', name: name.trim(), description: description.trim(), bundle } }, false, onSaved); }
  async function loadLatest() { setReading(true); setError(''); try { const item = (await api.resources()).items.find(item => item.resource_id === resourceId); if (!item) setError(REMOVED); else if (item.definition.kind !== 'skill') setError(KIND_CHANGED); else setLatest(item); } catch (error) { setError(asApiError(error).message); } finally { setReading(false); } }
  if (!initial && source === 'remote') return <RemoteSkillImportDialog api={api} connected={connected} onClose={onClose} onLocal={() => setSource('local')} onSaved={onSaved}/>;
  return <Modal title={initial ? '更新 Skill 文本包' : '导入 Skill 文本包'} onClose={onClose} closeDisabled={mutation.locked || reading} wide className="resource-editor skill-import-dialog"><form className="editor-form" onSubmit={event => { event.preventDefault(); save(); }}><div className="modal-body resource-editor-body">
    {!initial && <nav className="resource-origin-tabs" aria-label="Skill导入来源"><button type="button" aria-pressed={true}>本机文本包</button><button type="button" aria-pressed={false} disabled={mutation.locked || reading} onClick={() => setSource('remote')}>公开仓库</button></nav>}
    <fieldset className="resource-form-fields" disabled={mutation.locked || reading || !!latest}>
      <Field label="技能名称"><input data-autofocus value={name} maxLength={200} onChange={event => setName(event.target.value)}/></Field>
      <Field label="用途说明"><textarea rows={2} value={description} onChange={event => setDescription(event.target.value)}/></Field>
      <section className="skill-import-package" aria-labelledby={`${id}-package`}>
        <div className="skill-import-heading"><h3 id={`${id}-package`}>选择文本包</h3></div>
        <div className="field-columns">
          <Field label="选择技能目录"><input className="skill-import-file" type="file" multiple {...{ webkitdirectory: '' }} aria-describedby={`${id}-limits`} onChange={event => void choose(event.target.files)}/></Field>
          <Field label="或选择根目录文本文件"><input className="skill-import-file" type="file" multiple accept=".md,.txt,.json,.yaml,.yml,.toml,.csv" aria-describedby={`${id}-limits`} onChange={event => void choose(event.target.files)}/></Field>
        </div>
        <p id={`${id}-limits`} className="skill-import-note">包含 SKILL.md 的文本包，最多 64 个文件，共 512 KiB。</p>
      </section>
    </fieldset>
    {bundle && <><SkillEvidence files={bundle.files} findings={review?.findings ?? []} sourceKey={`${resourceId}/${bundle.files.map(file => file.path).join('/')}`}/>{!review && !reading && <Button onClick={() => void inspect()} disabled={!connected || mutation.locked}>核对静态证据</Button>}{!initial && review?.held_on_import && <Notice tone="warning" compact>含高风险命中，保存后需核对并启用才会向 Agent 提供。</Notice>}</>}
    {(error || mutation.error) && <ErrorNotice tone="error" role="alert" summary={error ? LOCAL_ERRORS.has(error) ? error : '技能包没有读取成功，请重试。' : conflict ? '资源已在别处修改，请载入最新版本核对。' : mutation.uncertain ? '保存结果未确认，请核对原请求。' : '保存失败，请重试。'} detail={error || mutation.error}/>}{mutation.note && <p role="status">{mutation.note}</p>}{mutation.uncertain && <div className="resource-recovery-actions"><Button type="button" onClick={mutation.reconcile} disabled={!connected || mutation.busy}>核对原请求</Button><Button type="button" onClick={mutation.retry} disabled={!connected || mutation.busy}>重试同一请求</Button></div>}
    {conflict && !latest && <Button type="button" onClick={() => void loadLatest()} disabled={!connected || reading}>载入最新版本</Button>}
    {latest && <section className="resource-conflict" aria-label="最新资源版本"><h3>最新保存版本 v{latest.version}</h3><p>{latest.definition.name} · {latest.definition.description}</p>{latest.definition.kind === 'skill' && <ul className="skill-import-files">{latest.definition.files.map(file => <li key={file.path}><span>{file.path}</span><span>{file.byte_length} 字节</span></li>)}</ul>}<Button type="button" onClick={() => { setBase(latest); setLatest(null); mutation.clear(); }}>保留当前选择</Button></section>}
  </div><ModalFooter><Button type="button" disabled={mutation.locked || reading} onClick={onClose}>返回</Button><Button type="submit" variant="primary" busy={mutation.busy} disabled={!connected || !bundle || !review || !name.trim() || mutation.locked || reading || conflict || !!latest}>{!initial && review?.held_on_import ? '保存 · 等待核对启用' : '保存 Skill 包'}</Button></ModalFooter></form></Modal>;
}
