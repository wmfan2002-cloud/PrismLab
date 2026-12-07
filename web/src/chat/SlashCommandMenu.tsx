import { useEffect, useRef } from 'react';
import {
  ClipboardList,
  Cpu,
  Download,
  Eraser,
  FolderTree,
  Library,
  LoaderCircle,
  Maximize2,
  MessageCircle,
  MessageSquarePlus,
  Sparkles,
  Terminal,
  Users,
  type LucideIcon,
} from 'lucide-react';
import { libraryResourceMatches, selectLibraryResource } from '../resources/resourceData';
import { librarySummary, RESOURCE_LABELS, ResourceIcon } from '../resources/ResourceRows';
import type { ResourceSelection, ResourceView } from '../resources/types';
import type { NativeSlashCommand } from './types';

export type SlashQuickCommandId =
  | 'btw'
  | 'new'
  | 'model'
  | 'focus'
  | 'tasks'
  | 'files'
  | 'team'
  | 'export'
  | 'clear';

export type SlashQuickCommand = {
  kind: 'command';
  id: SlashQuickCommandId;
  slug: string;
  label: string;
  keywords: string;
  icon: LucideIcon;
};

export type SlashCommandItem =
  | { kind: 'native'; id: string; command: NativeSlashCommand }
  | SlashQuickCommand
  | { kind: 'resource'; id: string; resource: ResourceView; selection: ResourceSelection }
  | { kind: 'browse'; id: 'open-resource-library' };

export type ComposerSlashCommands = {
  nativeCommands?: readonly NativeSlashCommand[];
  runtimeLabel?: string;
  resources: ResourceView[] | null;
  status: 'idle' | 'loading' | 'ready' | 'error';
  onOpen: () => void;
  onRunCommand: (id: SlashQuickCommandId) => void;
  onPickResource: (selection: ResourceSelection, range: { start: number; end: number }) => boolean | void;
  onBrowseLibrary?: (range: { start: number; end: number }) => void;
  disabledCommands?: Partial<Record<SlashQuickCommandId, boolean>>;
};

const QUERY_LIMIT = 32;
const INLINE_RESOURCE_LIMIT = 12;

export const SLASH_QUICK_COMMANDS: readonly SlashQuickCommand[] = [
  { kind: 'command', id: 'btw', slug: '/btw', label: '旁路提问', keywords: 'btw side question readonly 旁路 提问 只读', icon: MessageCircle },
  { kind: 'command', id: 'new', slug: '/new', label: '新建对话', keywords: 'new conversation chat session 新建 对话 会话', icon: MessageSquarePlus },
  { kind: 'command', id: 'model', slug: '/model', label: '切换模型', keywords: 'model switch provider reasoning 切换 模型', icon: Cpu },
  { kind: 'command', id: 'focus', slug: '/focus', label: '专注聊天', keywords: 'focus zen hide close sidebar 专注 隐藏 侧栏 右侧面板 工作面板', icon: Maximize2 },
  { kind: 'command', id: 'tasks', slug: '/tasks', label: '打开任务栏', keywords: 'tasks plan work 任务 计划 进度 待处理', icon: ClipboardList },
  { kind: 'command', id: 'files', slug: '/files', label: '浏览工作区文件', keywords: 'files explorer tree workspace 文件 目录 工作区 代码', icon: FolderTree },
  { kind: 'command', id: 'team', slug: '/team', label: '调整团队', keywords: 'team agents mode 团队 主控 执行者 模式', icon: Users },
  { kind: 'command', id: 'export', slug: '/export', label: '导出对话 Markdown', keywords: 'export markdown md save download 导出 下载 对话记录', icon: Download },
  { kind: 'command', id: 'clear', slug: '/clear', label: '清空草稿', keywords: 'clear reset draft 清空 清除 草稿 输入框', icon: Eraser },
];

const NATIVE_COMMAND_ALIASES: Record<string, string> = {
  compact: 'compact compress 压缩 上下文 精简 整理 记忆',
  compress: 'compress compact 压缩 上下文 qwen',
  review: 'review 审查 代码 评审 diff branch',
  'security-review': 'security review 安全 审计 审查',
  init: 'init 初始化 claude.md agents.md 项目说明',
  context: 'context 上下文 窗口 占用 token',
  cost: 'cost 费用 花费 token 用量 统计',
  doctor: 'doctor 诊断 环境 检查 配置',
  status: 'status 状态 会话',
  memory: 'memory 记忆',
  help: 'help 帮助 命令',
};

/**
 * Detects an active `/` token at the start of the composer or immediately after whitespace.
 * A second `/` (e.g. `/usr/bin`) ends the slash command query so file paths are never intercepted.
 */
export function slashQuery(text: string, caret: number | null): { start: number; query: string } | null {
  if (caret === null || caret <= 0) return null;
  const from = Math.max(0, caret - QUERY_LIMIT - 1);
  const before = text.slice(from, caret);
  const index = before.lastIndexOf('/');
  if (index < 0) return null;
  const start = from + index;
  if (start > 0 && !/\s/.test(text[start - 1])) return null;
  const query = text.slice(start + 1, caret);
  if (query.length > QUERY_LIMIT || /[\s/]/.test(query)) return null;
  return { start, query };
}

export function stripSlashToken(text: string, range: { start: number; end: number }): { text: string; caret: number } {
  const before = text.slice(0, range.start);
  const after = text.slice(range.end);
  const next = `${before}${after}`;
  return { text: next, caret: before.length };
}

export function insertSlashCommand(
  text: string,
  range: { start: number; end: number },
  commandName: string,
): { text: string; caret: number } {
  const before = text.slice(0, range.start);
  const after = text.slice(range.end);
  const needsSpace = !after.startsWith(' ') && !after.startsWith('\n');
  const inserted = `/${commandName}${needsSpace ? ' ' : ''}`;
  const next = `${before}${inserted}${after}`;
  return { text: next, caret: before.length + inserted.length };
}

export function buildSlashItems(
  query: string,
  resources: readonly ResourceView[] | null,
  disabledCommands?: Partial<Record<SlashQuickCommandId, boolean>>,
  includeBrowse = true,
  nativeCommands?: readonly NativeSlashCommand[],
): SlashCommandItem[] {
  const needle = query.trim().toLocaleLowerCase();
  const nativeItems: SlashCommandItem[] = (nativeCommands ?? [])
    .filter(command => {
      if (!needle) return true;
      const aliases = NATIVE_COMMAND_ALIASES[command.name.toLocaleLowerCase()] ?? '';
      return `/${command.name} ${command.description} ${command.argument_hint ?? ''} ${aliases}`
        .toLocaleLowerCase()
        .includes(needle);
    })
    .map(command => ({
      kind: 'native',
      id: `native:${command.name}`,
      command,
    }));
  const commands = SLASH_QUICK_COMMANDS.filter(command => {
    if (disabledCommands?.[command.id]) return false;
    if (!needle) return true;
    return `${command.slug} ${command.label} ${command.keywords}`.toLocaleLowerCase().includes(needle);
  });
  const matchedResources: SlashCommandItem[] = (resources ?? [])
    .filter(resource => !resource.skill_import?.held && libraryResourceMatches(resource, query))
    .slice(0, INLINE_RESOURCE_LIMIT)
    .map(resource => ({
      kind: 'resource',
      id: `resource:${resource.resource_id}`,
      resource,
      selection: selectLibraryResource(resource),
    }));
  const items: SlashCommandItem[] = [...nativeItems, ...commands, ...matchedResources];
  if (includeBrowse) items.push({ kind: 'browse', id: 'open-resource-library' });
  return items;
}

/**
 * Non-modal `/` slash command & resource popover anchored directly above `.composer-input-wrap`.
 * Never steals textarea focus; keyboard state is driven via `aria-activedescendant`.
 */
export default function SlashCommandMenu({
  id,
  query,
  items,
  active,
  status,
  runtimeLabel,
  onPick,
  onActive,
}: {
  id: string;
  query: string;
  items: readonly SlashCommandItem[];
  active: number;
  status: 'idle' | 'loading' | 'ready' | 'error';
  runtimeLabel?: string;
  onPick: (item: SlashCommandItem) => void;
  onActive: (index: number) => void;
}) {
  const listRef = useRef<HTMLUListElement>(null);
  useEffect(() => {
    const node = listRef.current?.querySelector<HTMLElement>('[aria-selected="true"]');
    node?.scrollIntoView?.({ block: 'nearest' });
  }, [active, items.length]);

  const nativeEntries = items.flatMap((item, index) => item.kind === 'native' ? [{ item, index }] : []);
  const commandEntries = items.flatMap((item, index) => item.kind === 'command' ? [{ item, index }] : []);
  const resourceEntries = items.flatMap((item, index) => item.kind === 'resource' ? [{ item, index }] : []);
  const browseEntry = items.map((item, index) => ({ item, index })).find(entry => entry.item.kind === 'browse');

  return <div className="slash-command-menu" role="region" aria-label="快捷命令">
    <ul ref={listRef} role="listbox" id={`${id}-slash-list`} className="slash-command-list" aria-label="命令与资源">
      {nativeEntries.length > 0 && <li role="presentation" className="slash-command-heading">
        {runtimeLabel ? `${runtimeLabel} 原生命令` : 'Agent 原生命令'}
      </li>}
      {nativeEntries.map(({ item, index }) => {
        const selected = index === active;
        const { command } = item;
        const isSkill = command.kind === 'skill';
        return <li
          key={item.id}
          role="option"
          id={`${id}-slash-${index}`}
          aria-selected={selected}
          className={`slash-command-option${selected ? ' active' : ''}`}
          onMouseDown={event => event.preventDefault()}
          onMouseEnter={() => onActive(index)}
          onClick={() => onPick(item)}
        >
          <span className="slash-command-icon" aria-hidden="true">
            {isSkill ? <Sparkles size={14} strokeWidth={1.75}/> : <Terminal size={14} strokeWidth={1.75}/>}
          </span>
          <span className="slash-command-copy">
            <span className="slash-command-title-row">
              <strong title={`/${command.name}`}>/{command.name}</strong>
              {command.argument_hint && <span className="slash-command-hint">{command.argument_hint}</span>}
            </span>
            {command.description && <small title={command.description}>{command.description}</small>}
          </span>
          {isSkill && <span className="slash-command-badge">技能</span>}
        </li>;
      })}

      {commandEntries.length > 0 && <li role="presentation" className="slash-command-heading">工作台快捷命令</li>}
      {commandEntries.map(({ item, index }) => {
        const Icon = item.icon;
        const selected = index === active;
        return <li
          key={item.id}
          role="option"
          id={`${id}-slash-${index}`}
          aria-selected={selected}
          className={`slash-command-option${selected ? ' active' : ''}`}
          onMouseDown={event => event.preventDefault()}
          onMouseEnter={() => onActive(index)}
          onClick={() => onPick(item)}
        >
          <span className="slash-command-icon" aria-hidden="true"><Icon size={14} strokeWidth={1.75}/></span>
          <span className="slash-command-copy">
            <strong>{item.label}</strong>
          </span>
          <kbd className="slash-command-slug">{item.slug}</kbd>
        </li>;
      })}

      {(resourceEntries.length > 0 || status === 'loading' || status === 'error') && <li role="presentation" className="slash-command-heading">
        <span>资源</span>
        {status === 'loading' && <LoaderCircle size={12} strokeWidth={1.75} className="spin" aria-hidden/>}
      </li>}
      {resourceEntries.map(({ item, index }) => {
        const selected = index === active;
        const def = item.resource.definition;
        const summary = librarySummary(item.resource);
        return <li
          key={item.id}
          role="option"
          id={`${id}-slash-${index}`}
          aria-selected={selected}
          className={`slash-command-option${selected ? ' active' : ''}`}
          onMouseDown={event => event.preventDefault()}
          onMouseEnter={() => onActive(index)}
          onClick={() => onPick(item)}
        >
          <span className="slash-command-icon" aria-hidden="true"><ResourceIcon kind={def.kind} size={14}/></span>
          <span className="slash-command-copy">
            <strong title={def.name}>{def.name}</strong>
            {summary && <small title={summary}>{summary}</small>}
          </span>
          <span className="slash-command-badge">{RESOURCE_LABELS[def.kind]}</span>
        </li>;
      })}
      {status === 'error' && !resourceEntries.length && <li role="presentation" className="slash-command-empty">资源没有载入。</li>}
      {!nativeEntries.length && !commandEntries.length && !resourceEntries.length && status !== 'loading' && status !== 'error' && (
        <li role="presentation" className="slash-command-empty">没有匹配「/{query}」的命令或资源。</li>
      )}

      {browseEntry && <li
        key={browseEntry.item.id}
        role="option"
        id={`${id}-slash-${browseEntry.index}`}
        aria-selected={browseEntry.index === active}
        className={`slash-command-option slash-command-browse${browseEntry.index === active ? ' active' : ''}`}
        onMouseDown={event => event.preventDefault()}
        onMouseEnter={() => onActive(browseEntry.index)}
        onClick={() => onPick(browseEntry.item)}
      >
        <span className="slash-command-icon" aria-hidden="true"><Library size={14} strokeWidth={1.75}/></span>
        <span className="slash-command-copy">
          <strong>打开资源库</strong>
        </span>
      </li>}
    </ul>
    <footer className="slash-command-footer" aria-hidden="true">
      <span>↑↓ 选择</span>
      <span>Enter / Tab 应用</span>
      <span>Esc 关闭</span>
    </footer>
    <span className="sr-only" aria-live="polite">{items.length ? `${items.length} 个可选项，↑↓ 选择，Enter 或 Tab 应用，Esc 关闭` : '无匹配项'}</span>
  </div>;
}
