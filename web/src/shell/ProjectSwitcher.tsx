import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react';
import { Check, ChevronsUpDown, FolderOpen, FolderSearch, Pin, Plus, Search, X } from 'lucide-react';
import type { ApiError } from '../api';
import { displayPath } from '../chat/labels';
import { shortenPath, splitPathTail } from '../chat/paths';
import { useDirectoryPicker, type DirectoryPickerApi } from '../chat/useDirectoryPicker';
import { IconButton, TextButton } from '../ui';

export type SwitcherProject = { id: string; name: string; workspace: string };
/** Start compact; the remaining projects expand inside the same scrollable menu. */
const LISTED = 8;
const ITEMS = 'input, .project-switcher-body .project-switcher-item:not(:disabled), .project-switcher-actions button:not(:disabled)';

/** Cleanly elided parent folder (or workspace path when renamed) for the trigger subtitle. */
function projectLocationSubtitle(project: SwitcherProject): string {
  const full = displayPath(project.workspace);
  const { head, tail } = splitPathTail(full);
  const parent = head.replace(/[\\/]+$/, '');
  if (parent && tail.toLocaleLowerCase() === project.name.trim().toLocaleLowerCase()) {
    return shortenPath(parent, 28);
  }
  return shortenPath(full, 28);
}

/**
 * The sidebar's project menu: search, the registered projects (current one checked, pinned floated to top), then folder actions.
 * Choosing a project, a folder or a page is the caller's decision; the menu only reports the choice. While a system folder
 * dialog is open the menu stays locked (`onPickerStateChange`), as on the project entry page.
 */
export default function ProjectSwitcher({ current, projects, pinnedIds, disabled, ready, directoryPicker, onSelect, onTogglePin, onRegister, onManualPath, onCreate, onAllProjects, onOpen, onPickerFailure, onPickerStateChange }: {
  current: SwitcherProject | null; projects: SwitcherProject[];
  pinnedIds?: ReadonlySet<string>;
  /** The shell is locked (pending command, open dialog, unresolved flow): the menu cannot open. */
  disabled: boolean;
  /** Connected and no command running: projects and folders can be chosen. */
  ready: boolean;
  directoryPicker?: DirectoryPickerApi;
  onSelect: (id: string) => void; onTogglePin?: (id: string) => void; onRegister: (directory: string) => void;
  onManualPath: () => void; onCreate: () => void; onAllProjects: () => void;
  onOpen?: () => void; onPickerFailure?: (error: ApiError) => void; onPickerStateChange?: (pending: boolean) => void;
}) {
  const id = useId();
  const [open, setOpen] = useState(false); const [query, setQuery] = useState('');
  const [expanded, setExpanded] = useState(false);
  // The service is asked about native dialogs only once the menu has been used.
  const [armed, setArmed] = useState(false);
  const root = useRef<HTMLDivElement>(null); const trigger = useRef<HTMLButtonElement>(null); const panel = useRef<HTMLDivElement>(null); const search = useRef<HTMLInputElement>(null);
  const restore = useRef(false); const composing = useRef(false);
  const revealExpanded = useRef(false);
  const picker = useDirectoryPicker(armed ? directoryPicker : undefined, ready, path => { restore.current = false; onRegister(path); }, onPickerFailure);
  useEffect(() => { onPickerStateChange?.(picker.pending); return () => onPickerStateChange?.(false); }, [picker.pending, onPickerStateChange]);
  // A cancelled dialog leaves the user where they were: back on the (re-enabled) trigger.
  useEffect(() => {
    if (picker.pending) { restore.current = true; return; }
    // The parent releases its pending lock one render later; do not consume the focus return while still disabled.
    if (restore.current && disabled) return;
    if (restore.current && (document.activeElement === document.body || !document.activeElement)) trigger.current?.focus();
    restore.current = false;
  }, [picker.pending, disabled]);
  useEffect(() => { if (disabled && open) setOpen(false); }, [disabled, open]);

  function hide(focusTrigger = true) { setOpen(false); if (focusTrigger) trigger.current?.focus(); }
  function show() {
    if (disabled) return;
    setQuery(''); revealExpanded.current = false; setExpanded(false); setArmed(true); setOpen(true); onOpen?.();
  }
  useEffect(() => {
    if (!open) return;
    search.current?.focus();
    const outside = (event: PointerEvent) => { if (!root.current?.contains(event.target as Node)) setOpen(false); };
    document.addEventListener('pointerdown', outside); return () => document.removeEventListener('pointerdown', outside);
  }, [open]);
  useLayoutEffect(() => {
    if (!open || !expanded || !revealExpanded.current) return;
    revealExpanded.current = false;
    const next = panel.current?.querySelectorAll<HTMLButtonElement>('.project-switcher-body .project-switcher-item').item(LISTED);
    if (next && !next.disabled) { next.focus({ preventScroll: true }); next.scrollIntoView({ block: 'nearest' }); }
    else search.current?.focus();
  }, [open, expanded]);

  const term = query.trim().toLocaleLowerCase();
  const ordered = current ? [...projects.filter(project => project.id === current.id), ...projects.filter(project => project.id !== current.id)] : projects;
  const matching = term ? ordered.filter(project => `${project.name}\n${displayPath(project.workspace)}`.toLocaleLowerCase().includes(term)) : expanded ? ordered : ordered.slice(0, LISTED);
  function clearSearch() { setQuery(''); search.current?.focus(); }
  function showAll() { revealExpanded.current = true; setExpanded(true); }

  function choose(projectId: string) {
    if (!ready) return;
    hide(); if (projectId !== current?.id) onSelect(projectId);
  }
  function openFolder() {
    hide();
    if (picker.supported === true) picker.choose('open'); else onManualPath();
  }
  function keys(event: KeyboardEvent<HTMLDivElement>) {
    // Confirming a Chinese input candidate must never switch projects or close the menu.
    if (composing.current || event.nativeEvent.isComposing || event.keyCode === 229) {
      if (event.key === 'Enter') event.preventDefault();
      if (['Enter', 'Escape', 'ArrowDown', 'ArrowUp'].includes(event.key)) event.stopPropagation();
      return;
    }
    if (!open) {
      if (event.target === trigger.current && event.key === 'ArrowDown') { event.preventDefault(); show(); }
      return;
    }
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); hide(); return; }
    const inSearch = event.target === search.current;
    if (event.key === 'Enter' && inSearch) { event.preventDefault(); if (matching[0]) choose(matching[0].id); return; }
    const move = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0;
    const edge = !inSearch && (event.key === 'Home' || event.key === 'End');
    if (!move && !edge) return;
    const items = [...(panel.current?.querySelectorAll<HTMLElement>(ITEMS) ?? [])];
    if (!items.length) return;
    event.preventDefault();
    const index = items.indexOf(document.activeElement as HTMLElement);
    const next = edge ? (event.key === 'Home' ? 0 : items.length - 1) : index < 0 ? 0 : (index + move + items.length) % items.length;
    items[next].focus();
  }
  const pickerHint = picker.supported === true ? undefined : picker.supported === null && !picker.error ? '检查中' : '输入路径';
  const anyProjects = projects.length > 0;

  return <div ref={root} className="project-switcher" onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }} onKeyDown={keys} onBlur={event => { const next = event.relatedTarget as Node | null; if (open && next && !root.current?.contains(next)) setOpen(false); }}>
    <button ref={trigger} type="button" className="project-switch" aria-expanded={open} aria-controls={open ? id : undefined} disabled={disabled} title={current ? displayPath(current.workspace) : undefined}
      onClick={() => open ? hide() : show()}>
      <span className="project-avatar"><FolderOpen size={16} strokeWidth={1.75} aria-hidden="true"/></span><span><strong>{current?.name ?? '选择项目'}</strong>{current && <span className="sr-only"> 切换项目</span>}<small>{current ? projectLocationSubtitle(current) : '项目目录'}</small></span><ChevronsUpDown size={14} strokeWidth={1.75} aria-hidden="true"/>
    </button>
    {open && <div ref={panel} id={id} className="menu project-switcher-panel" role="group" aria-label="项目菜单">
      <div className="project-switcher-search"><Search size={14} strokeWidth={1.75} aria-hidden="true"/><input ref={search} type="search" aria-label="搜索项目" placeholder="搜索项目或目录" value={query} onChange={event => setQuery(event.target.value)} autoComplete="off" spellCheck={false}/>{query && <IconButton label="清空项目搜索" size="sm" icon={<X size={16} strokeWidth={1.75}/>} onClick={clearSearch}/>}</div>
      <div className="project-switcher-body">
        {anyProjects && <p className="menu-label" aria-hidden="true">项目</p>}
        {matching.map(project => {
          const selected = project.id === current?.id; const path = displayPath(project.workspace);
          const pinned = !!pinnedIds?.has(project.id);
          return <div key={project.id} className={`project-switcher-row${pinned ? ' is-pinned' : ''}`}>
            <button type="button" className={`menu-item project-switcher-item${selected ? ' current' : ''}`} aria-current={selected ? 'true' : undefined} disabled={!ready} title={path} onClick={() => choose(project.id)}>
              <FolderOpen size={14} strokeWidth={1.75} aria-hidden="true"/><span className="project-switcher-name"><strong>{project.name}</strong><small>{shortenPath(path, 40)}</small></span>{selected && <Check className="project-switcher-check" size={14} strokeWidth={1.75} aria-hidden="true"/>}
            </button>
            {onTogglePin && <button type="button" className="project-switcher-pin" aria-pressed={pinned} aria-label={pinned ? `取消置顶 ${project.name}` : `置顶 ${project.name}`} title={pinned ? '取消置顶' : '置顶'} onClick={() => onTogglePin(project.id)}><Pin size={16} strokeWidth={1.75} aria-hidden="true"/></button>}
          </div>;
        })}
        {term && !matching.length && <div className="project-switcher-empty"><p role="status">没有匹配的项目</p><TextButton onClick={clearSearch}>清空搜索</TextButton></div>}
        {!term && !anyProjects && <p className="project-switcher-empty">暂无项目</p>}
        {!term && !expanded && projects.length > LISTED && <TextButton className="project-switcher-more tabular-nums" onClick={showAll}>显示全部 {projects.length} 个项目</TextButton>}
      </div>
      <hr className="menu-separator"/>
      <div className="project-switcher-actions">
        <button type="button" className="menu-item project-switcher-item action" disabled={!ready || picker.pending || (picker.supported === null && !picker.error && !!directoryPicker)} onClick={openFolder}><FolderSearch size={14} strokeWidth={1.75} aria-hidden="true"/><span>打开文件夹</span>{pickerHint && directoryPicker && <small>{pickerHint}</small>}</button>
        <button type="button" className="menu-item project-switcher-item action" disabled={!ready} onClick={() => { hide(); onCreate(); }}><Plus size={14} strokeWidth={1.75} aria-hidden="true"/><span>新建项目</span></button>
        <button type="button" className="menu-item project-switcher-item action" onClick={() => { hide(); onAllProjects(); }}><FolderOpen size={14} strokeWidth={1.75} aria-hidden="true"/><span>全部项目</span></button>
      </div>
    </div>}
    {picker.pending && <p className="project-switcher-status" role="status">{picker.error || '请在系统窗口中选择文件夹'}{picker.error && <TextButton onClick={picker.retry} disabled={picker.checking}>重试目录选择</TextButton>}</p>}
    {!picker.pending && picker.error && <p className="project-switcher-status" role="status">{picker.error}<TextButton onClick={picker.retry} disabled={picker.checking}>重新检查</TextButton></p>}
  </div>;
}
