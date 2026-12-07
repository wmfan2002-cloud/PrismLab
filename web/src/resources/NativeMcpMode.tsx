import { useEffect, useId, useMemo, useState } from 'react';
import { BookOpen, ChevronDown, Plug } from 'lucide-react';
import { ApiClient, newId } from '../api';
import { Button } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import type { LocalResource, ResourceRouting, ResourceView } from './types';
import { readResourceSnapshot } from './resourceReads';
import { notifyResourceRoutingChanged } from './routingClient';
import { useNativeMcpMode, whileBusy } from './useNativeMcpMode';

/** A library identifier made from a local server's name; the suffix keeps two similar names apart. */
const identifier = (name: string, index: number) =>
  `native-${name.toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 60) || 'mcp'}-${index + 1}`;

type Candidate = { local: LocalResource; savedId: string | null };

function computeCandidates(localItems: LocalResource[], savedItems: ResourceView[], mcpAllowed: string[]): Candidate[] {
  // The library tells names apart without regard to case, so the same server configured for two Agents as
  // "Context7" and "context7" is one candidate.
  const savedMcp = new Map(
    savedItems.filter(item => item.definition.kind === 'mcp').map(item => [item.definition.name.toLowerCase(), item.resource_id]),
  );
  const allowed = new Set(mcpAllowed);
  const seen = new Set<string>();
  return localItems
    .filter(item => item.kind === 'mcp' && item.importable && item.state !== 'disabled')
    .flatMap(item => {
      const name = item.name.toLowerCase();
      if (seen.has(name)) return [];
      seen.add(name);
      const savedId = savedMcp.get(name) ?? null;
      return savedId && allowed.has(savedId) ? [] : [{ local: item, savedId }];
    });
}

const MCP_GUIDE_ITEMS = [
  {
    title: '全局按需路由（默认）',
    body: '新会话启动时不自动塞入所有原生 MCP，减少工具污染与上下文消耗；仅当任务需要时经 Lab 代理调用你已允许的 MCP。',
  },
  {
    title: '先添加到资源库，再开启允许',
    body: '内置模板与本机发现的 MCP 不会自动启动；添加到资源库并打开卡片开关后，所有项目和 Agent（Claude / Codex / Antigravity / OpenCode / Pi 等）均可按需调用。',
  },
  {
    title: '凭据私有隔离',
    body: '密钥与 OAuth 令牌保存在本机私有目录，不写入项目、提示词或对话记录。',
  },
] as const;

/**
 * Global MCP routing & default governance card. On-demand is the default: sessions start without the Agent's own
 * full MCP list and call allowed servers through PrismLab when a task needs them.
 */
export default function NativeMcpMode({
  api,
  connected,
  onImported,
  localItems,
  savedResources,
  routing,
  onRoutingChange,
}: {
  api: ApiClient;
  connected: boolean;
  onImported?: () => void;
  localItems?: LocalResource[] | null;
  savedResources?: ResourceView[] | null;
  routing?: ResourceRouting | null;
  onRoutingChange?: (routing: ResourceRouting) => void;
}) {
  const { onDemand, busy, error, choose } = useNativeMcpMode(api, connected);
  const usesParentLocal = localItems !== undefined;
  const usesParentSaved = savedResources !== undefined;
  const usesParentRouting = routing !== undefined;

  const [fetchedLocal, setFetchedLocal] = useState<LocalResource[] | null>(null);
  const [fetchedSaved, setFetchedSaved] = useState<ResourceView[] | null>(null);
  const [fetchedAllowed, setFetchedAllowed] = useState<string[] | null>(null);
  const [round, setRound] = useState(0);
  const [importing, setImporting] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [report, setReport] = useState('');
  const [helpOpen, setHelpOpen] = useState(false);
  const helpId = useId();

  useEffect(() => {
    if (!connected || (usesParentLocal && usesParentSaved && usesParentRouting)) {
      if (!connected) {
        if (!usesParentRouting) setFetchedAllowed(null);
        if (!usesParentLocal) setFetchedLocal(null);
        if (!usesParentSaved) setFetchedSaved(null);
      }
      return;
    }
    let active = true;
    const cancelled = () => !active;
    const tasks: [
      Promise<LocalResource[] | null>,
      Promise<ResourceView[] | null>,
      Promise<string[] | null>,
    ] = [
      usesParentLocal ? Promise.resolve(null) : readResourceSnapshot(() => api.localResources(), cancelled).then(value => value.items),
      usesParentSaved ? Promise.resolve(null) : readResourceSnapshot(() => api.resources(), cancelled).then(value => value.items),
      usesParentRouting ? Promise.resolve(null) : readResourceSnapshot(() => api.resourceRouting(), cancelled).then(value => value.mcp_allowed),
    ];
    void Promise.all(tasks)
      .then(([local, saved, allowed]) => {
        if (!active) return;
        if (!usesParentLocal) setFetchedLocal(local);
        if (!usesParentSaved) setFetchedSaved(saved);
        if (!usesParentRouting) setFetchedAllowed(allowed);
      })
      .catch(() => {
        if (active && !usesParentRouting) setFetchedAllowed(null);
      });
    return () => {
      active = false;
    };
  }, [api, connected, round, usesParentLocal, usesParentSaved, usesParentRouting]);

  const resolvedLocal = usesParentLocal ? localItems : fetchedLocal;
  const resolvedSaved = usesParentSaved ? savedResources : fetchedSaved;
  const resolvedAllowed = usesParentRouting ? (routing?.mcp_allowed ?? null) : fetchedAllowed;

  const localMcpCount = useMemo(
    () => (resolvedLocal ?? []).filter(item => item.kind === 'mcp').length,
    [resolvedLocal],
  );
  const allowedCount = resolvedAllowed?.length ?? 0;

  const candidates = useMemo<Candidate[] | null>(() => {
    if (!onDemand || !resolvedLocal || !resolvedSaved || !resolvedAllowed) return null;
    return computeCandidates(resolvedLocal, resolvedSaved, resolvedAllowed);
  }, [onDemand, resolvedLocal, resolvedSaved, resolvedAllowed]);

  const bringIn = async () => {
    if (!candidates) return;
    setImporting(true);
    setReport('');
    const failed: string[] = [];
    let done = 0;
    let lastRouting: ResourceRouting | null = null;
    for (const [index, { local, savedId }] of candidates.entries()) {
      try {
        let resourceId = savedId;
        if (!resourceId) {
          resourceId = identifier(local.name, index);
          const id = resourceId;
          const preview = await readResourceSnapshot(() =>
            api.previewLocalResource({ local_id: local.local_id, resource_id: id, name: local.name }),
          );
          const command = newId('resource-command');
          await whileBusy(() =>
            api.importLocalResource({ command_id: command, preview_id: preview.preview_id, resource_id: id, confirmed: true }),
          );
        }
        const allowedId = resourceId;
        lastRouting = await whileBusy(() => api.routeResource(allowedId, 'mcp', true));
        done += 1;
      } catch {
        failed.push(local.name);
      }
    }
    setImporting(false);
    setConfirming(false);
    setRound(value => value + 1);
    if (lastRouting) {
      onRoutingChange?.(lastRouting);
      notifyResourceRoutingChanged(lastRouting);
    }
    onImported?.();
    setReport(`已加入按需范围 ${done} 项${failed.length ? `；未能加入：${failed.join('、')}` : ''}。`);
  };

  const unset = onDemand === null;
  const modeLabel = onDemand === false ? '全量加载本机 MCP' : '按需经 Lab 路由';

  return (
    <section className="resource-governance-bar resource-native-mode" aria-label="全局 MCP 路由与默认管控">
      <div className="resource-gov-top">
        <div className="resource-gov-identity">
          <span className="resource-gov-icon" data-kind="mcp" aria-hidden>
            <Plug size={15} />
          </span>
          <div className="resource-gov-title-block">
            <div className="resource-gov-title-row">
              <strong>全局 MCP 路由与默认管控</strong>
              <span className="resource-gov-pill" data-tone={onDemand === false ? 'neutral' : 'live'}>
                {modeLabel}
              </span>
              <span className="resource-gov-pill">
                已允许按需 {allowedCount} 项 · 本机发现 {localMcpCount} 项
              </span>
            </div>
          </div>
        </div>
        <div className="resource-gov-actions">
          <div role="group" aria-label="全局 MCP 加载方式" className="resource-gov-segment resource-native-mode-choice">
            <button
              type="button"
              aria-pressed={onDemand === true}
              disabled={!connected || busy || unset}
              onClick={() => onDemand || choose(true)}
            >
              按需经 Lab 路由<small>推荐</small>
            </button>
            <button
              type="button"
              aria-pressed={onDemand === false}
              disabled={!connected || busy || unset}
              onClick={() => onDemand === false || choose(false)}
            >
              加载本机全部 MCP
            </button>
          </div>
          <button
            type="button"
            className="resource-gov-guide-toggle"
            aria-expanded={helpOpen}
            aria-controls={helpOpen ? helpId : undefined}
            onClick={() => setHelpOpen(open => !open)}
          >
            <BookOpen size={14} aria-hidden />
            <span>使用方法</span>
            <ChevronDown size={13} aria-hidden />
          </button>
        </div>
      </div>

      {onDemand && candidates && candidates.length > 0 && (
        <div className="resource-gov-discovery resource-native-mode-pending">
          <div className="resource-gov-discovery-copy">
            <strong>本机 Agent 已配置 {candidates.length} 个 MCP</strong>
            <span>
              {candidates
                .slice(0, 5)
                .map(item => item.local.name)
                .join('、')}
              {candidates.length > 5 ? ' 等' : ''}
            </span>
          </div>
          {confirming ? (
            <div className="resource-gov-discovery-confirm resource-native-mode-confirm">
              <span>将复制定义（含密钥）至 PrismLab 私有资源库并允许按需调用。</span>
              <Button size="sm" variant="primary" busy={importing} disabled={!connected || importing} onClick={() => void bringIn()}>
                确认导入并允许
              </Button>
              <Button size="sm" variant="quiet" disabled={importing} onClick={() => setConfirming(false)}>
                取消
              </Button>
            </div>
          ) : (
            <Button size="sm" variant="secondary" disabled={!connected} onClick={() => setConfirming(true)}>
              一键导入并允许按需
            </Button>
          )}
        </div>
      )}

      {helpOpen && (
        <div id={helpId} className="resource-gov-guide">
          <ol className="resource-gov-guide-grid">
            {MCP_GUIDE_ITEMS.map((item, index) => (
              <li key={item.title} className="resource-gov-guide-item">
                <span className="resource-gov-guide-step" aria-hidden>
                  {index + 1}
                </span>
                <div>
                  <strong>{item.title}</strong>
                  <p>{item.body}</p>
                </div>
              </li>
            ))}
          </ol>
        </div>
      )}

      {report && (
        <p className="resource-gov-status" role="status">
          {report}
        </p>
      )}
      {error && <ErrorNotice tone="error" compact role="alert" summary="加载方式没有更新，请重试。" detail={error} />}
    </section>
  );
}
