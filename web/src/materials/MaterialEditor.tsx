import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, BookMarked, Eye, FlaskConical, PencilLine } from 'lucide-react';
import { ApiClient, newId, type ApiError } from '../api';
import { Button, Field, IconButton, Notice } from '../ui';
import CommandNotice from '../chat/CommandNotice';
import { composingKey } from '../chat/ComposerSelectors';
import AssistantText from '../chat/transcript/AssistantText';
import { useCommand, useLatest } from '../chat/useCommand';
import { useLabWork } from '../labActivity';
import type { AgentInstance, WorkerCard } from '../chat/types';
import MaterialSelection from './MaterialSelection';
import { taskName, runName } from '../chat/taskPresentation';
import { useTaskMetadata } from '../chat/useTaskMetadata';
import TaskIdentity from '../chat/TaskIdentity';
import TechnicalDetails from '../chat/TechnicalDetails';
import MaterialPreview from './MaterialPreview';
import { isManagedExperimentLedger } from './ExperimentLedgerTypes';
import { CONVENTION_START, KIND_LABEL, MATERIAL_CATEGORIES, isProjectConvention, materialAuthor, materialWriteIssue, type MaterialWriteField, type MaterialWriteIssue } from './presentation';
import type { MaterialContent, MaterialOrigin, MaterialRef, MaterialView, MaterialWrite } from './types';

export type EditorState = { dirty: boolean; locked: boolean };
type FormValue = { title: string; category: string; tags: string; body: string; changeNote: string; origin: MaterialOrigin | null; inputs: MaterialRef[] };
const EXPERIMENT_START = '## 要验证的问题\n\n\n## 条件与改变的因素\n\n\n## 评估方法与数据\n\n\n## 重复次数与结果\n\n\n## 指标与单位\n\n| 指标 | 数值 | 单位 | 统计口径 |\n| --- | --- | --- | --- |\n\n## 结论与局限\n\n';

export default function MaterialEditor({ api, projectId, kind, initial, defaultOrigin, preset, materials, workers = [], instances = [], connected, onClose, onSaved, onFailure, onStateChange, hasMore = false, loadingMore = false, onLoadMore }: {
  api: ApiClient; projectId: string; kind: MaterialContent['kind']; initial?: MaterialView; defaultOrigin?: MaterialOrigin;
  materials: MaterialView[]; workers?: WorkerCard[]; instances?: AgentInstance[]; connected: boolean;
  preset?: 'project_convention';
  onClose: () => void; onSaved: (value: MaterialView) => void; onFailure: (error: ApiError) => void; onStateChange: (value: EditorState) => void;
  hasMore?: boolean; loadingMore?: boolean; onLoadMore?: () => void;
}) {
  const seed = useRef<FormValue>({
    title: initial?.title ?? '', category: initial?.category ?? (preset === 'project_convention' ? '项目约定' : '其他'), tags: initial?.tags.join('，') ?? '',
    body: initial ? initial.kind === 'markdown' ? initial.content.text ?? '' : initial.kind === 'workspace_file' ? initial.content.source_path ?? '' : initial.content.external_url ?? '' : preset === 'project_convention' ? CONVENTION_START : '',
    changeNote: initial ? '' : '首次登记', origin: initial?.origin ?? defaultOrigin ?? null, inputs: initial?.inputs ?? [],
  });
  const [value, setValue] = useState(seed.current); const [base, setBase] = useState(initial);
  const [latest, setLatest] = useState<MaterialView | null>(null); const [issue, setIssue] = useState<MaterialWriteIssue | null>(null); const [preview, setPreview] = useState(false);
  const command = useCommand(onFailure); const apiRef = useLatest(api); const categoryId = useId(); const conflictHeading = useRef<HTMLHeadingElement>(null);
  const form = useRef<HTMLFormElement>(null); const issueId = useId(); const composing = useRef(false);
  const dirty = JSON.stringify(value) !== JSON.stringify(seed.current); useLabWork('资料与成果编辑', 'draft', dirty);
  useEffect(() => onStateChange({ dirty, locked: command.locked }), [dirty, command.locked, onStateChange]);
  useEffect(() => { if (latest) conflictHeading.current?.focus(); }, [latest]);
  useLayoutEffect(() => {
    if (!issue) return;
    form.current?.querySelector<HTMLElement>(`[data-material-field="${issue.field}"]`)?.focus();
    form.current?.querySelector<HTMLElement>('.material-field-issue')?.scrollIntoView?.({ block: 'nearest' });
  }, [issue]);
  const fieldProps = (name: MaterialWriteField) => ({ 'data-material-field': name, 'aria-invalid': issue?.field === name || undefined, 'aria-describedby': issue?.field === name ? issueId : undefined });
  const errorFor = (name: MaterialWriteField) => issue?.field === name ? <p id={issueId} className="material-field-issue" role="alert">{issue.message}</p> : null;
  function field<K extends keyof FormValue>(name: K, next: FormValue[K]) {
    setValue(current => ({ ...current, [name]: next }));
    setIssue(current => current?.field === name ? null : current);
  }
  const normalized = useMemo<Omit<MaterialWrite, 'command_id'>>(() => ({
    title: value.title.trim(), category: value.category.trim(), tags: [...new Set(value.tags.split(/[,，\n]/).map(tag => tag.trim()).filter(Boolean))],
    content: kind === 'markdown' ? { kind, text: value.body } : kind === 'workspace_file' ? { kind, path: value.body.trim() } : { kind, url: value.body.trim() },
    change_note: value.changeNote.trim(), origin: value.origin, inputs: value.inputs,
  }), [value, kind]);
  function save() {
    if (composing.current || !connected || command.locked || command.conflict || latest || base && isManagedExperimentLedger(base)) return;
    const invalid = materialWriteIssue(normalized); setIssue(invalid);
    if (invalid) { if (invalid.field === 'body') setPreview(false); return; }
    const body = { ...normalized, command_id: newId('material-command') };
    if (base) command.execute(() => apiRef.current.updateMaterial(projectId, base.material_id, { ...body, expected_version: base.version }), onSaved);
    else { const create = { ...body, material_id: newId('material') }; command.execute(() => apiRef.current.createMaterial(projectId, create), onSaved); }
  }
  const selectedTask = workers.find(worker => worker.task_id === value.origin?.task_id);
  const managedBase = !!base && isManagedExperimentLedger(base);
  const metadata = useTaskMetadata(api, projectId, value.origin?.task_id, connected);
  function selectTask(taskId: string) {
    const worker = workers.find(item => item.task_id === taskId);
    field('origin', worker ? { task_id: worker.task_id, run_id: null, revision: worker.current_revision } : taskId ? value.origin : null);
  }
  return <form ref={form} className="material-editor" noValidate onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={event => { composingKey(event, composing.current); }} onSubmit={event => { event.preventDefault(); save(); }}>
    <header className="material-pane-header"><IconButton label="返回资料" icon={<ArrowLeft size={16}/>} onClick={onClose} disabled={command.locked}/><h3>{base ? '编辑资料' : kind === 'workspace_file' ? '登记工作区文件' : kind === 'external_link' ? '添加外部资料' : '新建过程记录'}</h3>{base && <span className="material-version-label">基于 v{base.version} 保存新版本</span>}</header>
    <div className="material-editor-body">
      {managedBase && <Notice compact tone="info">实验台账通过追加／更正提案更新。返回台账后提出修改，采纳时生成新版本。</Notice>}
      <fieldset className="form-fields" disabled={command.locked || managedBase}>
        <div className="material-editor-field"><Field label="标题"><input {...fieldProps('title')} data-autofocus value={value.title} onChange={event => field('title', event.target.value)} placeholder={kind === 'workspace_file' ? '例如：首轮对照实验结果' : '例如：研究问题与验证计划'}/></Field>{errorFor('title')}</div>
        <div className="field-columns">
          <div className="material-editor-field"><Field label="类别"><input {...fieldProps('category')} value={value.category} list={categoryId} onChange={event => field('category', event.target.value)}/><datalist id={categoryId}>{MATERIAL_CATEGORIES.map(category => <option key={category} value={category}/>)}</datalist></Field>{errorFor('category')}</div>
          <div className="material-editor-field"><Field label="标签"><input {...fieldProps('tags')} value={value.tags} onChange={event => field('tags', event.target.value)} placeholder="用逗号分隔，例如：检索，基线"/></Field>{errorFor('tags')}</div>
        </div>
        {!base && kind === 'markdown' && !value.body.trim() && <div className="material-record-starts"><Button size="sm" variant="quiet" className="material-experiment-start" icon={<FlaskConical size={14}/>} onClick={() => { field('category', '实验记录'); field('body', EXPERIMENT_START); }}>使用实验记录起点</Button><Button size="sm" variant="quiet" icon={<BookMarked size={14}/>} onClick={() => { field('category', '项目约定'); field('body', CONVENTION_START); }}>使用项目约定起点</Button></div>}
        {isProjectConvention(value.category) && <Notice compact tone="info">保存为约定提案；采用确切版本后，本对话后续获准输入才会沿用。可采用的约定使用 Markdown 正文，每份最多 16 KiB。</Notice>}
        {kind === 'markdown' ? <section className="material-writing material-editor-field"><div className="material-writing-toolbar"><span>Markdown</span><Button size="sm" variant="quiet" icon={preview ? <PencilLine size={14}/> : <Eye size={14}/>} onClick={() => setPreview(!preview)}>{preview ? '继续编辑' : '预览正文'}</Button></div>{preview ? <div className="material-writing-preview"><AssistantText text={value.body || '还没有正文。'}/></div> : <Field label="记录正文"><textarea {...fieldProps('body')} rows={15} value={value.body} onChange={event => field('body', event.target.value)} placeholder="记录当前问题、计划、证据或决定；按这个项目需要的方式组织。"/></Field>}{errorFor('body')}</section>
          : kind === 'workspace_file' ? <div className="material-editor-field"><Field label="文件相对路径" hint="保存当前文件内容的独立版本，原文件不移动。"><input {...fieldProps('body')} value={value.body} onChange={event => field('body', event.target.value)} placeholder="results/metrics.csv" spellCheck={false}/></Field>{errorFor('body')}</div>
            : <div className="material-editor-field"><Field label="来源链接"><input {...fieldProps('body')} type="url" value={value.body} onChange={event => field('body', event.target.value)} placeholder="https://…"/></Field>{errorFor('body')}</div>}
        <div className="material-editor-field"><Field label="变更说明"><textarea {...fieldProps('changeNote')} rows={2} value={value.changeNote} onChange={event => field('changeNote', event.target.value)} placeholder="例如：补充消融实验，修正上一版数据范围"/></Field>{errorFor('changeNote')}</div>
        <details className="material-editor-relations"><summary>任务归属与使用的资料{value.origin || value.inputs.length ? ` · ${value.origin ? '已关联任务' : ''}${value.origin && value.inputs.length ? ' / ' : ''}${value.inputs.length ? `${value.inputs.length} 份输入` : ''}` : ''}</summary><div className="form-fields">
          <Field label="关联任务"><select value={value.origin?.task_id ?? ''} onChange={event => selectTask(event.target.value)}><option value="">项目资料，不关联任务</option>{value.origin && !workers.some(item => item.task_id === value.origin?.task_id) && <option value={value.origin.task_id}>{taskName(metadata.task)}</option>}{workers.map(worker => <option key={worker.task_id} value={worker.task_id}>{taskName(worker)} · {worker.label || '助手名称未记录'} · 要求 r{worker.current_revision}</option>)}</select></Field>
          {value.origin && <><Field label="所属运行"><select value={value.origin.run_id ?? ''} onChange={event => field('origin', { ...value.origin!, run_id: event.target.value || null, revision: event.target.value === selectedTask?.run_id ? selectedTask.revision : !event.target.value && selectedTask ? selectedTask.current_revision : value.origin!.revision })}><option value="">只关联任务要求</option>{value.origin.run_id && value.origin.run_id !== selectedTask?.run_id && <option value={value.origin.run_id}>{runName(metadata.task?.runs ?? [], value.origin.run_id, instances, value.origin.revision)}</option>}{selectedTask?.run_id && <option value={selectedTask.run_id}>{runName(metadata.task?.runs ?? [], selectedTask.run_id, instances, selectedTask.revision)}</option>}</select></Field><p className="material-origin-summary">任务要求 r{value.origin.revision}</p>{metadata.error && <p className="choice-help">运行名称暂未载入。<Button size="sm" variant="quiet" onClick={metadata.retry} disabled={!connected}>重试读取名称</Button></p>}<TechnicalDetails values={{ '任务 ID': value.origin.task_id, '运行 ID': value.origin.run_id }}/></>}
          <h4>使用了哪些资料版本</h4><MaterialSelection api={api} projectId={projectId} items={materials} selected={value.inputs} onChange={inputs => field('inputs', inputs)} connected={connected} disabled={command.locked} onFailure={onFailure} hasMore={hasMore} loadingMore={loadingMore} onLoadMore={onLoadMore}/>
        </div></details>
      </fieldset>
      <CommandNotice command={command} connected={connected} onReview={base ? async () => setLatest(await apiRef.current.material(projectId, base.material_id)) : undefined}/>
      {latest && <section className="material-conflict"><h3 ref={conflictHeading} tabIndex={-1}>最新版本 v{latest.version} · {latest.title}</h3><p>{latest.category} · {KIND_LABEL[latest.kind]} · {materialAuthor(latest, instances)}</p><p>{latest.change_note}</p>{latest.tags.length > 0 && <p>标签：{latest.tags.join('、')}</p>}{latest.origin && <TaskIdentity api={api} projectId={projectId} taskId={latest.origin.task_id} runId={latest.origin.run_id} revision={latest.origin.revision} instances={instances} connected={connected}/>}{latest.inputs.length > 0 && <><p>使用资料：{latest.inputs.length} 份版本记录</p><details><summary>使用资料标识</summary><ul>{latest.inputs.map(ref => <li key={`${ref.material_id}:${ref.version}`}><code>{ref.material_id}</code> · v{ref.version}</li>)}</ul></details></>}<MaterialPreview api={api} projectId={projectId} material={latest} connected={connected} onFailure={onFailure}/><Button onClick={() => { setBase(latest); setLatest(null); command.clear(); }}>保留当前编辑</Button></section>}
      {!connected && <Notice tone="warning" role="status">连接中断，填写内容已保留；重新连接后可以继续保存。</Notice>}
    </div>
    <footer className="modal-footer"><Button onClick={onClose} disabled={command.locked}>取消编辑</Button><Button type="submit" variant="primary" busy={command.busy} disabled={!connected || command.locked || command.conflict || !!latest || managedBase}>{base ? '保存新版本' : kind === 'workspace_file' ? '登记文件' : kind === 'external_link' ? '保存链接' : '保存记录'}</Button></footer>
  </form>;
}
