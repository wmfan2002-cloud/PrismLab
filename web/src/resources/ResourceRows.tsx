import { FileText, Plug, Sparkles } from 'lucide-react';
import type { ObservedResource, ResourceKind, ResourceView } from './types';

export const RESOURCE_LABELS = { prompt: '提示词', mcp: 'MCP', skill: 'Skills' };
export function ResourceIcon({ kind, size = 16 }: { kind: ResourceKind; size?: number }) {
  return kind === 'prompt' ? <FileText size={size} aria-hidden/> : kind === 'mcp' ? <Plug size={size} aria-hidden/> : <Sparkles size={size} aria-hidden/>;
}
export function observationLabel(resource: ObservedResource) {
  return { ready: '曾报告就绪', starting: '曾报告启动中', failed: '启动失败记录', cancelled: '已取消记录', listed: '已列入命令目录' }[resource.state];
}
export function librarySummary(resource: ResourceView) {
  const value = resource.definition;
  const summary = (value.description || (value.kind === 'prompt' ? value.body : value.kind === 'skill' ? `${value.files.length} 个文本文件` : value.transport === 'stdio' ? value.command : value.url) || '').replace(/\s+/g, ' ').trim();
  return summary.length > 180 ? `${summary.slice(0, 180)}…` : summary;
}

