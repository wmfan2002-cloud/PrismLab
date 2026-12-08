import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from 'react';
import { ArrowRight, ChevronDown, Clock, FolderOpen, FolderPlus, Pin, PinOff, Plus, Search, X } from 'lucide-react';
import { useLabWork } from '../labActivity';
import { Button, Field, IconButton, Notice, Prism, TextButton } from '../ui';
import { displayPath } from './labels';
import { shortenPath, splitPathTail } from './paths';
import { projectHue, projectMonogram, readPinnedProjectIds, readRecentProjectIds, togglePinnedProjectId } from './projectMonogram';
import type { ProjectCreateResult, ProjectDirectoryInput } from './types';
import { useDirectoryPicker, type DirectoryPickerApi } from './useDirectoryPicker';
import type { ApiClient, ApiError } from '../api';
import ProjectDirectoryActions from '../projects/ProjectDirectoryActions';
import type { ProjectRelocationState } from '../projects/types';
import { formatShortcut } from '../search/commands';
import { currentPlatform } from '../settings/labels';

export type ProjectEntryItem = { id: string; name: string; directory: string; statusLabel?: string; closed?: boolean; pinned?: boolean; recent?: boolean };
/** Asked for from elsewhere (the sidebar project menu): show the manual path form or the new-project form. Each object is one request. */
export type ProjectEntryRequest = { mode: 'open' | 'create' };

type StatusTone = 'live' | 'warning' | 'open' | 'neutral';

function projectStatusTone(statusLabel?: string): StatusTone {
  if (!statusLabel?.trim()) return 'neutral';
  if (statusLabel === '有执行中的工作') return 'live';
  if (statusLabel === '待核对') return 'warning';
  if (statusLabel === '已打开') return 'open';
  return 'neutral';
}

/**
 * Open a folder directly, then return to registered projects. Manual paths and explicit creation remain available;
 * selecting a parent only fills the form and never creates a directory or sends Agent input.
 */
export default function ProjectEntry({ projects, onOpen, onTogglePin, onRegister, onCreate, creation, onReconcile, onOpenCreated, onDismissCreated, busy = false, locked = false, error, onRetry, directoryPicker, onPickerFailure, onPickerStateChange, request, relocationApi, onRelocate }: {
  projects: ProjectEntryItem[]; onOpen: (id: string) => void; onTogglePin?: (id: string) => void; onRegister: (directory: string) => void;
  onCreate?: (input: ProjectDirectoryInput) => void; creation?: ProjectCreateResult | null; onReconcile?: () => void; onOpenCreated?: () => void; onDismissCreated?: () => void;
  busy?: boolean; locked?: boolean; error?: string; onRetry?: () => void;
  directoryPicker?: DirectoryPickerApi; onPickerFailure?: (error: ApiError) => void; onPickerStateChange?: (pending: boolean) => void;
  request?: ProjectEntryRequest | null;
  relocationApi?: ApiClient; onRelocate?: (projectId: string, state: ProjectRelocationState) => void;
}) {
  const [action, setAction] = useState<'open' | 'create'>('open');
  const [search, setSearch] = useState('');
  const [directory, setDirectory] = useState(''); const [parent, setParent] = useState(''); const [directoryName, setDirectoryName] = useState(''); const [confirmed, setConfirmed] = useState(false); const [validation, setValidation] = useState('');
  const [manual, setManual] = useState(false);
  const [localPinnedIds, setLocalPinnedIds] = useState<string[]>(() => readPinnedProjectIds());
  const pathInput = useRef<HTMLInputElement>(null);
  const picker = useDirectoryPicker(directoryPicker, !busy && !locked, (path, pickedIntent) => {
    setValidation('');
    if (pickedIntent === 'open') { setDirectory(path); onRegister(path); }
    else setParent(path);
  }, onPickerFailure);
  useEffect(() => { onPickerStateChange?.(picker.pending); return () => onPickerStateChange?.(false); }, [picker.pending, onPickerStateChange]);
  // Drafts already typed stay; the request only chooses the form and moves focus to its path.
  useEffect(() => {
    if (!request) return;
    setAction(request.mode === 'create' && onCreate ? 'create' : 'open'); setManual(true); setValidation('');
    const frame = window.requestAnimationFrame(() => pathInput.current?.focus()); return () => window.cancelAnimationFrame(frame);
  }, [request, onCreate]);
  const intent = onCreate ? action : 'open'; const creating = intent === 'create'; const formLocked = locked || picker.pending || (creating && !!creation);
  const showForm = creating || manual || !directoryPicker || picker.supported === false || (!!picker.error && !picker.pending);
  const valid = creating ? !!parent.trim() && !!directoryName.trim() : !!directory.trim();
  useLabWork('尚未打开的工作区', 'draft', !!(directory.trim() || parent.trim() || directoryName.trim()));
  const id = useId();
  const showSearch = projects.length > 1;
  const query = showSearch ? search.trim().toLocaleLowerCase() : '';
  const localPinnedSet = useMemo(() => new Set(localPinnedIds), [localPinnedIds]);
  const recentRank = useMemo(() => new Map(readRecentProjectIds().map((projectId, index) => [projectId, index])), [projects]);
  const visibleProjects = useMemo(
    () => (query ? projects.filter(project => `${project.name}\n${project.directory}`.toLocaleLowerCase().includes(query)) : projects),
    [projects, query],
  );
  const { pinnedProjects, recentProjects } = useMemo(() => {
    const pinned: ProjectEntryItem[] = [];
    const recent: ProjectEntryItem[] = [];
    for (const project of visibleProjects) {
      if (project.pinned ?? localPinnedSet.has(project.id)) pinned.push(project);
      else recent.push(project);
    }
    recent.sort((left, right) => {
      const leftRank = recentRank.get(left.id) ?? Number.MAX_SAFE_INTEGER;
      const rightRank = recentRank.get(right.id) ?? Number.MAX_SAFE_INTEGER;
      return leftRank - rightRank;
    });
    return { pinnedProjects: pinned, recentProjects: recent };
  }, [visibleProjects, localPinnedSet, recentRank]);

  function handleTogglePin(projectId: string) {
    if (onTogglePin) onTogglePin(projectId);
    else setLocalPinnedIds(togglePinnedProjectId(projectId));
  }

  function register(event: FormEvent) {
    event.preventDefault(); if (!valid || busy || formLocked) return;
    if ((creating ? parent + directoryName : directory).includes('\0')) { setValidation('目录路径不能包含空字符，请重新检查。'); return; }
    if (creating && (/[/\\]/.test(directoryName) || ['.', '..'].includes(directoryName.trim()))) { setValidation('新目录名称只能是一层名称，不能包含路径分隔符或使用 .、..。'); return; }
    setValidation(''); if (creating) onCreate?.({ parent: parent.trim(), directory_name: directoryName.trim(), name: directoryName.trim() }); else onRegister(directory.trim());
  }

  function focusPathForm(mode: 'open' | 'create') {
    setAction(mode === 'create' && onCreate ? 'create' : 'open');
    setManual(true);
    setValidation('');
    window.requestAnimationFrame(() => pathInput.current?.focus());
  }

  const chooseEnabled = picker.supported === true && !busy && !formLocked;
  const quickSwitchShortcut = formatShortcut('search', 'compact');
  const isWindows = currentPlatform() === 'windows';

  function renderProjectCard(project: ProjectEntryItem) {
    const pinned = project.pinned ?? localPinnedSet.has(project.id);
    const hue = projectHue(project.id || project.directory);
    const monogram = projectMonogram(project.name);
    const statusTone = projectStatusTone(project.statusLabel);
    const hasTools = Boolean(onTogglePin || (project.closed && relocationApi && onRelocate));

    return (
      <div key={project.id} className="project-home-row project-card" data-pinned={pinned ? 'true' : undefined} data-status-tone={statusTone}>
        <button type="button" className="project-home-item project-card-main" onClick={() => onOpen(project.id)} disabled={busy || locked || picker.pending} title={project.directory}>
          <span className="project-monogram" data-project-hue={hue} aria-hidden="true">{monogram}</span>
          <span className="project-home-name">
            <span className="project-card-title-row">
              <strong>{project.name}</strong>
              {project.statusLabel?.trim() && (
                <span className="project-card-status" data-status-tone={statusTone}>
                  {(statusTone === 'live' || statusTone === 'warning') && <i className="project-card-status-dot" aria-hidden="true"/>}
                  {project.statusLabel}
                </span>
              )}
            </span>
            <PathText path={project.directory}/>
          </span>
          <ArrowRight className="project-home-arrow" size={14} strokeWidth={1.75} aria-hidden="true"/>
        </button>
        {hasTools && (
          <div className="project-home-row-tools" onClick={event => event.stopPropagation()}>
            {onTogglePin && (
              <button
                type="button"
                className="project-home-pin"
                aria-pressed={pinned}
                aria-label={pinned ? `取消置顶 ${project.name}` : `置顶 ${project.name}`}
                title={pinned ? '取消置顶' : '置顶项目'}
                disabled={locked || picker.pending}
                onClick={event => {
                  event.stopPropagation();
                  handleTogglePin(project.id);
                }}
              >
                {pinned ? <PinOff size={14} strokeWidth={1.75} aria-hidden="true"/> : <Pin size={14} strokeWidth={1.75} aria-hidden="true"/>}
              </button>
            )}
            {project.closed && relocationApi && onRelocate && (
              <ProjectDirectoryActions
                api={relocationApi}
                projectId={project.id}
                projectName={project.name}
                connected={!busy}
                disabled={locked || picker.pending}
                onFailure={onPickerFailure}
                onRelocate={state => onRelocate(project.id, state)}
              />
            )}
          </div>
        )}
      </div>
    );
  }

  return (
    <section className="project-entry project-home" aria-label="选择项目">
      <header className="project-home-header">
        <div className="project-hero-top">
          <div className="project-hero-identity">
            <span className="project-hero-mark" aria-hidden="true"><Prism/></span>
            <div className="project-hero-copy">
              <div className="project-hero-title-row">
                <h1>项目</h1>
                <span className="project-hero-count tabular-nums">{projects.length} 个项目</span>
              </div>
              <p className="project-hero-subtitle">从一个本地目录开始，或回到最近协作的工作区。</p>
            </div>
          </div>
          <span className="project-hero-shortcut" aria-hidden="true">
            <kbd>{quickSwitchShortcut}</kbd>
            <span>快速切换</span>
          </span>
        </div>
        {directoryPicker && picker.supported !== false && (
          <div className="project-home-start">
            <Button variant="primary" icon={<FolderOpen size={16} strokeWidth={1.75} aria-hidden/>} busy={picker.pending || picker.supported === null} disabled={!chooseEnabled} onClick={() => picker.choose('open')}>打开文件夹</Button>
            {onCreate && <Button variant="secondary" icon={<Plus size={16} strokeWidth={1.75} aria-hidden/>} disabled={busy || formLocked} onClick={() => { setAction('create'); setManual(true); setValidation(''); }}>新建项目</Button>}
            <TextButton className="project-hero-manual" onClick={() => { setManual(value => !value); setAction('open'); }} disabled={busy || formLocked} aria-expanded={manual && !creating}>输入路径<ChevronDown size={14} strokeWidth={1.75} aria-hidden/></TextButton>
          </div>
        )}
        {picker.pending && (
          <p className="project-home-picker-state" role="status">
            {picker.error || '请在系统窗口中选择文件夹。'}
            {picker.error && <TextButton onClick={picker.retry} disabled={busy || picker.checking}>重试目录选择</TextButton>}
          </p>
        )}
      </header>

      {creation && (
        <section className="project-creation-result panel sunken" aria-label="新建目录处理状态">
          <h2>{creation.status === 'needs_confirmation' ? '目录已存在，创建结果待核对' : '目录已登记，正在等待进入项目'}</h2>
          <p className="creation-workspace">{displayPath(creation.workspace)}</p>
          {creation.status === 'needs_confirmation' ? (
            <>
              <p>服务未能确认上一次目录创建的完整结果。请检查这个目录；确认采用后将完成原项目登记，不会删除目录或另建项目身份。</p>
              <label className="profile-check"><input type="checkbox" checked={confirmed} onChange={event => setConfirmed(event.target.checked)} disabled={busy || locked}/><span>我已核对该目录，同意将它用于这个项目</span></label>
              <Button variant="primary" disabled={busy || locked || !confirmed} onClick={() => onReconcile?.()}>确认采用此目录</Button>
            </>
          ) : (
            <>
              <p>创建和登记已成功。进入失败时只重试打开这个项目，不重复创建目录。</p>
              <div className="button-row">
                <Button variant="primary" disabled={busy || locked} onClick={onOpenCreated}>进入已创建项目</Button>
                <Button disabled={busy || locked} onClick={onDismissCreated}>稍后进入</Button>
              </div>
            </>
          )}
        </section>
      )}

      {showForm && (
        <form className="project-home-connect" onSubmit={register} aria-labelledby={`${id}-connect`}>
          <div className="project-home-connect-heading">
            <h2 id={`${id}-connect`}>{creating ? '新建项目' : '通过路径打开'}</h2>
            {picker.supported === true && <TextButton onClick={() => { setManual(false); setAction('open'); }} disabled={formLocked || busy}>收起</TextButton>}
          </div>
          {onCreate && picker.supported !== true && (
            <fieldset className="project-home-intents segmented" disabled={busy || formLocked}>
              <legend className="sr-only">目录操作</legend>
              {([{ id: 'open', label: '打开已有目录' }, { id: 'create', label: '新建目录' }] as const).map(({ id: value, label }) => (
                <label key={value} className={intent === value ? 'selected' : ''}>
                  <input type="radio" name={`${id}-action`} aria-label={label} checked={intent === value} onChange={() => { setAction(value); setValidation(''); }}/>
                  <span>{label}</span>
                </label>
              ))}
            </fieldset>
          )}
          <label className="project-home-path-label" htmlFor={id}>{creating ? '父目录路径' : '已有目录路径'}</label>
          <div className="project-home-path">
            <input ref={pathInput} id={id} value={creating ? parent : directory} onChange={event => { if (creating) setParent(event.target.value); else setDirectory(event.target.value); setValidation(''); }} disabled={formLocked} aria-invalid={!!validation} autoComplete="off" spellCheck={false} placeholder={creating ? (isWindows ? '例如 D:/projects' : '例如 ~/projects') : (isWindows ? '例如 D:/projects/my-research' : '例如 ~/projects/my-research')} required/>
            {picker.supported === true && <IconButton label={creating ? '选择父目录' : '选择已有目录'} icon={<FolderOpen size={16} strokeWidth={1.75}/>} disabled={!chooseEnabled} onClick={() => picker.choose(creating ? 'parent' : 'open')}/>}
            {!creating && <Button type="submit" variant="primary" busy={busy && !locked} disabled={busy || formLocked || !valid}>打开项目<ArrowRight size={16} strokeWidth={1.75}/></Button>}
          </div>
          {creating && (
            <>
              <Field label="新目录名称" className="directory-leaf">
                <input value={directoryName} onChange={event => { setDirectoryName(event.target.value); setValidation(''); }} disabled={formLocked} placeholder="例如 my-research" autoComplete="off" required/>
              </Field>
              <div className="project-home-create-footer">
                <span>在所选父目录中新建文件夹。</span>
                <Button type="submit" variant="primary" busy={busy && !locked} icon={<FolderPlus size={16} strokeWidth={1.75}/>} disabled={busy || formLocked || !valid}>创建并进入项目</Button>
              </div>
            </>
          )}
          {validation && <Notice tone="error" role="alert">{validation}</Notice>}
        </form>
      )}

      {picker.error && !picker.pending && <Notice tone="warning" role="status">{picker.error}<TextButton onClick={picker.retry} disabled={busy || picker.checking}>重新检查</TextButton></Notice>}
      {error && <Notice tone="error" role="alert"><span>{error}</span>{onRetry && <> <TextButton onClick={onRetry} disabled={busy}>重试原请求</TextButton></>}</Notice>}

      <section className="project-home-projects" aria-label="项目列表">
        {showSearch && (
          <div className="project-home-toolbar">
            <div className="project-home-search">
              <Search size={14} strokeWidth={1.75} aria-hidden="true"/>
              <input aria-label="搜索项目" value={search} onChange={event => setSearch(event.target.value)} placeholder="搜索项目名称或路径…" autoComplete="off" spellCheck={false}/>
              {search && <IconButton size="xs" label="清空项目搜索" icon={<X size={14} strokeWidth={1.75}/>} onClick={() => setSearch('')}/>}
            </div>
            {query && visibleProjects.length > 0 && <span className="project-home-match-count tabular-nums">匹配 {visibleProjects.length} / {projects.length}</span>}
          </div>
        )}

        {projects.length === 0 ? (
          <div className="project-home-empty">
            <div className="project-home-empty-head">
              <span className="project-home-empty-icon" aria-hidden="true"><Prism/></span>
              <div>
                <h2>开始你的第一个本地工作区</h2>
                <p className="project-home-empty-lead">选定本地目录 → 组合多个 coding agents → 在同一工作区协作推进</p>
              </div>
            </div>
            <ol className="project-onboarding-steps">
              <li>
                <span className="project-step-index tabular-nums" aria-hidden="true">01</span>
                <div>
                  <strong>选定本地目录</strong>
                  <p>直接打开已有项目或新建目录，代码与材料始终留在原位置。</p>
                </div>
              </li>
              <li>
                <span className="project-step-index tabular-nums" aria-hidden="true">02</span>
                <div>
                  <strong>组合多个 coding agents</strong>
                  <p>按任务组合本机 Agent 与模型，各自独立执行。</p>
                </div>
              </li>
              <li>
                <span className="project-step-index tabular-nums" aria-hidden="true">03</span>
                <div>
                  <strong>在同一工作区协作推进</strong>
                  <p>任务分派、产物版本与结果回流统一追踪，无需手动搬运消息。</p>
                </div>
              </li>
            </ol>
            <div className="project-home-empty-actions">
              {directoryPicker && picker.supported !== false ? (
                <>
                  <Button variant="primary" icon={<FolderOpen size={16} strokeWidth={1.75} aria-hidden/>} busy={picker.pending || picker.supported === null} disabled={!chooseEnabled} onClick={() => picker.choose('open')}>选择工作区</Button>
                  {onCreate && <Button variant="secondary" icon={<FolderPlus size={16} strokeWidth={1.75} aria-hidden/>} disabled={busy || formLocked} onClick={() => focusPathForm('create')}>新建空白项目</Button>}
                </>
              ) : (
                <Button variant="primary" icon={<FolderOpen size={16} strokeWidth={1.75} aria-hidden/>} disabled={busy || formLocked} onClick={() => focusPathForm('open')}>输入目录路径</Button>
              )}
            </div>
          </div>
        ) : visibleProjects.length === 0 ? (
          <div className="project-home-empty-search" role="status">
            <p>没有匹配的项目，请调整名称或路径。</p>
            {search && <TextButton onClick={() => setSearch('')}>清空搜索</TextButton>}
          </div>
        ) : (
          <div className="project-home-groups">
            {pinnedProjects.length > 0 && (
              <section className="project-home-group" aria-labelledby={`${id}-pinned`}>
                <div className="project-section-head">
                  <Pin size={12} strokeWidth={1.75} aria-hidden="true"/>
                  <h2 id={`${id}-pinned`}>置顶项目</h2>
                  <span className="project-section-count tabular-nums">{pinnedProjects.length}</span>
                  <span className="project-section-rule" aria-hidden="true"/>
                </div>
                <div className="project-home-list">{pinnedProjects.map(renderProjectCard)}</div>
              </section>
            )}
            {recentProjects.length > 0 && (
              <section className="project-home-group" aria-labelledby={`${id}-recent`}>
                <div className="project-section-head">
                  <Clock size={12} strokeWidth={1.75} aria-hidden="true"/>
                  <h2 id={`${id}-recent`}>最近打开</h2>
                  <span className="project-section-count tabular-nums">{recentProjects.length}</span>
                  <span className="project-section-rule" aria-hidden="true"/>
                </div>
                <div className="project-home-list">{recentProjects.map(renderProjectCard)}</div>
              </section>
            )}
          </div>
        )}
      </section>

      <p className="project-home-footnote">项目文件保留在原目录。</p>
    </section>
  );
}

/**
 * Long paths keep the drive, the first folder and the last folders (`shortenPath`); on a narrow screen the head then
 * ellipsises at the available width while the last folder, which tells projects apart, stays whole.
 */
function PathText({ path }: { path: string }) {
  const { head, tail } = splitPathTail(shortenPath(path, 64));
  return <><small className="project-home-path-text" aria-hidden><span>{head}</span><span>{tail}</span></small><span className="sr-only">{path}</span></>;
}
