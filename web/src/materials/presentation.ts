import Papa from 'papaparse';
import { safeExternalUrl } from '../chat/ChatMessage';
import { instanceName } from '../chat/labels';
import type { AgentInstance } from '../chat/types';
import type { MaterialAuthor, MaterialInput, MaterialRef, MaterialView, MaterialWrite } from './types';

export const MATERIAL_CATEGORIES = ['目标', '计划', '决定', '项目约定', '证据', '实验记录', '实验台账', '结果', '其他'];
export const KIND_LABEL = { markdown: '过程记录', workspace_file: '文件成果', external_link: '外部资料' } as const;
const CATEGORY_LABELS: Record<string, string> = { goal: '目标', plan: '计划', decision: '决定', project_convention: '项目约定', evidence: '证据', experiment: '实验记录', experiment_ledger: '实验台账', 实验: '实验记录', result: '结果', report: '报告', dataset: '数据集', other: '其他' };
/** Display aliases only. Custom categories and the stored/API value remain unchanged. */
export function materialCategoryLabel(category: string) { return CATEGORY_LABELS[category] ?? category; }
export function isProjectConvention(category: string) { return category === '项目约定' || category === 'project_convention'; }
export const CONVENTION_START = '## 适用事项\n\n\n## 工作约定\n\n\n## 依据与来源\n\n';
export const TEXT_PREVIEW_BYTES = 2 * 1024 * 1024;
export const AUTOMATIC_PREVIEW_BYTES = 16 * 1024 * 1024;
export const CSV_PREVIEW_ROWS = 200;

export function materialKey(value: MaterialRef) { return `${value.material_id}:${value.version}`; }
export function materialRef(value: MaterialRef): MaterialRef { return { material_id: value.material_id, version: value.version }; }

export function materialSourceSummary(source: MaterialView['shared_source']): string | null {
  return source ? `来自「${source.conversation_name}」· 源版本 v${source.version}` : null;
}

export function formatBytes(value: string): string {
  if (!/^\d+$/.test(value)) return '大小未知';
  const bytes = BigInt(value); const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
  let divisor = 1n; let index = 0;
  while (bytes >= divisor * 1024n && index < units.length - 1) { divisor *= 1024n; index++; }
  if (!index) return `${bytes} B`;
  const tenths = (bytes * 10n + divisor / 2n) / divisor;
  return `${tenths / 10n}${tenths % 10n ? `.${tenths % 10n}` : ''} ${units[index]}`;
}

export function formatMaterialTime(value: string): string {
  if (!/^\d+$/.test(value)) return '时间未记录';
  const date = new Date(Number(value));
  if (Number.isNaN(date.getTime())) return '时间未记录';
  return new Intl.DateTimeFormat('zh-CN', { year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false }).format(date);
}

export function materialAuthor(value: MaterialView, instances: AgentInstance[] = []): string {
  return materialAuthorLabel(value.author, instances);
}

export function materialAuthorLabel(author: MaterialAuthor, instances: AgentInstance[] = []): string {
  if (author.role === 'user') return '用户';
  const name = instanceName(instances, author.instance_id, '');
  return `${author.role === 'coordinator' ? '项目助手' : '协作助手'}${name ? ` · ${name}` : ''}`;
}

export function inputState(value: MaterialInput): { label: string; tone: 'success' | 'info' | 'neutral' } {
  if (value.adopted_turn_id) return { label: '已明确采用', tone: 'success' };
  if (value.delivered_turn_id) return { label: '已送达', tone: 'info' };
  return { label: '等待送达', tone: 'neutral' };
}

export function textPresentation(value: MaterialView): 'markdown' | 'csv' | 'text' {
  const media = value.content.media_type.toLowerCase().split(';', 1)[0];
  if (value.kind === 'markdown' || media === 'text/markdown') return 'markdown';
  if (media === 'text/csv' || media === 'text/tab-separated-values') return 'csv';
  return 'text';
}

export function downloadName(value: MaterialView): string {
  const original = value.content.file_name ?? `${value.title}${value.kind === 'markdown' ? '.md' : ''}`;
  const clean = original.replace(/[\x00-\x1f<>:"/\\|?*]/g, '_').trim().replace(/[. ]+$/, '') || 'material';
  const dot = clean.lastIndexOf('.');
  return dot > 0 ? `${clean.slice(0, dot)}.v${value.version}${clean.slice(dot)}` : `${clean}.v${value.version}`;
}

/** Uses a mature CSV parser, preserving quoted commas, newlines, empty cells and literal formula text. */
export function parseResultTable(text: string, mediaType: string, truncated = false) {
  const parsed = Papa.parse<string[]>(text, {
    delimiter: mediaType.toLowerCase().startsWith('text/tab-separated-values') ? '\t' : '',
    skipEmptyLines: 'greedy', preview: CSV_PREVIEW_ROWS + 2,
  });
  const [header = [], ...body] = parsed.data;
  const errors = parsed.errors.filter(error => error.code !== 'UndetectableDelimiter');
  const columnCount = Math.max(header.length, ...body.map(row => row.length), 0);
  return {
    header, rows: body.slice(0, CSV_PREVIEW_ROWS), columnCount,
    more: truncated || body.length > CSV_PREVIEW_ROWS || parsed.meta.truncated,
    error: errors.length ? '部分 CSV 行无法完整解析，请下载原文件核对。' : null,
  };
}

export type MaterialWriteField = 'title' | 'category' | 'tags' | 'body' | 'changeNote';
export type MaterialWriteIssue = { field: MaterialWriteField; message: string };

export function materialWriteIssue(value: Omit<MaterialWrite, 'command_id'>): MaterialWriteIssue | null {
  if (!value.title.trim()) return { field: 'title', message: '请为这份资料填写标题。' };
  if (Array.from(value.title).length > 200) return { field: 'title', message: '标题最多 200 个字符。' };
  if (!value.category.trim()) return { field: 'category', message: '请填写类别，也可以使用“其他”。' };
  if (Array.from(value.category).length > 80) return { field: 'category', message: '类别最多 80 个字符。' };
  if (value.tags.length > 32) return { field: 'tags', message: '最多添加 32 个标签。' };
  if (new TextEncoder().encode(value.change_note).length > 4096) return { field: 'changeNote', message: '变更说明不能超过 4 KiB。' };
  if (value.content.kind === 'markdown') {
    if (!value.content.text.trim()) return { field: 'body', message: '请写下要保存的内容。' };
    if (new TextEncoder().encode(value.content.text).length > 65536) return { field: 'body', message: '记录正文超过 64 KiB，请改为登记工作区文件。' };
  } else if (value.content.kind === 'workspace_file') {
    if (!value.content.path.trim()) return { field: 'body', message: '请填写工作区内的文件相对路径。' };
  } else if (!safeExternalUrl(value.content.url)) return { field: 'body', message: '请填写不含登录信息的 HTTP 或 HTTPS 链接。' };
  return null;
}

export function materialWriteError(value: Omit<MaterialWrite, 'command_id'>): string | null {
  return materialWriteIssue(value)?.message ?? null;
}
