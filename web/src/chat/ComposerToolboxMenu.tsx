import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from 'react';
import { createPortal } from 'react-dom';
import {
  AtSign,
  BookMarked,
  Bot,
  ChevronLeft,
  ChevronRight,
  File,
  FileCode2,
  FileImage,
  FileText,
  History,
  Library,
  LoaderCircle,
  MessageCircle,
  Paperclip,
  Plus,
  Puzzle,
  RefreshCw,
  Search,
  Share2,
  Terminal,
  Users,
  X,
} from 'lucide-react';
import type { WorkspaceFileMatch } from '../files/types';
import { ErrorDetail } from '../ui';
import { libraryResourceMatches, resourceMatches, selectLibraryResource } from '../resources/resourceData';
import { librarySummary, ResourceIcon } from '../resources/ResourceRows';
import type { ResourceView } from '../resources/types';
import AgentAvatar from './AgentAvatar';
import { composingKey } from './ComposerSelectors';
import { runtimeLabel } from './labels';
import type { MentionTeamStatus } from './mentions';
import { splitPathTail } from './paths';
import {
  BUILTIN_PROMPT_SNIPPETS,
  PROMPT_SNIPPETS_STORAGE_KEY,
  loadCustomSnippets,
  type PromptSnippet,
} from './promptSnippets';
import {
  SLASH_QUICK_COMMANDS,
  type ComposerSlashCommands,
  type SlashQuickCommand,
} from './SlashCommandMenu';
import type { TeamMember } from './types';

export type ToolboxMaterialItem = {
  id: string;
  version: number;
  title: string;
  kind: 'text' | 'markdown' | 'image' | 'pdf' | 'binary' | string;
  subtitle?: string;
  published?: boolean;
  sourceConversationName?: string;
};

export type ComposerToolboxMaterials = {
  items: readonly ToolboxMaterialItem[];
  publishedItems?: readonly ToolboxMaterialItem[];
  status: 'idle' | 'loading' | 'ready' | 'error';
  error?: string;
  onOpen: () => void;
  onPickMaterial: (item: ToolboxMaterialItem) => void;
  onOpenSharedImport?: () => void;
};

export type ToolboxBuiltinSkill = {
  id: string;
  name: string;
  description: string;
  category?: string;
};

export type ToolboxBuiltinMcp = {
  id: string;
  name: string;
  description: string;
};

export type ToolboxLocalResource = {
  local_id: string;
  kind: 'skill' | 'mcp';
  name: string;
  description?: string;
  source_label?: string;
};

export type ToolboxBuiltinOrLocalSelection = {
  source: 'builtin' | 'local';
  kind: 'skill' | 'mcp';
  id: string;
  name: string;
  description?: string;
};

export type ComposerToolboxMenuProps = {
  disabled?: boolean;
  attaching?: boolean;
  onAttachClick?: () => void;
  mentions?: {
    members: readonly TeamMember[] | null;
    status: MentionTeamStatus;
    onOpen: () => void;
    onSelectMember: (member: TeamMember) => void;
  };
  fileMentions?: {
    items: readonly WorkspaceFileMatch[];
    status: 'loading' | 'ready' | 'error';
    error?: string;
    errorDetail?: string;
    truncated?: boolean;
    onOpen: (query: string, refresh?: boolean) => void;
    onSelectFile: (file: WorkspaceFileMatch) => void;
  };
  materials?: ComposerToolboxMaterials;
  slashCommands?: ComposerSlashCommands;
  resourceMode?: 'on_demand';
  onToggleResourceMode?: (nextOnDemand: boolean) => void;
  resourceModeBusy?: boolean;
  builtinSkills?: ReadonlyArray<ToolboxBuiltinSkill>;
  builtinMcps?: ReadonlyArray<ToolboxBuiltinMcp>;
  localResources?: ReadonlyArray<ToolboxLocalResource>;
  onPickBuiltinOrLocalResource?: (item: ToolboxBuiltinOrLocalSelection) => void;
  onOpenResources?: () => void;
  onSelectSnippet?: (snippet: PromptSnippet) => void;
  onInsertBtw?: () => void;
  onOpenSnippetsManager?: () => void;
  onOpenHistory?: () => void;
  onManageTeam?: () => void;
};

export type ToolboxSubmenuId = 'references' | 'skills' | 'commands' | 'agents';
type SubmenuSide = 'right' | 'left' | 'inline';
type SubmenuAlign = 'bottom' | 'top';

type ReferenceAction =
  | { kind: 'file'; key: string; file: WorkspaceFileMatch }
  | { kind: 'material'; key: string; item: ToolboxMaterialItem }
  | { kind: 'published'; key: string; item: ToolboxMaterialItem };

type SkillAction =
  | { kind: 'saved'; key: string; resource: ResourceView }
  | { kind: 'builtin_skill'; key: string; item: ToolboxBuiltinSkill }
  | { kind: 'builtin_mcp'; key: string; item: ToolboxBuiltinMcp }
  | { kind: 'local'; key: string; item: ToolboxLocalResource };

type CommandAction =
  | { kind: 'command'; key: string; command: SlashQuickCommand }
  | { kind: 'snippet'; key: string; snippet: PromptSnippet };

const HOVER_GRACE_MS = 110;
const FILE_SEARCH_DEBOUNCE_MS = 120;
const SUBMENU_MIN_SPACE = 318;
const CODE_EXTENSIONS = new Set([
  'ts', 'tsx', 'js', 'jsx', 'mjs', 'cjs', 'rs', 'py', 'go', 'java', 'kt',
  'c', 'h', 'cpp', 'hpp', 'cs', 'rb', 'php', 'sh', 'ps1', 'sql', 'css',
  'scss', 'html', 'xml', 'json', 'yaml', 'yml', 'toml', 'vue', 'svelte',
]);
const IMAGE_EXTENSIONS = new Set(['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp', 'ico', 'avif']);

const SUBMENU_META: Record<ToolboxSubmenuId, { title: string; placeholder: string; ariaSearch: string }> = {
  references: {
    title: '引用内容',
    placeholder: '搜索引用内容',
    ariaSearch: '搜索引用内容',
  },
  skills: {
    title: '技能与资源',
    placeholder: '搜索技能与资源',
    ariaSearch: '搜索技能与资源',
  },
  commands: {
    title: '快捷命令',
    placeholder: '搜索快捷命令',
    ariaSearch: '搜索快捷命令',
  },
  agents: {
    title: '执行者',
    placeholder: '搜索执行者',
    ariaSearch: '搜索执行者',
  },
};

function isCoarseOrNarrowViewport(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
  return window.matchMedia('(max-width: 760px)').matches;
}

function isCoarsePointerDevice(): boolean {
  if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return false;
  return window.matchMedia('(hover: none), (pointer: coarse)').matches;
}

function fileExtension(path: string): string {
  const dot = path.lastIndexOf('.');
  if (dot < 0) return '';
  return path.slice(dot + 1).toLocaleLowerCase();
}

function WorkspaceFileIcon({ path }: { path: string }) {
  const ext = fileExtension(path);
  if (IMAGE_EXTENSIONS.has(ext)) return <FileImage size={14} strokeWidth={1.75} aria-hidden="true" />;
  if (CODE_EXTENSIONS.has(ext)) return <FileCode2 size={14} strokeWidth={1.75} aria-hidden="true" />;
  return <FileText size={14} strokeWidth={1.75} aria-hidden="true" />;
}

function MaterialKindIcon({ kind }: { kind: string }) {
  const normalized = kind.trim().toLocaleLowerCase();
  if (normalized === 'image') return <FileImage size={14} strokeWidth={1.75} aria-hidden="true" />;
  if (normalized === 'binary') return <File size={14} strokeWidth={1.75} aria-hidden="true" />;
  return <FileText size={14} strokeWidth={1.75} aria-hidden="true" />;
}

function materialKindLabel(kind: string): string {
  const normalized = kind.trim().toLocaleLowerCase();
  const labels: Record<string, string> = {
    markdown: 'Markdown',
    text: '文本',
    image: '图片',
    pdf: 'PDF',
    binary: '文件',
  };
  return labels[normalized] ?? kind;
}

function snippetExcerpt(body: string): string {
  return body.replace(/\s+/g, ' ').trim();
}

function memberMatchesQuery(member: TeamMember, query: string): boolean {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return true;
  return [member.label, member.runtime, runtimeLabel(member.runtime), member.model ?? '']
    .some(value => value.toLocaleLowerCase().includes(needle));
}

function materialMatchesQuery(item: ToolboxMaterialItem, query: string): boolean {
  const needle = query.trim().toLocaleLowerCase();
  if (!needle) return true;
  return [item.title, item.subtitle ?? '', item.sourceConversationName ?? '', item.kind, `v${item.version}`]
    .some(value => value.toLocaleLowerCase().includes(needle));
}

function agentSubtitle(member: TeamMember): string {
  const rolePart = member.coordinates ? '主控 · 分身执行' : runtimeLabel(member.runtime);
  return member.model ? `${rolePart} · ${member.model}` : rolePart;
}

/**
 * Bottom-left `+` cascading toolbox menu for the chat composer:
 * quick attach, workspace/material references, skills & MCP, slash commands & prompt templates,
 * `@` team agent picker, and prompt history.
 * Strict CSP: zero inline styles; anchored to `+` via CSS Anchor Positioning with safe fallbacks.
 */
export function ComposerToolboxMenu({
  disabled = false,
  attaching = false,
  onAttachClick,
  mentions,
  fileMentions,
  materials,
  slashCommands,
  resourceMode,
  onToggleResourceMode,
  resourceModeBusy = false,
  builtinSkills,
  builtinMcps,
  localResources,
  onPickBuiltinOrLocalResource,
  onOpenResources,
  onSelectSnippet,
  onInsertBtw,
  onOpenSnippetsManager,
  onOpenHistory,
  onManageTeam,
}: ComposerToolboxMenuProps) {
  const baseId = useId();
  const menuId = `${baseId}-menu`;
  const subMenuId = `${baseId}-submenu`;

  const triggerRef = useRef<HTMLButtonElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const mainRef = useRef<HTMLDivElement>(null);
  const submenuRef = useRef<HTMLDivElement>(null);
  const subBodyRef = useRef<HTMLDivElement>(null);
  const subSearchRef = useRef<HTMLInputElement>(null);
  const parentRowRefs = useRef<Partial<Record<ToolboxSubmenuId, HTMLButtonElement | null>>>({});

  const hoverTimerRef = useRef<number | null>(null);
  const fileSearchTimerRef = useRef<number | null>(null);
  const composingRef = useRef(false);
  const pendingFocusSubSearchRef = useRef(false);
  const lastFetchedFileQueryRef = useRef<string | null>(null);

  const [open, setOpen] = useState(false);
  const [activeSubmenu, setActiveSubmenu] = useState<ToolboxSubmenuId | null>(null);
  const [submenuSide, setSubmenuSide] = useState<SubmenuSide>('right');
  const [submenuAlign, setSubmenuAlign] = useState<SubmenuAlign>('bottom');
  const [isNarrow, setIsNarrow] = useState<boolean>(() => isCoarseOrNarrowViewport());

  const [refQuery, setRefQuery] = useState('');
  const [skillQuery, setSkillQuery] = useState('');
  const [cmdQuery, setCmdQuery] = useState('');
  const [agentQuery, setAgentQuery] = useState('');
  const [subActiveIndex, setSubActiveIndex] = useState(0);
  const [customSnippets, setCustomSnippets] = useState<PromptSnippet[]>(() => loadCustomSnippets());

  const latestPropsRef = useRef({ mentions, fileMentions, materials, slashCommands });
  latestPropsRef.current = { mentions, fileMentions, materials, slashCommands };

  const clearHoverTimer = useCallback(() => {
    if (hoverTimerRef.current !== null) {
      window.clearTimeout(hoverTimerRef.current);
      hoverTimerRef.current = null;
    }
  }, []);

  const clearFileSearchTimer = useCallback(() => {
    if (fileSearchTimerRef.current !== null) {
      window.clearTimeout(fileSearchTimerRef.current);
      fileSearchTimerRef.current = null;
    }
  }, []);

  const closeAll = useCallback((restoreTriggerFocus = false) => {
    clearHoverTimer();
    clearFileSearchTimer();
    setOpen(false);
    setActiveSubmenu(null);
    lastFetchedFileQueryRef.current = null;
    if (restoreTriggerFocus) {
      window.requestAnimationFrame(() => {
        triggerRef.current?.focus({ preventScroll: true });
      });
    }
  }, [clearHoverTimer, clearFileSearchTimer]);

  const openExternal = useCallback((action?: () => void) => {
    closeAll(false);
    // Move focus back to the persistent `+` trigger synchronously before external modal/panel openers capture `document.activeElement`.
    triggerRef.current?.focus({ preventScroll: true });
    action?.();
  }, [closeAll]);

  const closeSubmenu = useCallback((focusParent = false) => {
    clearHoverTimer();
    clearFileSearchTimer();
    const previous = activeSubmenu;
    setActiveSubmenu(null);
    lastFetchedFileQueryRef.current = null;
    if (focusParent && previous) {
      window.requestAnimationFrame(() => {
        parentRowRefs.current[previous]?.focus({ preventScroll: true });
      });
    }
  }, [activeSubmenu, clearHoverTimer, clearFileSearchTimer]);

  const openMenu = useCallback((focusFirstItem = false) => {
    if (disabled) return;
    clearHoverTimer();
    clearFileSearchTimer();
    setRefQuery('');
    setSkillQuery('');
    setCmdQuery('');
    setAgentQuery('');
    setSubActiveIndex(0);
    setActiveSubmenu(null);
    lastFetchedFileQueryRef.current = null;
    setCustomSnippets(loadCustomSnippets());
    setOpen(true);
    if (focusFirstItem) {
      window.requestAnimationFrame(() => {
        const first = mainRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)');
        first?.focus({ preventScroll: true });
      });
    }
  }, [disabled, clearHoverTimer, clearFileSearchTimer]);

  const activateSubmenu = useCallback((sub: ToolboxSubmenuId, focusSearch: boolean) => {
    clearHoverTimer();
    pendingFocusSubSearchRef.current = focusSearch;
    setSubActiveIndex(0);
    setActiveSubmenu(sub);
    if (sub === 'commands') {
      setCustomSnippets(loadCustomSnippets());
    }
  }, [clearHoverTimer]);

  // Keep viewport narrow flag synced for clean <= 760px in-place drill-down.
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(max-width: 760px)');
    const update = () => setIsNarrow(mq.matches);
    update();
    if (typeof mq.addEventListener === 'function') {
      mq.addEventListener('change', update);
      return () => mq.removeEventListener('change', update);
    }
    return undefined;
  }, []);

  // Keep custom snippets in sync across tabs.
  useEffect(() => {
    if (!open) return;
    const onStorage = (event: StorageEvent) => {
      if (event.key === PROMPT_SNIPPETS_STORAGE_KEY || event.key === null) {
        setCustomSnippets(loadCustomSnippets());
      }
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, [open]);

  // Close when disabled turns on.
  useEffect(() => {
    if (disabled && open) closeAll(false);
  }, [disabled, open, closeAll]);

  // Clean up timers on unmount.
  useEffect(() => () => {
    clearHoverTimer();
    clearFileSearchTimer();
  }, [clearHoverTimer, clearFileSearchTimer]);

  // Trigger submenu data loaders on open.
  useEffect(() => {
    if (!open || !activeSubmenu) return;
    const current = latestPropsRef.current;
    if (activeSubmenu === 'references') {
      current.materials?.onOpen();
      if (lastFetchedFileQueryRef.current !== refQuery) {
        lastFetchedFileQueryRef.current = refQuery;
        current.fileMentions?.onOpen(refQuery);
      }
    } else if (activeSubmenu === 'skills') {
      current.slashCommands?.onOpen();
    } else if (activeSubmenu === 'agents') {
      current.mentions?.onOpen();
    }
  }, [open, activeSubmenu]); // eslint-disable-line react-hooks/exhaustive-deps

  // Debounced workspace file search when typing in the references submenu.
  useEffect(() => {
    if (!open || activeSubmenu !== 'references') return;
    if (lastFetchedFileQueryRef.current === refQuery) return;
    clearFileSearchTimer();
    fileSearchTimerRef.current = window.setTimeout(() => {
      fileSearchTimerRef.current = null;
      lastFetchedFileQueryRef.current = refQuery;
      latestPropsRef.current.fileMentions?.onOpen(refQuery);
    }, FILE_SEARCH_DEBOUNCE_MS);
    return clearFileSearchTimer;
  }, [open, activeSubmenu, refQuery, clearFileSearchTimer]);

  // Focus submenu search input when explicitly opened by click/keyboard or drill-down.
  useEffect(() => {
    if (!open || !activeSubmenu) return;
    if (!pendingFocusSubSearchRef.current && !isNarrow) return;
    pendingFocusSubSearchRef.current = false;
    const raf = window.requestAnimationFrame(() => {
      subSearchRef.current?.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(raf);
  }, [open, activeSubmenu, isNarrow]);

  // Determine right/left/inline side for cascading submenu without inline styles.
  useLayoutEffect(() => {
    if (!open || !activeSubmenu) return;
    const computePlacement = () => {
      if (isCoarseOrNarrowViewport()) {
        setSubmenuSide('inline');
        setSubmenuAlign('bottom');
        return;
      }
      const anchorBox = mainRef.current?.getBoundingClientRect() ?? triggerRef.current?.getBoundingClientRect();
      if (!anchorBox || (!anchorBox.width && !anchorBox.height)) {
        setSubmenuSide('right');
        setSubmenuAlign('bottom');
        return;
      }
      const spaceRight = window.innerWidth - anchorBox.right;
      const spaceLeft = anchorBox.left;
      const nextSide: SubmenuSide =
        spaceRight >= SUBMENU_MIN_SPACE
          ? 'right'
          : spaceLeft >= SUBMENU_MIN_SPACE
            ? 'left'
            : 'inline';
      const nextAlign: SubmenuAlign =
        anchorBox.top < 260 && window.innerHeight - anchorBox.bottom > anchorBox.top
          ? 'top'
          : 'bottom';
      setSubmenuSide(nextSide);
      setSubmenuAlign(nextAlign);
    };
    computePlacement();
    window.addEventListener('resize', computePlacement);
    return () => window.removeEventListener('resize', computePlacement);
  }, [open, activeSubmenu]);

  // Outside click & Escape handling (Escape closes active submenu first, then full menu).
  useEffect(() => {
    if (!open) return;

    const onDocumentPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (rootRef.current?.contains(target) || triggerRef.current?.contains(target)) return;
      closeAll(false);
    };

    const onDocumentKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      if (composingRef.current || event.isComposing || event.keyCode === 229) return;
      event.preventDefault();
      event.stopPropagation();
      if (activeSubmenu) {
        closeSubmenu(true);
      } else {
        closeAll(true);
      }
    };

    document.addEventListener('pointerdown', onDocumentPointerDown, true);
    document.addEventListener('keydown', onDocumentKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onDocumentPointerDown, true);
      document.removeEventListener('keydown', onDocumentKeyDown, true);
    };
  }, [open, activeSubmenu, closeAll, closeSubmenu]);

  // Computed filtered lists for each submenu.
  const filteredConversationMaterials = useMemo(
    () => (materials?.items ?? []).filter(item => materialMatchesQuery(item, refQuery)),
    [materials?.items, refQuery],
  );
  const filteredPublishedMaterials = useMemo(
    () => (materials?.publishedItems ?? []).filter(item => materialMatchesQuery(item, refQuery)),
    [materials?.publishedItems, refQuery],
  );
  const referenceActions = useMemo<ReferenceAction[]>(() => {
    const items: ReferenceAction[] = [];
    if (fileMentions?.status === 'ready') {
      for (const file of fileMentions.items) {
        items.push({ kind: 'file', key: `file:${file.path}:${file.line ?? ''}`, file });
      }
    }
    for (const item of filteredConversationMaterials) {
      items.push({ kind: 'material', key: `mat:${item.id}@${item.version}`, item });
    }
    for (const item of filteredPublishedMaterials) {
      items.push({ kind: 'published', key: `pub:${item.id}@${item.version}`, item });
    }
    return items;
  }, [fileMentions?.status, fileMentions?.items, filteredConversationMaterials, filteredPublishedMaterials]);

  const filteredResources = useMemo<ResourceView[]>(() => {
    const list = slashCommands?.resources ?? [];
    return list.filter(
      resource =>
        !resource.skill_import?.held &&
        (resource.definition.kind === 'skill' || resource.definition.kind === 'mcp') &&
        libraryResourceMatches(resource, skillQuery),
    );
  }, [slashCommands?.resources, skillQuery]);

  const filteredBuiltinSkills = useMemo<ToolboxBuiltinSkill[]>(
    () =>
      (builtinSkills ?? []).filter(item =>
        resourceMatches(item.name, `${item.description} ${item.category ?? ''} ${item.id}`, skillQuery),
      ),
    [builtinSkills, skillQuery],
  );

  const filteredBuiltinMcps = useMemo<ToolboxBuiltinMcp[]>(
    () =>
      (builtinMcps ?? []).filter(item =>
        resourceMatches(item.name, `${item.description} ${item.id}`, skillQuery),
      ),
    [builtinMcps, skillQuery],
  );

  const filteredLocalResources = useMemo<ToolboxLocalResource[]>(
    () =>
      (localResources ?? []).filter(item =>
        resourceMatches(item.name, `${item.description ?? ''} ${item.source_label ?? ''} ${item.local_id}`, skillQuery),
      ),
    [localResources, skillQuery],
  );

  const skillActions = useMemo<SkillAction[]>(() => {
    const out: SkillAction[] = [];
    for (const resource of filteredResources) {
      out.push({ kind: 'saved', key: `saved:${resource.resource_id}`, resource });
    }
    for (const item of filteredBuiltinSkills) {
      out.push({ kind: 'builtin_skill', key: `builtin-skill:${item.id}`, item });
    }
    for (const item of filteredBuiltinMcps) {
      out.push({ kind: 'builtin_mcp', key: `builtin-mcp:${item.id}`, item });
    }
    for (const item of filteredLocalResources) {
      out.push({ kind: 'local', key: `local:${item.local_id}`, item });
    }
    return out;
  }, [filteredResources, filteredBuiltinSkills, filteredBuiltinMcps, filteredLocalResources]);

  const commandActions = useMemo<CommandAction[]>(() => {
    const needle = cmdQuery.trim().toLocaleLowerCase();
    const out: CommandAction[] = [];
    if (slashCommands) {
      for (const command of SLASH_QUICK_COMMANDS) {
        if (slashCommands.disabledCommands?.[command.id]) continue;
        if (
          needle &&
          !`${command.slug} ${command.label} ${command.keywords}`
            .toLocaleLowerCase()
            .includes(needle)
        ) {
          continue;
        }
        out.push({ kind: 'command', key: `cmd:${command.id}`, command });
      }
    }
    if (onSelectSnippet) {
      const snippets = [...customSnippets, ...BUILTIN_PROMPT_SNIPPETS];
      for (const snippet of snippets) {
        if (
          needle &&
          !`${snippet.title} ${snippet.category} ${snippet.body}`.toLocaleLowerCase().includes(needle)
        ) {
          continue;
        }
        out.push({ kind: 'snippet', key: `snip:${snippet.id}`, snippet });
      }
    }
    return out;
  }, [slashCommands, onSelectSnippet, customSnippets, cmdQuery]);

  const filteredAgents = useMemo<TeamMember[]>(() => {
    const members = mentions?.members ?? [];
    return members.filter(member => memberMatchesQuery(member, agentQuery));
  }, [mentions?.members, agentQuery]);

  const activeSubCount =
    activeSubmenu === 'references'
      ? referenceActions.length
      : activeSubmenu === 'skills'
        ? skillActions.length
        : activeSubmenu === 'commands'
          ? commandActions.length
          : activeSubmenu === 'agents'
            ? filteredAgents.length
            : 0;

  const clampedSubActive =
    activeSubCount > 0 ? Math.max(0, Math.min(subActiveIndex, activeSubCount - 1)) : -1;

  // Reset highlighted row on query change.
  useEffect(() => {
    setSubActiveIndex(0);
  }, [refQuery, skillQuery, cmdQuery, agentQuery, activeSubmenu]);

  // Keep active option visible inside the scrollable submenu body.
  useEffect(() => {
    if (!open || !activeSubmenu || clampedSubActive < 0) return;
    const activeNode = subBodyRef.current?.querySelector<HTMLElement>('[data-active="true"]');
    activeNode?.scrollIntoView?.({ block: 'nearest' });
  }, [open, activeSubmenu, clampedSubActive, activeSubCount]);

  // Selection executors.
  const runReferenceAction = useCallback((action: ReferenceAction) => {
    if (action.kind === 'file') {
      closeAll(false);
      fileMentions?.onSelectFile(action.file);
    } else if (action.kind === 'material') {
      closeAll(false);
      materials?.onPickMaterial(action.item);
    } else {
      openExternal(materials?.onOpenSharedImport);
    }
  }, [closeAll, openExternal, fileMentions, materials]);

  const runSkillAction = useCallback((action: SkillAction) => {
    if (action.kind === 'saved') {
      closeAll(false);
      slashCommands?.onPickResource(selectLibraryResource(action.resource), { start: 0, end: 0 });
      return;
    }
    if (onPickBuiltinOrLocalResource) {
      closeAll(false);
      if (action.kind === 'builtin_skill') {
        onPickBuiltinOrLocalResource({
          source: 'builtin',
          kind: 'skill',
          id: action.item.id,
          name: action.item.name,
          description: action.item.description,
        });
      } else if (action.kind === 'builtin_mcp') {
        onPickBuiltinOrLocalResource({
          source: 'builtin',
          kind: 'mcp',
          id: action.item.id,
          name: action.item.name,
          description: action.item.description,
        });
      } else {
        onPickBuiltinOrLocalResource({
          source: 'local',
          kind: action.item.kind,
          id: action.item.local_id,
          name: action.item.name,
          description: action.item.description,
        });
      }
      return;
    }
    openExternal(onOpenResources);
  }, [closeAll, openExternal, slashCommands, onPickBuiltinOrLocalResource, onOpenResources]);

  const runCommandAction = useCallback((action: CommandAction) => {
    closeAll(false);
    if (action.kind === 'command') {
      slashCommands?.onRunCommand(action.command.id);
    } else {
      onSelectSnippet?.(action.snippet);
    }
  }, [closeAll, slashCommands, onSelectSnippet]);

  const runAgentSelect = useCallback((member: TeamMember) => {
    if (!member.available) return;
    closeAll(false);
    mentions?.onSelectMember(member);
  }, [closeAll, mentions]);

  // Hover management with ~110ms grace for smooth diagonal pointer movement across the 4px gap.
  const handleParentHover = useCallback((sub: ToolboxSubmenuId) => {
    if (isNarrow || isCoarsePointerDevice()) return;
    clearHoverTimer();
    if (activeSubmenu === sub) return;
    if (!activeSubmenu) {
      activateSubmenu(sub, false);
      return;
    }
    hoverTimerRef.current = window.setTimeout(() => {
      hoverTimerRef.current = null;
      activateSubmenu(sub, false);
    }, HOVER_GRACE_MS);
  }, [isNarrow, activeSubmenu, clearHoverTimer, activateSubmenu]);

  const handleLeafHover = useCallback(() => {
    if (isNarrow || isCoarsePointerDevice() || !activeSubmenu) return;
    clearHoverTimer();
    hoverTimerRef.current = window.setTimeout(() => {
      hoverTimerRef.current = null;
      setActiveSubmenu(null);
    }, HOVER_GRACE_MS);
  }, [isNarrow, activeSubmenu, clearHoverTimer]);

  // Main menu keyboard navigation.
  const handleMainKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (composingKey(event, composingRef.current)) return;
    const rows = Array.from(
      mainRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [],
    );
    if (!rows.length) return;
    const currentIndex = rows.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp' || event.key === 'Home' || event.key === 'End') {
      event.preventDefault();
      const next =
        event.key === 'Home'
          ? 0
          : event.key === 'End'
            ? rows.length - 1
            : currentIndex < 0
              ? 0
              : (currentIndex + (event.key === 'ArrowDown' ? 1 : rows.length - 1)) % rows.length;
      rows[next].focus();
      return;
    }
    if (event.key === 'ArrowRight') {
      const sub = (document.activeElement as HTMLElement | null)?.dataset.submenuTrigger as
        | ToolboxSubmenuId
        | undefined;
      if (sub) {
        event.preventDefault();
        activateSubmenu(sub, true);
      }
    }
  };

  // Submenu search input keyboard navigation (IME-safe via composingKey).
  const handleSubSearchKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (composingKey(event, composingRef.current)) return;
    if (event.key === 'ArrowLeft' && event.currentTarget.value === '') {
      event.preventDefault();
      closeSubmenu(true);
      return;
    }
    if (event.key === 'ArrowDown' && activeSubCount > 0) {
      event.preventDefault();
      setSubActiveIndex(current => (current + 1) % activeSubCount);
      return;
    }
    if (event.key === 'ArrowUp' && activeSubCount > 0) {
      event.preventDefault();
      setSubActiveIndex(current => (current - 1 + activeSubCount) % activeSubCount);
      return;
    }
    if (event.key === 'Enter' && clampedSubActive >= 0) {
      event.preventDefault();
      if (activeSubmenu === 'references' && referenceActions[clampedSubActive]) {
        runReferenceAction(referenceActions[clampedSubActive]);
      } else if (activeSubmenu === 'skills' && skillActions[clampedSubActive]) {
        runSkillAction(skillActions[clampedSubActive]);
      } else if (activeSubmenu === 'commands' && commandActions[clampedSubActive]) {
        runCommandAction(commandActions[clampedSubActive]);
      } else if (activeSubmenu === 'agents' && filteredAgents[clampedSubActive]) {
        const candidate = filteredAgents[clampedSubActive];
        if (candidate.available) {
          runAgentSelect(candidate);
        } else {
          const fallback = filteredAgents.find(member => member.available);
          if (fallback) runAgentSelect(fallback);
        }
      }
    }
  };

  const isDrilldown = Boolean(activeSubmenu) && (isNarrow || submenuSide === 'inline');

  const activeSearchValue =
    activeSubmenu === 'references'
      ? refQuery
      : activeSubmenu === 'skills'
        ? skillQuery
        : activeSubmenu === 'commands'
          ? cmdQuery
          : agentQuery;

  const setActiveSearchValue = (next: string) => {
    if (activeSubmenu === 'references') setRefQuery(next);
    else if (activeSubmenu === 'skills') setSkillQuery(next);
    else if (activeSubmenu === 'commands') setCmdQuery(next);
    else if (activeSubmenu === 'agents') setAgentQuery(next);
  };

  // Precompute index lookup maps for grouped submenus.
  const fileIndexStart = 0;
  const fileCount = fileMentions?.status === 'ready' ? fileMentions.items.length : 0;
  const materialIndexStart = fileCount;
  const publishedIndexStart = fileCount + filteredConversationMaterials.length;

  const savedSkillEntries = useMemo(
    () =>
      skillActions.flatMap((action, index) =>
        action.kind === 'saved' ? [{ resource: action.resource, index, key: action.key, action }] : [],
      ),
    [skillActions],
  );
  const builtinSkillAndMcpEntries = useMemo(
    () =>
      skillActions.flatMap((action, index) =>
        action.kind === 'builtin_skill' || action.kind === 'builtin_mcp'
          ? [{ action, index, key: action.key }]
          : [],
      ),
    [skillActions],
  );
  const localResourceEntries = useMemo(
    () =>
      skillActions.flatMap((action, index) =>
        action.kind === 'local' ? [{ item: action.item, index, key: action.key, action }] : [],
      ),
    [skillActions],
  );

  const slashCommandEntries = useMemo(
    () =>
      commandActions.flatMap((action, index) =>
        action.kind === 'command' ? [{ command: action.command, index, key: action.key }] : [],
      ),
    [commandActions],
  );
  const snippetEntries = useMemo(
    () =>
      commandActions.flatMap((action, index) =>
        action.kind === 'snippet' ? [{ snippet: action.snippet, index, key: action.key }] : [],
      ),
    [commandActions],
  );

  const renderSubmenuBody = () => {
    if (activeSubmenu === 'references') {
      const filesLoading = fileMentions?.status === 'loading';
      const matsLoading = materials?.status === 'loading';
      const hasFiles = fileMentions?.status === 'ready' && fileMentions.items.length > 0;
      const hasMaterials = filteredConversationMaterials.length > 0;
      const hasPublished = filteredPublishedMaterials.length > 0;
      const hasAny = hasFiles || hasMaterials || hasPublished;

      return (
        <>
          {fileMentions && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>工作区文件</span>
                {filesLoading && <LoaderCircle size={12} strokeWidth={1.75} className="spin" aria-hidden="true" />}
              </div>
              {hasFiles &&
                fileMentions.items.map((file, idx) => {
                  const flatIndex = fileIndexStart + idx;
                  const { head, tail } = splitPathTail(file.path);
                  const dir = head.replace(/[\\/]+$/, '');
                  const titleText = file.line ? `${tail || file.path}:${file.line}` : tail || file.path;
                  const subText = dir || file.preview || '';
                  return (
                    <button
                      key={`file:${file.path}:${file.line ?? ''}`}
                      type="button"
                      role="menuitem"
                      className="ctb-item"
                      data-active={flatIndex === clampedSubActive ? 'true' : undefined}
                      title={file.path}
                      onMouseEnter={() => setSubActiveIndex(flatIndex)}
                      onClick={() => runReferenceAction({ kind: 'file', key: `file:${file.path}`, file })}
                    >
                      <span className="ctb-item-icon">
                        <WorkspaceFileIcon path={file.path} />
                      </span>
                      <span className="ctb-item-copy">
                        <strong>{titleText}</strong>
                        {subText && <small>{subText}</small>}
                      </span>
                    </button>
                  );
                })}
              {fileMentions.status === 'error' && (
                <>
                  <div className="ctb-status-row">
                    <span>{fileMentions.error ?? '文件列表没有载入，请重试。'}</span>
                    <button
                      type="button"
                      className="ctb-inline-action"
                      onClick={() => fileMentions.onOpen(refQuery, true)}
                    >
                      <RefreshCw size={12} strokeWidth={1.75} aria-hidden="true" />
                      <span>重试</span>
                    </button>
                  </div>
                  <ErrorDetail text={fileMentions.errorDetail} summary={fileMentions.error} className="ctb-error-detail" />
                </>
              )}
              {hasFiles && fileMentions.truncated && (
                <p className="ctb-hint-line">还有更多文件，输入关键词筛选</p>
              )}
            </div>
          )}

          {materials && (hasMaterials || matsLoading || materials.status === 'error') && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>本对话资料</span>
                {matsLoading && <LoaderCircle size={12} strokeWidth={1.75} className="spin" aria-hidden="true" />}
              </div>
              {filteredConversationMaterials.map((item, idx) => {
                const flatIndex = materialIndexStart + idx;
                return (
                  <button
                    key={`mat:${item.id}@${item.version}`}
                    type="button"
                    role="menuitem"
                    className="ctb-item"
                    data-active={flatIndex === clampedSubActive ? 'true' : undefined}
                    title={item.title}
                    onMouseEnter={() => setSubActiveIndex(flatIndex)}
                    onClick={() => runReferenceAction({ kind: 'material', key: `mat:${item.id}`, item })}
                  >
                    <span className="ctb-item-icon">
                      <MaterialKindIcon kind={item.kind} />
                    </span>
                    <span className="ctb-item-copy">
                      <strong>{item.title}</strong>
                      <small>{item.subtitle || materialKindLabel(item.kind)}</small>
                    </span>
                    <span className="ctb-pill">v{item.version}</span>
                  </button>
                );
              })}
              {materials.status === 'error' && !hasMaterials && (
                <>
                  <div className="ctb-status-row">
                    <span>资料没有载入，请重试。</span>
                    <button
                      type="button"
                      className="ctb-inline-action"
                      onClick={() => materials.onOpen()}
                    >
                      <RefreshCw size={12} strokeWidth={1.75} aria-hidden="true" />
                      <span>重试</span>
                    </button>
                  </div>
                  <ErrorDetail text={materials.error} className="ctb-error-detail" />
                </>
              )}
            </div>
          )}

          {materials && hasPublished && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>已发布成果</span>
              </div>
              {filteredPublishedMaterials.map((item, idx) => {
                const flatIndex = publishedIndexStart + idx;
                return (
                  <button
                    key={`pub:${item.id}@${item.version}`}
                    type="button"
                    role="menuitem"
                    className="ctb-item"
                    data-active={flatIndex === clampedSubActive ? 'true' : undefined}
                    title={item.title}
                    onMouseEnter={() => setSubActiveIndex(flatIndex)}
                    onClick={() => runReferenceAction({ kind: 'published', key: `pub:${item.id}`, item })}
                  >
                    <span className="ctb-item-icon">
                      <Share2 size={14} strokeWidth={1.75} aria-hidden="true" />
                    </span>
                    <span className="ctb-item-copy">
                      <strong>{item.title}</strong>
                      <small>
                        {item.sourceConversationName
                          ? `来自 ${item.sourceConversationName}`
                          : item.subtitle || '导入已发布成果'}
                      </small>
                    </span>
                    <span className="ctb-pill">v{item.version}</span>
                  </button>
                );
              })}
            </div>
          )}

          {!hasAny && !filesLoading && !matsLoading && (
            <div className="ctb-empty" role="status">
              {refQuery.trim()
                ? `没有匹配「${refQuery.trim()}」的文件或资料`
                : '没有可引用的文件或资料'}
            </div>
          )}
        </>
      );
    }

    if (activeSubmenu === 'skills') {
      const loading = slashCommands?.status === 'loading';
      const errored = slashCommands?.status === 'error';
      const hasSaved = savedSkillEntries.length > 0;
      const hasBuiltin = builtinSkillAndMcpEntries.length > 0;
      const hasLocal = localResourceEntries.length > 0;
      const hasAny = hasSaved || hasBuiltin || hasLocal;

      return (
        <>
          {hasSaved && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>已保存的资源</span>
                {loading && <LoaderCircle size={12} strokeWidth={1.75} className="spin" aria-hidden="true" />}
              </div>
              {savedSkillEntries.map(({ resource, index, key, action }) => {
                const def = resource.definition;
                const summary = librarySummary(resource);
                const kindLabel = def.kind === 'skill' ? '技能' : 'MCP';
                return (
                  <button
                    key={key}
                    type="button"
                    role="menuitem"
                    className="ctb-item"
                    data-active={index === clampedSubActive ? 'true' : undefined}
                    title={def.name}
                    onMouseEnter={() => setSubActiveIndex(index)}
                    onClick={() => runSkillAction(action)}
                  >
                    <span className="ctb-item-icon">
                      <ResourceIcon kind={def.kind} size={14} />
                    </span>
                    <span className="ctb-item-copy">
                      <strong>{def.name}</strong>
                      {summary && <small>{summary}</small>}
                    </span>
                    <span className="ctb-pill">{kindLabel}</span>
                  </button>
                );
              })}
            </div>
          )}

          {hasBuiltin && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>内置资源</span>
              </div>
              {builtinSkillAndMcpEntries.map(({ action, index, key }) => {
                const isSkill = action.kind === 'builtin_skill';
                const item = action.item;
                const summary = (item.description || (isSkill && 'category' in item ? item.category : '') || '').replace(/\s+/g, ' ').trim();
                const pillLabel = isSkill ? '内置技能' : '内置 MCP';
                return (
                  <button
                    key={key}
                    type="button"
                    role="menuitem"
                    className="ctb-item"
                    data-active={index === clampedSubActive ? 'true' : undefined}
                    title={item.name}
                    onMouseEnter={() => setSubActiveIndex(index)}
                    onClick={() => runSkillAction(action)}
                  >
                    <span className="ctb-item-icon">
                      <ResourceIcon kind={isSkill ? 'skill' : 'mcp'} size={14} />
                    </span>
                    <span className="ctb-item-copy">
                      <strong>{item.name}</strong>
                      {summary && <small>{summary}</small>}
                    </span>
                    <span className="ctb-pill">{pillLabel}</span>
                  </button>
                );
              })}
            </div>
          )}

          {hasLocal && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>本机已发现</span>
              </div>
              {localResourceEntries.map(({ item, index, key, action }) => {
                const pillLabel = item.kind === 'skill' ? '本机技能' : '本机 MCP';
                const summary = [item.source_label, item.description?.replace(/\s+/g, ' ').trim()]
                  .filter(Boolean)
                  .join(' · ');
                return (
                  <button
                    key={key}
                    type="button"
                    role="menuitem"
                    className="ctb-item"
                    data-active={index === clampedSubActive ? 'true' : undefined}
                    title={summary ? `${item.name} · ${summary}` : item.name}
                    onMouseEnter={() => setSubActiveIndex(index)}
                    onClick={() => runSkillAction(action)}
                  >
                    <span className="ctb-item-icon">
                      <ResourceIcon kind={item.kind} size={14} />
                    </span>
                    <span className="ctb-item-copy">
                      <strong>{item.name}</strong>
                      {summary && <small>{summary}</small>}
                    </span>
                    <span className="ctb-pill">{pillLabel}</span>
                  </button>
                );
              })}
            </div>
          )}

          {loading && !hasAny && (
            <div className="ctb-empty" role="status">
              <LoaderCircle size={12} strokeWidth={1.75} className="spin" aria-hidden="true" />
              <span>正在载入资源…</span>
            </div>
          )}
          {errored && !hasAny && (
            <div className="ctb-empty" role="status">
              <span>资源列表没有载入，请打开资源库查看。</span>
            </div>
          )}
          {!loading && !errored && !hasAny && (
            <div className="ctb-empty" role="status">
              {skillQuery.trim()
                ? `没有匹配「${skillQuery.trim()}」的技能或 MCP`
                : '还没有技能或 MCP'}
            </div>
          )}
        </>
      );
    }

    if (activeSubmenu === 'commands') {
      const hasCommands = slashCommandEntries.length > 0;
      const hasSnippets = snippetEntries.length > 0;
      return (
        <>
          {hasCommands && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>快捷命令</span>
              </div>
              {slashCommandEntries.map(({ command, index, key }) => (
                <button
                  key={key}
                  type="button"
                  role="menuitem"
                  className="ctb-item"
                  data-active={index === clampedSubActive ? 'true' : undefined}
                  onMouseEnter={() => setSubActiveIndex(index)}
                  onClick={() => runCommandAction({ kind: 'command', key, command })}
                >
                  <span className="ctb-item-icon">
                    <Terminal size={14} strokeWidth={1.75} aria-hidden="true" />
                  </span>
                  <span className="ctb-item-copy">
                    <strong>{command.slug}</strong>
                    <small>{command.label}</small>
                  </span>
                </button>
              ))}
            </div>
          )}

          {hasSnippets && (
            <div className="ctb-section">
              <div className="ctb-section-label">
                <span>提示词模板</span>
              </div>
              {snippetEntries.map(({ snippet, index, key }) => (
                <button
                  key={key}
                  type="button"
                  role="menuitem"
                  className="ctb-item"
                  data-active={index === clampedSubActive ? 'true' : undefined}
                  title={snippet.title}
                  onMouseEnter={() => setSubActiveIndex(index)}
                  onClick={() => runCommandAction({ kind: 'snippet', key, snippet })}
                >
                  <span className="ctb-item-icon">
                    <BookMarked size={14} strokeWidth={1.75} aria-hidden="true" />
                  </span>
                  <span className="ctb-item-copy">
                    <strong>{snippet.title}</strong>
                    <small>{snippetExcerpt(snippet.body)}</small>
                  </span>
                  <span className={`ctb-pill${snippet.source === 'custom' ? ' is-accent' : ''}`}>
                    {snippet.category}
                  </span>
                </button>
              ))}
            </div>
          )}

          {!hasCommands && !hasSnippets && (
            <div className="ctb-empty" role="status">
              {cmdQuery.trim()
                ? `没有匹配「${cmdQuery.trim()}」的命令或模板`
                : '没有可用的命令或模板'}
            </div>
          )}
        </>
      );
    }

    if (activeSubmenu === 'agents') {
      const status = mentions?.status ?? 'unstarted';
      if (status === 'unstarted') {
        return (
          <div className="ctb-empty ctb-empty-actionable" role="status">
            <p>发送第一条消息后即可点名</p>
            {onManageTeam && (
              <button
                type="button"
                className="ctb-empty-btn"
                onClick={() => openExternal(onManageTeam)}
              >
                <Users size={12} strokeWidth={1.75} aria-hidden="true" />
                <span>配置团队</span>
              </button>
            )}
          </div>
        );
      }
      if (status === 'loading' && filteredAgents.length === 0) {
        return (
          <div className="ctb-empty" role="status">
            <LoaderCircle size={12} strokeWidth={1.75} className="spin" aria-hidden="true" />
            <span>正在载入团队…</span>
          </div>
        );
      }
      if (status === 'error' && filteredAgents.length === 0) {
        return (
          <div className="ctb-empty ctb-empty-actionable" role="status">
            <p>团队没有载入，请重试。</p>
            <button
              type="button"
              className="ctb-empty-btn"
              onClick={() => mentions?.onOpen()}
            >
              <RefreshCw size={12} strokeWidth={1.75} aria-hidden="true" />
              <span>重试</span>
            </button>
          </div>
        );
      }
      if (filteredAgents.length === 0) {
        return (
          <div className="ctb-empty" role="status">
            {agentQuery.trim()
              ? `没有匹配「${agentQuery.trim()}」的执行者`
              : '还没有可用的执行者'}
          </div>
        );
      }
      return filteredAgents.map((member, index) => (
        <button
          key={member.instance_id}
          type="button"
          role="menuitem"
          className={`ctb-item ctb-agent-item${member.available ? '' : ' is-unavailable'}`}
          aria-disabled={!member.available || undefined}
          data-active={index === clampedSubActive ? 'true' : undefined}
          title={`${member.label} · ${agentSubtitle(member)}`}
          onMouseEnter={() => setSubActiveIndex(index)}
          onClick={() => runAgentSelect(member)}
        >
          <AgentAvatar runtime={member.runtime} className="ctb-agent-avatar" />
          <span className="ctb-item-copy">
            <strong>{member.label}</strong>
            <small>{agentSubtitle(member)}</small>
          </span>
          {!member.available ? (
            <span className="ctb-pill is-warn">暂不可用</span>
          ) : member.active_runs > 0 ? (
            <span className="ctb-pill is-live">{member.active_runs} 运行中</span>
          ) : null}
        </button>
      ));
    }

    return null;
  };

  const renderSubmenuFooter = () => {
    if (activeSubmenu === 'references' && materials?.onOpenSharedImport) {
      return (
        <div className="ctb-sub-footer">
          <button
            type="button"
            className="ctb-sub-footer-btn"
            onClick={() => openExternal(materials.onOpenSharedImport)}
          >
            <Share2 size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>导入成果</span>
          </button>
        </div>
      );
    }
    if (activeSubmenu === 'skills' && onOpenResources) {
      return (
        <div className="ctb-sub-footer">
          <button
            type="button"
            className="ctb-sub-footer-btn"
            onClick={() => openExternal(onOpenResources)}
          >
            <Library size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>打开资源库</span>
          </button>
        </div>
      );
    }
    if (activeSubmenu === 'commands' && onOpenSnippetsManager) {
      return (
        <div className="ctb-sub-footer">
          <button
            type="button"
            className="ctb-sub-footer-btn"
            onClick={() => openExternal(onOpenSnippetsManager)}
          >
            <BookMarked size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>管理模板</span>
          </button>
        </div>
      );
    }
    if (activeSubmenu === 'agents' && onManageTeam) {
      return (
        <div className="ctb-sub-footer">
          <button
            type="button"
            className="ctb-sub-footer-btn"
            onClick={() => openExternal(onManageTeam)}
          >
            <Users size={12} strokeWidth={1.75} aria-hidden="true" />
            <span>管理团队</span>
          </button>
        </div>
      );
    }
    return null;
  };

  const activeMeta = activeSubmenu ? SUBMENU_META[activeSubmenu] : null;
  const attachDisabled = !onAttachClick || attaching;
  const showBtwQuickRow = Boolean(onInsertBtw || (slashCommands && !slashCommands.disabledCommands?.btw));

  const menuPortal =
    open && typeof document !== 'undefined'
      ? createPortal(
          <div
            ref={rootRef}
            className="ctb-root"
            data-submenu={activeSubmenu ?? undefined}
            data-submenu-side={submenuSide}
            data-submenu-align={submenuAlign}
            data-drilldown={isDrilldown ? 'true' : undefined}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={() => {
              composingRef.current = false;
            }}
          >
            <div
              ref={mainRef}
              id={menuId}
              className="ctb-main"
              role="menu"
              aria-label="添加内容"
              onKeyDown={handleMainKeyDown}
            >
              <button
                type="button"
                role="menuitem"
                className="ctb-row"
                disabled={attachDisabled}
                onMouseEnter={handleLeafHover}
                onClick={() => {
                  if (attachDisabled) return;
                  closeAll(false);
                  onAttachClick?.();
                }}
              >
                <span className="ctb-row-icon" aria-hidden="true">
                  {attaching ? <LoaderCircle size={14} strokeWidth={1.75} className="spin" /> : <Paperclip size={14} strokeWidth={1.75} />}
                </span>
                <span className="ctb-row-label">{attaching ? '正在附加文件…' : '附加文件'}</span>
              </button>

              <button
                ref={node => {
                  parentRowRefs.current.references = node;
                }}
                type="button"
                role="menuitem"
                className="ctb-row"
                data-submenu-trigger="references"
                data-expanded={activeSubmenu === 'references' ? 'true' : undefined}
                aria-haspopup="menu"
                aria-expanded={activeSubmenu === 'references'}
                aria-controls={activeSubmenu === 'references' ? subMenuId : undefined}
                onMouseEnter={() => handleParentHover('references')}
                onClick={() => activateSubmenu('references', true)}
              >
                <span className="ctb-row-icon" aria-hidden="true">
                  <AtSign size={14} strokeWidth={1.75} />
                </span>
                <span className="ctb-row-label">引用内容</span>
                <ChevronRight size={14} strokeWidth={1.75} className="ctb-row-chevron" aria-hidden="true" />
              </button>

              <button
                ref={node => {
                  parentRowRefs.current.skills = node;
                }}
                type="button"
                role="menuitem"
                className="ctb-row"
                data-submenu-trigger="skills"
                data-expanded={activeSubmenu === 'skills' ? 'true' : undefined}
                aria-haspopup="menu"
                aria-expanded={activeSubmenu === 'skills'}
                aria-controls={activeSubmenu === 'skills' ? subMenuId : undefined}
                onMouseEnter={() => handleParentHover('skills')}
                onClick={() => activateSubmenu('skills', true)}
              >
                <span className="ctb-row-icon" aria-hidden="true">
                  <Puzzle size={14} strokeWidth={1.75} />
                </span>
                <span className="ctb-row-label">技能与资源</span>
                <ChevronRight size={14} strokeWidth={1.75} className="ctb-row-chevron" aria-hidden="true" />
              </button>

              <button
                ref={node => {
                  parentRowRefs.current.commands = node;
                }}
                type="button"
                role="menuitem"
                className="ctb-row"
                data-submenu-trigger="commands"
                data-expanded={activeSubmenu === 'commands' ? 'true' : undefined}
                aria-haspopup="menu"
                aria-expanded={activeSubmenu === 'commands'}
                aria-controls={activeSubmenu === 'commands' ? subMenuId : undefined}
                onMouseEnter={() => handleParentHover('commands')}
                onClick={() => activateSubmenu('commands', true)}
              >
                <span className="ctb-row-icon" aria-hidden="true">
                  <Terminal size={14} strokeWidth={1.75} />
                </span>
                <span className="ctb-row-label">快捷命令</span>
                <ChevronRight size={14} strokeWidth={1.75} className="ctb-row-chevron" aria-hidden="true" />
              </button>

              <button
                ref={node => {
                  parentRowRefs.current.agents = node;
                }}
                type="button"
                role="menuitem"
                className="ctb-row"
                data-submenu-trigger="agents"
                data-expanded={activeSubmenu === 'agents' ? 'true' : undefined}
                aria-haspopup="menu"
                aria-expanded={activeSubmenu === 'agents'}
                aria-controls={activeSubmenu === 'agents' ? subMenuId : undefined}
                onMouseEnter={() => handleParentHover('agents')}
                onClick={() => activateSubmenu('agents', true)}
              >
                <span className="ctb-row-icon" aria-hidden="true">
                  <Bot size={14} strokeWidth={1.75} />
                </span>
                <span className="ctb-row-label">执行者</span>
                <ChevronRight size={14} strokeWidth={1.75} className="ctb-row-chevron" aria-hidden="true" />
              </button>

              {showBtwQuickRow && (
                <button
                  type="button"
                  role="menuitem"
                  className="ctb-row"
                  onMouseEnter={handleLeafHover}
                  onClick={() => {
                    closeAll(false);
                    if (onInsertBtw) {
                      onInsertBtw();
                    } else {
                      slashCommands?.onRunCommand('btw');
                    }
                  }}
                >
                  <span className="ctb-row-icon" aria-hidden="true">
                    <MessageCircle size={14} strokeWidth={1.75} />
                  </span>
                  <span className="ctb-row-label">旁路提问</span>
                  <span className="ctb-row-shortcut" aria-hidden="true">
                    /btw
                  </span>
                </button>
              )}

              <button
                type="button"
                role="menuitem"
                className="ctb-row"
                disabled={!onOpenHistory}
                onMouseEnter={handleLeafHover}
                onClick={() => {
                  if (!onOpenHistory) return;
                  openExternal(onOpenHistory);
                }}
              >
                <span className="ctb-row-icon" aria-hidden="true">
                  <History size={14} strokeWidth={1.75} />
                </span>
                <span className="ctb-row-label">输入历史</span>
                <span className="ctb-row-shortcut" aria-hidden="true">
                  Ctrl+R
                </span>
              </button>
            </div>

            {activeSubmenu && activeMeta && (
              <div
                ref={submenuRef}
                id={subMenuId}
                className="ctb-submenu"
                role="menu"
                aria-label={activeMeta.title}
                onMouseEnter={clearHoverTimer}
              >
                <header className="ctb-sub-head">
                  {isDrilldown && (
                    <button
                      type="button"
                      className="ctb-back-btn"
                      aria-label="返回主菜单"
                      onClick={() => closeSubmenu(true)}
                    >
                      <ChevronLeft size={16} strokeWidth={1.75} aria-hidden="true" />
                    </button>
                  )}
                  <span className="ctb-sub-title">{activeMeta.title}</span>
                </header>

                {activeSubmenu === 'skills' && (() => {
                  const showMcpRow = onToggleResourceMode !== undefined || resourceMode === 'on_demand';
                  const isOnDemand = resourceMode === 'on_demand';
                  return (
                    <div className="ctb-mode-bar">
                      {onOpenResources ? (
                        <button
                          type="button"
                          className="ctb-mode-row"
                          disabled={disabled}
                          title="打开资源库"
                          onClick={() => openExternal(onOpenResources)}
                        >
                          <span className="ctb-mode-copy">
                            <strong>技能按需加载</strong>
                          </span>
                          <span className="ctb-pill is-live">已开启</span>
                        </button>
                      ) : (
                        <div className="ctb-mode-indicator">
                          <span className="ctb-mode-copy">
                            <strong>技能按需加载</strong>
                          </span>
                          <span className="ctb-pill is-live">已开启</span>
                        </div>
                      )}

                      {showMcpRow && (onToggleResourceMode ? (
                        <button
                          type="button"
                          role="switch"
                          aria-checked={isOnDemand}
                          className="ctb-mode-toggle"
                          data-checked={isOnDemand ? 'true' : undefined}
                          disabled={disabled || resourceModeBusy}
                          title="MCP 按需加载"
                          onClick={() => onToggleResourceMode(!isOnDemand)}
                        >
                          <span className="ctb-mode-copy">
                            <strong>MCP 按需加载</strong>
                          </span>
                          {resourceModeBusy ? (
                            <LoaderCircle size={12} strokeWidth={1.75} className="spin ctb-mode-spinner" aria-hidden="true" />
                          ) : (
                            <span
                              className="ctb-switch"
                              data-checked={isOnDemand ? 'true' : undefined}
                              aria-hidden="true"
                            >
                              <span className="ctb-switch-thumb" />
                            </span>
                          )}
                        </button>
                      ) : (
                        <div className="ctb-mode-indicator">
                          <span className="ctb-mode-copy">
                            <strong>MCP 按需加载</strong>
                          </span>
                          <span className="ctb-pill is-live">已开启</span>
                        </div>
                      ))}
                    </div>
                  );
                })()}

                <div ref={subBodyRef} className="ctb-sub-body">
                  {renderSubmenuBody()}
                </div>

                <div className="ctb-sub-bottom">
                  <div className="ctb-search-wrap">
                    <Search size={12} strokeWidth={1.75} aria-hidden="true" />
                    <input
                      ref={subSearchRef}
                      type="search"
                      value={activeSearchValue}
                      placeholder={activeMeta.placeholder}
                      aria-label={activeMeta.ariaSearch}
                      autoComplete="off"
                      spellCheck={false}
                      onChange={event => setActiveSearchValue(event.target.value)}
                      onKeyDown={handleSubSearchKeyDown}
                    />
                    {activeSearchValue && (
                      <button
                        type="button"
                        className="ctb-search-clear"
                        aria-label="清空搜索"
                        onClick={() => {
                          setActiveSearchValue('');
                          subSearchRef.current?.focus({ preventScroll: true });
                        }}
                      >
                        <X size={14} strokeWidth={1.75} aria-hidden="true" />
                      </button>
                    )}
                  </div>
                  {renderSubmenuFooter()}
                </div>
              </div>
            )}
          </div>,
          document.body,
        )
      : null;

  return (
    <span className="ctb-trigger-wrap">
      <button
        ref={triggerRef}
        type="button"
        className="composer-plus-btn"
        data-toolbox-anchor={open ? 'active' : undefined}
        disabled={disabled}
        aria-label="添加内容"
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? menuId : undefined}
        title="添加内容"
        onClick={() => (open ? closeAll(true) : openMenu(false))}
        onKeyDown={event => {
          if (disabled || open) return;
          if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            openMenu(true);
          }
        }}
      >
        <Plus size={16} strokeWidth={1.9} aria-hidden="true" />
      </button>
      {menuPortal}
    </span>
  );
}

export default ComposerToolboxMenu;
