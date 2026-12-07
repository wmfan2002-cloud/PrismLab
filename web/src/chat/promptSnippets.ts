import type { PromptHistoryEntry } from './PromptHistoryPopover';

export type { PromptHistoryEntry };

export const PROMPT_SNIPPETS_STORAGE_KEY = 'prismlab:prompt-snippets';
export const PROMPT_HISTORY_STORAGE_KEY = 'prismlab:prompt-history';
export const PROMPT_HISTORY_LIMIT = 30;
const PROMPT_HISTORY_MAX_SCOPES = 60;
const COMPOSER_MAX_LENGTH = 16000;

export const PROMPT_SNIPPET_CATEGORIES = [
  '调研与拆解',
  '代码与复现',
  '实验与分析',
  '画图与审查',
] as const;

export type PromptSnippetCategory = (typeof PROMPT_SNIPPET_CATEGORIES)[number];

export const CUSTOM_SNIPPET_CATEGORIES = [...PROMPT_SNIPPET_CATEGORIES, '自定义'] as const;

export type PromptSnippetSource = 'builtin' | 'custom';

export type PromptSnippet = {
  id: string;
  title: string;
  category: string;
  body: string;
  source: PromptSnippetSource;
  createdAt?: number;
};

export type SaveCustomSnippetInput = {
  title: string;
  category: string;
  body: string;
};

export type SnippetInsertionResult = {
  text: string;
  selectionStart: number;
  selectionEnd: number;
  hasPlaceholder: boolean;
};

/**
 * Curated built-in research and engineering templates.
 * Every template includes explicit `{{占位符}}` tokens so the composer can select the first slot immediately on insert.
 */
export const BUILTIN_PROMPT_SNIPPETS: readonly PromptSnippet[] = [
  {
    id: 'builtin-decompose-plan',
    title: '拆解目标并并行分工',
    category: '调研与拆解',
    body: '请先了解当前工作区与已有材料，围绕「{{研究或开发目标}}」拆解可并行的子任务，明确每项任务的负责人、输入依赖、交付产物与验收标准，安排协作助手分头推进后汇总给我。',
    source: 'builtin',
  },
  {
    id: 'builtin-route-compare',
    title: '技术路线与方案对比',
    category: '调研与拆解',
    body: '请针对「{{待解决的问题}}」对比 {{方案A 与 方案B}} 等候选路线：梳理各自核心假设、适用边界、实现成本与主要风险，形成结构化对比表并给出推荐优先验证路径与依据。',
    source: 'builtin',
  },
  {
    id: 'builtin-code-reproduce',
    title: '代码定位与最小改动实现',
    category: '代码与复现',
    body: '请先定位「{{模块或文件路径}}」中与「{{需求或问题现象}}」相关的实现，给出最小改动方案并完成编码；随后运行「{{验证命令}}」核对结果，回报改动清单与真实输出证据。',
    source: 'builtin',
  },
  {
    id: 'builtin-browser-inspect',
    title: '内置浏览器页面巡检',
    category: '代码与复现',
    body: '请使用内置浏览器工具（`lab_browser_*`）打开「{{目标页面URL，如 http://127.0.0.1:5173}}」，依次检查「{{关键交互或视觉验收项}}」：核对布局对齐、控制台报错与网络请求状态，回报复现路径与关键截图。',
    source: 'builtin',
  },
  {
    id: 'builtin-ablation-plan',
    title: '对照与消融实验设计',
    category: '实验与分析',
    body: '请为「{{实验主题}}」设计对照与消融实验：固定随机种子与评测集「{{数据集或基准}}」，明确基线配置、单因素变量、核心指标「{{评测指标}}」与异常排查预案，完成后汇总指标对比表。',
    source: 'builtin',
  },
  {
    id: 'builtin-error-analysis',
    title: '实验结果归因与误差分析',
    category: '实验与分析',
    body: '请结合「{{实验日志或结果路径}}」深入分析「{{异常指标或典型失败样本}}」：区分数据质量、代码实现与模型/超参因素，给出可验证的根因假设以及下一轮最小改进实验建议。',
    source: 'builtin',
  },
  {
    id: 'builtin-drawio-diagram',
    title: '绘制 Draw.io 架构/流程图',
    category: '画图与审查',
    body: '请使用内置画板工具 `lab_diagram_write` 在「{{图表路径，如 diagrams/architecture.drawio}}」绘制「{{架构图或流程图主题}}」：分层组织核心模块与关键数据流，保持布局舒展、标注简洁，方便我在右侧画板直接查看和微调。',
    source: 'builtin',
  },
  {
    id: 'builtin-critical-review',
    title: '独立代码与结论审查',
    category: '画图与审查',
    body: '请作为独立审查者审视「{{待审查改动或结论范围}}」：重点排查边界条件、状态一致性、安全与性能隐患以及证据充分性，按严重程度（高/中/低）列出具体位置、触发条件与可执行修复建议。',
    source: 'builtin',
  },
];

const PLACEHOLDER_RE = /\{\{[^{}\r\n]+\}\}/;

function readStorage(): Storage | null {
  try {
    if (typeof window === 'undefined' || !window.localStorage) return null;
    return window.localStorage;
  } catch {
    return null;
  }
}

function isCustomSnippetRecord(value: unknown): value is PromptSnippet {
  if (!value || typeof value !== 'object') return false;
  const candidate = value as Record<string, unknown>;
  return (
    typeof candidate.id === 'string' &&
    candidate.id.trim().length > 0 &&
    typeof candidate.title === 'string' &&
    candidate.title.trim().length > 0 &&
    typeof candidate.category === 'string' &&
    candidate.category.trim().length > 0 &&
    typeof candidate.body === 'string' &&
    candidate.body.trim().length > 0
  );
}

/** Loads user-defined templates from localStorage (newest first). Never throws on malformed or unavailable storage. */
export function loadCustomSnippets(): PromptSnippet[] {
  const storage = readStorage();
  if (!storage) return [];
  try {
    const raw = storage.getItem(PROMPT_SNIPPETS_STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(isCustomSnippetRecord)
      .map(item => ({
        id: item.id,
        title: item.title.trim(),
        category: item.category.trim(),
        body: item.body,
        source: 'custom' as const,
        ...(typeof item.createdAt === 'number' && Number.isFinite(item.createdAt) ? { createdAt: item.createdAt } : {}),
      }));
  } catch {
    return [];
  }
}

function writeCustomSnippets(items: readonly PromptSnippet[]): void {
  const storage = readStorage();
  if (!storage) return;
  try {
    storage.setItem(PROMPT_SNIPPETS_STORAGE_KEY, JSON.stringify(items));
  } catch {
    // Ignore storage quota / private-mode write failures cleanly.
  }
}

function generateSnippetId(): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return `custom-${crypto.randomUUID()}`;
    }
  } catch {
    // Fallback below.
  }
  return `custom-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

/** Creates and persists a custom snippet in localStorage, prepending it to the user's saved list. */
export function saveCustomSnippet(input: SaveCustomSnippetInput): PromptSnippet {
  const body = input.body.trim();
  const title = input.title.trim() || body.split(/\r?\n/)[0].slice(0, 24) || '未命名模板';
  const category = input.category.trim() || '自定义';
  const created: PromptSnippet = {
    id: generateSnippetId(),
    title,
    category,
    body,
    source: 'custom',
    createdAt: Date.now(),
  };
  const next = [created, ...loadCustomSnippets()];
  writeCustomSnippets(next);
  return created;
}

/** Deletes a custom snippet by id and returns the updated custom list. */
export function deleteCustomSnippet(id: string): PromptSnippet[] {
  const next = loadCustomSnippets().filter(item => item.id !== id);
  writeCustomSnippets(next);
  return next;
}

type StoredPromptHistoryItem = string | {
  id?: string;
  text: string;
  timestampMs?: number;
  conversationId?: string;
  conversationName?: string;
};

type PromptHistoryMap = Record<string, PromptHistoryEntry[]>;

function normalizeScopeKey(scopeKey: string): string {
  const trimmed = scopeKey.trim();
  return trimmed.length > 0 ? trimmed : 'default';
}

function generateHistoryId(): string {
  try {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return `hist-${crypto.randomUUID()}`;
    }
  } catch {
    // Fallback below.
  }
  return `hist-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

function normalizeHistoryItem(item: unknown, scopeKey: string, index: number): PromptHistoryEntry | null {
  if (typeof item === 'string') {
    const trimmed = item.trim();
    if (!trimmed) return null;
    return {
      id: `legacy:${scopeKey}:${index}`,
      text: trimmed,
      timestampMs: 0,
    };
  }
  if (!item || typeof item !== 'object') return null;
  const record = item as StoredPromptHistoryItem;
  if (typeof record === 'string' || typeof record.text !== 'string') return null;
  const trimmed = record.text.trim();
  if (!trimmed) return null;
  const id = typeof record.id === 'string' && record.id.trim().length > 0
    ? record.id.trim()
    : `legacy:${scopeKey}:${index}`;
  const timestampMs = typeof record.timestampMs === 'number' && Number.isFinite(record.timestampMs) && record.timestampMs > 0
    ? record.timestampMs
    : 0;
  return {
    id,
    text: trimmed,
    timestampMs,
    ...(typeof record.conversationId === 'string' && record.conversationId ? { conversationId: record.conversationId } : {}),
    ...(typeof record.conversationName === 'string' && record.conversationName ? { conversationName: record.conversationName } : {}),
  };
}

function readHistoryMap(): PromptHistoryMap {
  const storage = readStorage();
  if (!storage) return {};
  try {
    const raw = storage.getItem(PROMPT_HISTORY_STORAGE_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const clean: PromptHistoryMap = {};
    for (const [key, list] of Object.entries(parsed as Record<string, unknown>)) {
      if (!Array.isArray(list)) continue;
      const entries: PromptHistoryEntry[] = [];
      for (let i = 0; i < list.length && entries.length < PROMPT_HISTORY_LIMIT; i++) {
        const entry = normalizeHistoryItem(list[i], key, i);
        if (entry) entries.push(entry);
      }
      if (entries.length > 0) clean[key] = entries;
    }
    return clean;
  } catch {
    return {};
  }
}

function writeHistoryMap(map: PromptHistoryMap): void {
  const storage = readStorage();
  if (!storage) return;
  try {
    const keys = Object.keys(map);
    const bounded: PromptHistoryMap = {};
    // Keep the most recently updated scopes at the end of insertion order when trimming.
    for (const key of keys.slice(-PROMPT_HISTORY_MAX_SCOPES)) {
      if (map[key]?.length) bounded[key] = map[key];
    }
    storage.setItem(PROMPT_HISTORY_STORAGE_KEY, JSON.stringify(bounded));
  } catch {
    // Ignore storage quota / private-mode write failures cleanly.
  }
}

/**
 * Loads structured sent prompt history for a conversation scope in newest-first order.
 */
export function loadPromptHistoryEntries(scopeKey: string): PromptHistoryEntry[] {
  const key = normalizeScopeKey(scopeKey);
  const map = readHistoryMap();
  return map[key] ? map[key].map(entry => ({ ...entry })) : [];
}

/**
 * Loads aggregated prompt history entries across all conversations belonging to `projectId` (newest-first).
 */
export function loadProjectPromptHistoryEntries(projectId: string): PromptHistoryEntry[] {
  const prefix = `${projectId.trim()}:`;
  if (prefix === ':') return [];
  const map = readHistoryMap();
  const merged: PromptHistoryEntry[] = [];
  for (const [key, entries] of Object.entries(map)) {
    if (!key.startsWith(prefix)) continue;
    const convId = key.slice(prefix.length);
    for (const entry of entries) {
      merged.push({
        ...entry,
        ...(convId && !entry.conversationId ? { conversationId: convId } : {}),
      });
    }
  }
  merged.sort((left, right) => right.timestampMs - left.timestampMs);
  return merged.slice(0, PROMPT_HISTORY_LIMIT * 2);
}

/**
 * Loads sent prompt history texts for a conversation scope in newest-first order (index 0 is most recent).
 */
export function loadPromptHistory(scopeKey: string): string[] {
  return loadPromptHistoryEntries(scopeKey).map(entry => entry.text);
}

/**
 * Records a sent prompt for the given conversation scope (newest-first, max 30 entries per scope).
 * Consecutive identical prompts are deduplicated so pressing ArrowUp never repeats the same item twice in a row.
 */
export function recordPromptHistory(
  scopeKey: string,
  text: string,
  meta?: { conversationId?: string; conversationName?: string },
): string[] {
  const entryText = text.trim();
  const key = normalizeScopeKey(scopeKey);
  const map = readHistoryMap();
  const existing = map[key] ?? [];
  if (!entryText) return existing.map(item => item.text);

  const now = Date.now();
  const next: PromptHistoryEntry[] = existing[0]?.text === entryText
    ? [{
        ...existing[0],
        timestampMs: now,
        ...(meta?.conversationId ? { conversationId: meta.conversationId } : {}),
        ...(meta?.conversationName ? { conversationName: meta.conversationName } : {}),
      }, ...existing.slice(1)]
    : [{
        id: generateHistoryId(),
        text: entryText,
        timestampMs: now,
        ...(meta?.conversationId ? { conversationId: meta.conversationId } : {}),
        ...(meta?.conversationName ? { conversationName: meta.conversationName } : {}),
      }, ...existing].slice(0, PROMPT_HISTORY_LIMIT);

  // Refresh key insertion order for bounded LRU eviction across many conversations.
  delete map[key];
  map[key] = next;
  writeHistoryMap(map);
  return next.map(item => item.text);
}

/** Deletes a single prompt history entry by id from the current scope (or across all scopes for `projectId`). */
export function deletePromptHistoryEntry(scopeKey: string, entryId: string, projectId?: string): PromptHistoryEntry[] {
  const map = readHistoryMap();
  if (projectId) {
    const prefix = `${projectId.trim()}:`;
    for (const key of Object.keys(map)) {
      if (!key.startsWith(prefix)) continue;
      const filtered = map[key].filter(entry => entry.id !== entryId);
      if (filtered.length > 0) map[key] = filtered;
      else delete map[key];
    }
    writeHistoryMap(map);
    return loadProjectPromptHistoryEntries(projectId);
  }
  const key = normalizeScopeKey(scopeKey);
  const existing = map[key] ?? [];
  const filtered = existing.filter(entry => entry.id !== entryId);
  if (filtered.length > 0) map[key] = filtered;
  else delete map[key];
  writeHistoryMap(map);
  return filtered;
}

/** Clears prompt history for a conversation scope, or for all conversations in `projectId`. */
export function clearPromptHistory(scopeKey: string, projectId?: string): void {
  const map = readHistoryMap();
  if (projectId) {
    const prefix = `${projectId.trim()}:`;
    for (const key of Object.keys(map)) {
      if (key.startsWith(prefix)) delete map[key];
    }
    writeHistoryMap(map);
    return;
  }
  const key = normalizeScopeKey(scopeKey);
  delete map[key];
  writeHistoryMap(map);
}

/** Finds the first `{{...}}` placeholder range in `text` starting at `fromOffset`. */
export function findFirstPlaceholder(text: string, fromOffset = 0): { start: number; end: number } | null {
  const slice = fromOffset > 0 ? text.slice(fromOffset) : text;
  const match = PLACEHOLDER_RE.exec(slice);
  if (!match) return null;
  const start = fromOffset + match.index;
  return { start, end: start + match[0].length };
}

/**
 * Computes the next composer text and caret/selection range when inserting a template.
 * Replaces empty drafts, appends after a blank line when non-empty, and selects the first `{{...}}` placeholder
 * inside the inserted snippet so the user can type immediately.
 */
export function buildSnippetInsertion(
  currentText: string,
  snippetBody: string,
  maxLength = COMPOSER_MAX_LENGTH,
): SnippetInsertionResult {
  const body = snippetBody.trim();
  if (!body) {
    const end = Math.min(currentText.length, maxLength);
    return { text: currentText.slice(0, maxLength), selectionStart: end, selectionEnd: end, hasPlaceholder: false };
  }
  const hasExisting = currentText.trim().length > 0;
  const prefix = hasExisting ? `${currentText.replace(/\s+$/, '')}\n\n` : '';
  const combined = `${prefix}${body}`;
  const text = combined.length > maxLength ? combined.slice(0, maxLength) : combined;
  const placeholder = findFirstPlaceholder(text, prefix.length);
  if (placeholder) {
    return {
      text,
      selectionStart: placeholder.start,
      selectionEnd: placeholder.end,
      hasPlaceholder: true,
    };
  }
  return {
    text,
    selectionStart: text.length,
    selectionEnd: text.length,
    hasPlaceholder: false,
  };
}
