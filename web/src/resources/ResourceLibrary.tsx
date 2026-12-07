import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Plus, RefreshCw, Search, X } from 'lucide-react';
import { ApiClient, asApiError, newId } from '../api';
import { Button, IconButton, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import ResourceEditor from './ResourceEditor';
import SkillImportDialog from './SkillImportDialog';
import LocalResourceImportDialog from './LocalResourceImportDialog';
import LocalResources from './LocalResources';
import BuiltinResources, { type BuiltinCatalogMeta } from './BuiltinResources';
import CuratedResearchCatalog from './CuratedResearchCatalog';
import ResourceGovernanceBar from './ResourceGovernanceBar';
import ResourceCard from './ResourceCard';
import ResourceDetails, { type ResourceDetail } from './ResourceDetails';
import ResourceGrid from './ResourceGrid';
import { librarySummary, observationLabel, RESOURCE_LABELS, ResourceIcon } from './ResourceRows';
import { libraryResourceMatches, resourceMatches, selectLibraryResource, selectObservedResource } from './resourceData';
import { resourceBrowserScope, useResourceBrowser } from './resourceBrowser';
import { readResourceSnapshot } from './resourceReads';
import { notifyResourceRoutingChanged, subscribeResourceRoutingChanged } from './routingClient';
import { useResourceCatalog } from './useResourceCatalog';
import { useResourceMutation } from './useResourceMutation';
import { whileBusy } from './useNativeMcpMode';
import type { McpDraft } from './mcpDraft';
import type {
  BuiltinMcp,
  LocalResource,
  ResourceKind,
  ResourceReceipt,
  ResourceRouting,
  ResourceSelection,
  ResourceStatusFilter,
  ResourceView,
} from './types';

/** A built-in template as an editable draft: required variables become empty rows for the user to fill. */
function templateDraft(template: BuiltinMcp): McpDraft {
  return {
    name: template.name,
    description: template.description,
    transport: template.transport,
    command: template.command ?? '',
    url: template.url ?? '',
    arguments: template.args.join('\n'),
    env: template.env.filter(item => item.required).map(item => ({ name: item.name, value: '' })),
    headers: template.headers.filter(item => item.required).map(item => ({ name: item.name, value: '' })),
    allowPrivateNetwork: false,
  };
}

type SavedEntry =
  | { type: 'saved'; resource: ResourceView }
  | { type: 'pending'; resource: NonNullable<ResourceReceipt['resource']> & { missing: boolean } };

function isSavedResourceEnabled(resource: ResourceView, routing: ResourceRouting | null): boolean {
  if (resource.definition.kind === 'mcp') {
    return routing ? routing.mcp_allowed.includes(resource.resource_id) : false;
  }
  if (resource.definition.kind === 'skill') {
    if (resource.skill_import?.held) return false;
    return routing ? !routing.skills_off.includes(resource.resource_id) : true;
  }
  return true;
}

export default function ResourceLibrary({
  api,
  projectId,
  connected,
  onSelectResource,
  onOpenTask,
}: {
  api: ApiClient;
  projectId?: string;
  connected: boolean;
  onSelectResource?: (selection: ResourceSelection) => { error: string } | void;
  onOpenTask?: (taskId: string, runId: string) => void;
}) {
  const browser = useResourceBrowser();
  const { kind, source, query, localSource } = browser.view;
  const [editing, setEditing] = useState<{ kind: 'prompt' | 'mcp'; resource?: ResourceView; template?: McpDraft } | null>(null);
  const [builtinCounts, setBuiltinCounts] = useState<{ skill: number; mcp: number }>();
  const [builtinMeta, setBuiltinMeta] = useState<BuiltinCatalogMeta | null>(null);
  const [builtinRevision, setBuiltinRevision] = useState(0);
  const [routing, setRouting] = useState<ResourceRouting | null>(null);
  const [routingBusyId, setRoutingBusyId] = useState<string | null>(null);
  const [routingError, setRoutingError] = useState('');
  const [statusFilter, setStatusFilter] = useState<ResourceStatusFilter>('all');
  const [removing, setRemoving] = useState<ResourceView | null>(null);
  const [feedback, setFeedback] = useState('');
  const [lastSaved, setLastSaved] = useState<ResourceReceipt['resource']>(null);
  const [useError, setUseError] = useState('');
  const [skillEditing, setSkillEditing] = useState<ResourceView | 'new' | null>(null);
  const [importing, setImporting] = useState<LocalResource | null>(null);
  const [detail, setDetail] = useState<ResourceDetail | null>(null);
  const [reveal, setReveal] = useState<{ id: string; request: number }>();
  const [curatedOpen, setCuratedOpen] = useState(false);
  const search = useRef<HTMLInputElement>(null);
  const revealSequence = useRef(0);

  const currentSource = kind === 'prompt' ? 'saved' : source;
  const scope = resourceBrowserScope(currentSource, kind, projectId, api.conversationId);
  const filterScope = JSON.stringify([scope, query, currentSource === 'local' ? localSource : null, kind === 'skill' ? statusFilter : null]);
  const offset = browser.offset(scope);
  const rememberOffset = (value: number) => browser.remember(scope, value);
  const catalog = useResourceCatalog(api, projectId, connected, currentSource === 'observed', kind !== 'prompt');
  const canUse = !!projectId && !!onSelectResource;

  useEffect(() => {
    if (!connected) return;
    let active = true;
    void readResourceSnapshot(() => api.resourceRouting(), () => !active)
      .then(value => {
        if (active) setRouting(value);
      })
      .catch(() => {
        /* Routing stays nullable when backend is temporarily unreachable. */
      });
    return () => {
      active = false;
    };
  }, [api, connected, builtinRevision]);

  useEffect(() => {
    return subscribeResourceRoutingChanged(next => {
      if (next) setRouting(next);
      else setBuiltinRevision(v => v + 1);
    });
  }, []);

  const handleRoutingChange = useCallback((next: ResourceRouting | null) => {
    if (next) setRouting(next);
  }, []);

  const reloadCatalog = catalog.reload;
  const refreshAll = useCallback(() => {
    reloadCatalog();
    setBuiltinRevision(v => v + 1);
  }, [reloadCatalog]);

  const toggleSavedRouting = useCallback(
    async (resource: ResourceView, nextEnabled: boolean) => {
      if (resource.definition.kind === 'prompt' || resource.skill_import?.held) return;
      const targetKind = resource.definition.kind === 'mcp' ? 'mcp' : 'skill';
      setRoutingBusyId(resource.resource_id);
      setRoutingError('');
      try {
        const updated = await whileBusy(() => api.routeResource(resource.resource_id, targetKind, nextEnabled));
        setRouting(updated);
        notifyResourceRoutingChanged(updated);
        if (targetKind === 'mcp') setBuiltinRevision(v => v + 1);
      } catch (value) {
        setRoutingError(asApiError(value).message);
      } finally {
        setRoutingBusyId(null);
      }
    },
    [api],
  );

  const saved = useMemo(() => {
    const matched = (catalog.items ?? []).filter(
      item => item.definition.kind === kind && libraryResourceMatches(item, query),
    );
    if (kind !== 'skill' || statusFilter === 'all') return matched;
    return matched.filter(item => {
      const enabled = isSavedResourceEnabled(item, routing);
      return statusFilter === 'enabled' ? enabled : !enabled;
    });
  }, [catalog.items, kind, query, statusFilter, routing]);

  const pending = catalog.pending.filter(item => item.kind === kind && resourceMatches(item.name, '', query));
  const savedEntries: SavedEntry[] = [
    ...pending.map(resource => ({ type: 'pending' as const, resource })),
    ...saved.map(resource => ({ type: 'saved' as const, resource })),
  ];
  const savedReveal = saved.some(resource => resource.resource_id === reveal?.id) ? reveal : undefined;
  const readyToUse =
    lastSaved &&
    catalog.items?.find(item => item.resource_id === lastSaved.resource_id && item.version === lastSaved.version);
  const observed = (catalog.native?.items ?? []).filter(
    item =>
      item.kind === kind &&
      resourceMatches(item.name, `${item.description} ${item.runtime} ${item.taskTitle}`, query),
  );
  const nativeNotices = catalog.native?.notices ?? [];
  const libraryIncomplete = !connected || !!catalog.error;
  const nativeIncomplete = !connected || !!catalog.nativeError || nativeNotices.length > 0;
  const sourceCounts = {
    builtin: kind === 'prompt' ? undefined : builtinCounts?.[kind],
    local: catalog.local?.items.filter(item => item.kind === kind).length,
    saved: catalog.items
      ? catalog.items.filter(item => item.definition.kind === kind).length +
        catalog.pending.filter(item => item.kind === kind && !item.missing).length
      : undefined,
    observed: catalog.native?.items.filter(item => item.kind === kind).length,
  };
  const loading = catalog.loading || catalog.nativeLoading || catalog.localLoading;

  const liveBuiltinSkillEnabled = useMemo(() => {
    if (!builtinMeta) return undefined;
    if (!routing) return builtinMeta.skillEnabled;
    const off = new Set(routing.skills_off);
    return builtinMeta.skillIds.filter(id => !off.has(id)).length;
  }, [builtinMeta, routing]);

  function focusSaved(id: string) {
    setCuratedOpen(false);
    browser.change({ source: 'saved' });
    setReveal({ id, request: ++revealSequence.current });
  }
  function handleSaved(receipt: ResourceReceipt) {
    setEditing(null);
    setSkillEditing(null);
    setImporting(null);
    catalog.acceptReceipt(receipt);
    setBuiltinRevision(value => value + 1);
    if (receipt.resource) {
      setLastSaved(receipt.resource);
      browser.change({ query: '' });
      focusSaved(receipt.resource.resource_id);
      setFeedback(`已保存「${receipt.resource.name}」· v${receipt.resource.version}`);
    }
  }
  function closeEditor(resource?: ResourceView) {
    setEditing(null);
    setSkillEditing(null);
    if (resource) focusSaved(resource.resource_id);
  }
  function edit(resource: ResourceView) {
    setDetail(null);
    if (resource.definition.kind === 'skill') setSkillEditing(resource);
    else setEditing({ kind: resource.definition.kind, resource });
  }
  function removed(receipt: ResourceReceipt) {
    const index = saved.findIndex(item => item.resource_id === removing?.resource_id);
    const next = saved[index + 1] ?? saved[index - 1];
    setLastSaved(null);
    setFeedback(`已移除「${removing?.definition.name}」。`);
    setRemoving(null);
    catalog.acceptReceipt(receipt);
    if (next) focusSaved(next.resource_id);
  }
  function clearSearch() {
    browser.change({ query: '' });
    setReveal(undefined);
    search.current?.focus();
  }
  function useResource(selection: ResourceSelection) {
    if (!canUse) return;
    const result = onSelectResource?.(selection);
    setUseError(result?.error ?? '');
    if (!result?.error) {
      setDetail(null);
      setLastSaved(null);
      setFeedback(
        selection.kind === 'prompt'
          ? `已填入「${selection.title}」。`
          : `已添加「${selection.title}」的使用提议。`,
      );
    }
  }
  function useSaved(resource: ResourceView) {
    if (resource.skill_import?.held) {
      setUseError('');
      setDetail({ source: 'saved', resource });
      return;
    }
    useResource(selectLibraryResource(resource));
  }
  function useDetail() {
    if (detail?.source === 'saved') useSaved(detail.resource);
    else if (detail?.source === 'observed' && projectId) {
      useResource(selectObservedResource(detail.resource, projectId, api.conversationId));
    }
  }
  function changeKind(next: ResourceKind) {
    setCuratedOpen(false);
    if (next === kind) return;
    browser.change({ kind: next, query: '' });
    setStatusFilter('all');
    setFeedback('');
    setUseError('');
    setRoutingError('');
    setReveal(undefined);
  }

  const emptySavedTitle =
    catalog.loading && !catalog.items
      ? '正在读取资源库…'
      : libraryIncomplete
        ? '资源库尚未读全'
        : query.trim()
          ? '没有匹配的资源'
          : kind === 'skill' && statusFilter === 'disabled'
            ? '没有已停用的已保存 Skill'
            : kind === 'skill' && statusFilter === 'enabled'
              ? '没有已启用的已保存 Skill'
              : kind === 'prompt'
                ? '还没有保存的提示词'
                : kind === 'skill'
                  ? '还没有导入的 Skill'
                  : '还没有保存的 MCP';

  const emptySaved = (
    <div className="resource-empty">
      <ResourceIcon kind={kind} size={28} />
      <h3>{emptySavedTitle}</h3>
      {query.trim() && !libraryIncomplete && (
        <Button size="sm" onClick={clearSearch}>
          清空筛选
        </Button>
      )}
    </div>
  );

  return (
    <section
      className="resource-library resource-library-grid"
      data-resource-kind={kind}
      data-resource-source={currentSource}
      aria-label="资源库工作区"
    >
      <h1 className="sr-only">资源库</h1>
      <header className="resource-header-bar">
        <div className="resource-toolbar">
          <nav className="resource-kind-tabs" aria-label="资源类型">
            {(['mcp', 'skill', 'prompt'] as const).map(value => (
              <button
                type="button"
                key={value}
                data-kind={value}
                aria-pressed={kind === value}
                onClick={() => changeKind(value)}
              >
                <ResourceIcon kind={value} size={14} />
                {RESOURCE_LABELS[value]}
              </button>
            ))}
          </nav>
          <div className="resource-search">
            <Search size={16} aria-hidden />
            <input
              ref={search}
              aria-label="搜索资源"
              value={query}
              onChange={event => {
                browser.change({ query: event.target.value });
                setReveal(undefined);
              }}
              placeholder={`搜索${RESOURCE_LABELS[kind]}`}
            />
            {query && <IconButton size="sm" label="清空资源搜索" icon={<X size={16} />} onClick={clearSearch} />}
          </div>
          <div className="resource-toolbar-actions">
            <IconButton
              size="sm"
              label="刷新资源"
              icon={<RefreshCw size={15} />}
              onClick={refreshAll}
              busy={loading}
              disabled={!connected || loading}
            />
            <Button
              variant="primary"
              size="sm"
              icon={<Plus size={14} />}
              disabled={!connected}
              onClick={() => (kind === 'skill' ? setSkillEditing('new') : setEditing({ kind }))}
            >
              {kind === 'prompt' ? '新建提示词' : kind === 'skill' ? '导入 Skill' : '添加 MCP'}
            </Button>
          </div>
        </div>
      </header>

      <ResourceGovernanceBar
        api={api}
        kind={kind}
        source={currentSource}
        curatedOpen={curatedOpen}
        connected={connected}
        routing={routing}
        localItems={catalog.local?.items ?? null}
        savedResources={catalog.items}
        builtinSkillTotal={builtinMeta?.skillTotal ?? builtinCounts?.skill}
        builtinSkillEnabled={liveBuiltinSkillEnabled}
        activeCategory={builtinMeta?.activeCategory}
        activeCategoryEnabledIds={builtinMeta?.activeCategoryEnabledSkillIds}
        statusFilter={statusFilter}
        onStatusFilterChange={next => {
          setStatusFilter(next);
          rememberOffset(0);
        }}
        onRoutingChange={handleRoutingChange}
        onRefreshAll={refreshAll}
      />

      {kind !== 'prompt' && (
        <nav className="resource-origin-tabs" aria-label="资源范围">
          {(
            [
              ['builtin', '内置'],
              ['local', '本机已有'],
              ['saved', '已保存'],
              ['observed', '运行记录'],
            ] as const
          ).map(([value, label]) => (
            <button
              type="button"
              key={value}
              aria-pressed={!curatedOpen && currentSource === value}
              onClick={() => {
                setCuratedOpen(false);
                browser.change({ source: value });
                setUseError('');
                setReveal(undefined);
              }}
            >
              {label}
              {!!sourceCounts[value] && <span>{sourceCounts[value]}</span>}
            </button>
          ))}
          {kind === 'skill' && (
            <button
              type="button"
              aria-pressed={curatedOpen}
              onClick={() => {
                setCuratedOpen(true);
                setUseError('');
                setReveal(undefined);
              }}
            >
              科研精选目录
            </button>
          )}
        </nav>
      )}

      {!connected && (
        <Notice tone="warning" compact>
          本地服务未连接，内容可能不是最新。
        </Notice>
      )}
      {useError && !detail && (
        <Notice tone="error" compact role="alert">
          {useError}
        </Notice>
      )}
      {routingError && (
        <ErrorNotice tone="error" compact role="alert" summary="资源开关未能更新，请重试。" detail={routingError} />
      )}
      {feedback && (
        <div role="status" className="resource-feedback">
          <span>{feedback}</span>
          {canUse && readyToUse && (
            <Button size="sm" onClick={() => useSaved(readyToUse)}>
              {readyToUse.definition.kind === 'prompt'
                ? '填入草稿'
                : readyToUse.skill_import?.held
                  ? '核对启用'
                  : '请求使用'}
            </Button>
          )}
        </div>
      )}

      {kind === 'skill' && curatedOpen && (
        <CuratedResearchCatalog
          api={api}
          projectId={projectId}
          connected={connected}
          query={query}
          onQueryChange={next => {
            browser.change({ query: next });
            setReveal(undefined);
          }}
        />
      )}

      {!curatedOpen && currentSource === 'builtin' && kind !== 'prompt' && (
        <BuiltinResources
          api={api}
          kind={kind}
          query={query}
          statusFilter={kind === 'skill' ? statusFilter : 'all'}
          connected={connected}
          revision={builtinRevision}
          browsing={{ scopeKey: filterScope, offset, onOffsetChange: rememberOffset }}
          onCount={setBuiltinCounts}
          onMetaChange={setBuiltinMeta}
          onRoutingChange={handleRoutingChange}
          onAddMcp={template => setEditing({ kind: 'mcp', template: templateDraft(template) })}
          onOpenSaved={id => {
            browser.change({ kind: 'mcp', query: '' });
            focusSaved(id);
          }}
        />
      )}

      {!curatedOpen && currentSource === 'local' && kind !== 'prompt' && (
        <LocalResources
          kind={kind}
          query={query}
          browsing={{
            source: localSource,
            onSourceChange: value => browser.change({ localSource: value }),
            scopeKey: filterScope,
            offset,
            onOffsetChange: rememberOffset,
          }}
          inventory={catalog.local}
          loading={catalog.localLoading}
          error={catalog.localError?.message}
          connected={connected}
          onReload={catalog.reload}
          onImport={setImporting}
        />
      )}

      {!curatedOpen && currentSource === 'saved' && (
        <section className="resource-pane" aria-label="PrismLab 资源库">
          {catalog.error && (
            <ErrorNotice
              tone="error"
              compact
              summary="资源库没有载入，请重试。"
              detail={catalog.error}
              action={
                <Button size="sm" onClick={catalog.reload} disabled={!connected}>
                  重新读取
                </Button>
              }
            />
          )}
          <ResourceGrid
            items={savedEntries}
            getId={entry => entry.resource.resource_id}
            scopeKey={filterScope}
            offset={offset}
            onOffsetChange={rememberOffset}
            ready={!!catalog.items && !catalog.loading && !catalog.error && connected}
            label="已保存资源"
            reveal={savedReveal}
            empty={emptySaved}
            renderItem={entry => {
              if (entry.type === 'pending') {
                return (
                  <div
                    className="resource-card-shell"
                    data-kind={entry.resource.kind}
                    data-trust={entry.resource.missing ? 'warning' : 'neutral'}
                  >
                    <ResourceCard
                      kind={entry.resource.kind}
                      name={entry.resource.name}
                      description={
                        catalog.loading
                          ? '正在读取…'
                          : entry.resource.missing
                            ? '列表中未找到，可能已被移除。'
                            : '内容尚未刷新。'
                      }
                      source="PrismLab 资源库"
                      state={`v${entry.resource.version} · ${entry.resource.missing ? '保存回执' : '已保存'}`}
                      pending
                      action={
                        !catalog.loading && (
                          <Button size="sm" disabled={!connected} onClick={catalog.reload}>
                            刷新
                          </Button>
                        )
                      }
                    />
                  </div>
                );
              }
              const resource = entry.resource;
              const rKind = resource.definition.kind;
              const held = resource.skill_import?.held === true;
              const enabled = isSavedResourceEnabled(resource, routing);
              const showToggle = (rKind === 'mcp' || rKind === 'skill') && !held;
              const stateText =
                rKind === 'prompt'
                  ? `v${resource.version}`
                  : held
                    ? `v${resource.version} · 待核对启用`
                    : rKind === 'mcp'
                      ? `v${resource.version} · ${enabled ? '按需可用' : '未允许'}`
                      : `v${resource.version} · ${enabled ? '按需提供' : '已停用'}`;

              return (
                <div
                  className="resource-card-shell"
                  data-kind={rKind}
                  data-trust={held ? 'warning' : 'verified'}
                >
                  <ResourceCard
                    kind={rKind}
                    name={resource.definition.name}
                    description={librarySummary(resource)}
                    source="PrismLab 资源库"
                    state={stateText}
                    stateTone={held ? 'warning' : showToggle && enabled ? 'ok' : 'neutral'}
                    disabled={showToggle && !!routing && !enabled}
                    onOpen={() => {
                      setUseError('');
                      setDetail({ source: 'saved', resource });
                    }}
                    toggle={
                      showToggle
                        ? {
                            checked: enabled,
                            label:
                              rKind === 'mcp'
                                ? `${enabled ? '停止按需调用' : '允许按需调用'} ${resource.definition.name}`
                                : `${enabled ? '停用' : '启用'} ${resource.definition.name}`,
                            busy: routingBusyId === resource.resource_id,
                            disabled: !connected || !routing || routingBusyId !== null,
                            onChange: next => void toggleSavedRouting(resource, next),
                          }
                        : undefined
                    }
                    action={
                      canUse || held ? (
                        <Button size="sm" onClick={() => useSaved(resource)}>
                          {kind === 'prompt' ? '填入草稿' : held ? '核对启用' : '请求使用'}
                        </Button>
                      ) : (
                        <Button size="sm" variant="quiet" onClick={() => edit(resource)}>
                          编辑
                        </Button>
                      )
                    }
                  />
                </div>
              );
            }}
          />
        </section>
      )}

      {!curatedOpen && currentSource === 'observed' && (
        <section className="resource-pane" aria-label="原生资源观察">
          {(catalog.nativeError || nativeNotices.length > 0) && (
            <ErrorNotice
              tone="warning"
              compact
              summary={
                catalog.nativeError
                  ? '运行记录没有载入，请重试。'
                  : `${nativeNotices.length} 项运行记录未完整读取。`
              }
              detail={catalog.nativeError}
              action={
                <Button size="sm" onClick={catalog.reload} disabled={!connected || catalog.nativeLoading}>
                  重新读取
                </Button>
              }
            >
              {nativeNotices.length > 0 && (
                <details>
                  <summary>查看原因</summary>
                  {nativeNotices.map((notice, index) => (
                    <p key={index}>{notice}</p>
                  ))}
                </details>
              )}
            </ErrorNotice>
          )}
          <ResourceGrid
            items={observed}
            getId={resource => resource.id}
            scopeKey={filterScope}
            offset={offset}
            onOffsetChange={rememberOffset}
            ready={!!catalog.native && !catalog.nativeLoading && !nativeIncomplete}
            label="运行资源记录"
            empty={
              <div className="resource-empty">
                <h3>
                  {!projectId
                    ? '打开项目后查看运行记录'
                    : catalog.nativeLoading
                      ? '正在读取运行记录…'
                      : nativeIncomplete
                        ? '运行记录尚未读全'
                        : query.trim()
                          ? '没有匹配的运行记录'
                          : '还没有运行记录'}
                </h3>
              </div>
            }
            renderItem={resource => (
              <div
                className="resource-card-shell"
                data-kind={resource.kind}
                data-trust={
                  resource.state === 'failed'
                    ? 'danger'
                    : resource.state === 'ready'
                      ? 'verified'
                      : resource.state === 'starting'
                        ? 'live'
                        : 'neutral'
                }
              >
                <ResourceCard
                  kind={resource.kind}
                  name={resource.name}
                  description={resource.taskTitle}
                  source={resource.runtime}
                  state={observationLabel(resource)}
                  onOpen={() => {
                    setUseError('');
                    setDetail({ source: 'observed', resource });
                  }}
                  action={
                    canUse && projectId ? (
                      <Button
                        size="sm"
                        onClick={() => useResource(selectObservedResource(resource, projectId, api.conversationId))}
                      >
                        请求使用
                      </Button>
                    ) : undefined
                  }
                />
              </div>
            )}
          />
        </section>
      )}

      {detail && (
        <ResourceDetails
          api={api}
          detail={detail}
          canUse={canUse}
          connected={connected}
          error={useError}
          onClose={() => {
            setDetail(null);
            setUseError('');
          }}
          onImport={resource => {
            setDetail(null);
            setImporting(resource);
          }}
          onUse={useDetail}
          onEdit={edit}
          onDelete={resource => {
            setDetail(null);
            setRemoving(resource);
          }}
          onOpenTask={onOpenTask}
          onResourceChanged={resource => {
            setDetail({ source: 'saved', resource });
            catalog.reload();
          }}
        />
      )}

      {editing && (
        <ResourceEditor
          key={editing.resource?.resource_id ?? editing.template?.name ?? editing.kind}
          api={api}
          connected={connected}
          kind={editing.kind}
          initial={editing.resource}
          template={editing.template}
          others={catalog.items ?? []}
          onClose={() => closeEditor(editing.resource)}
          onSaved={handleSaved}
        />
      )}
      {skillEditing && (
        <SkillImportDialog
          api={api}
          connected={connected}
          initial={skillEditing === 'new' ? undefined : skillEditing}
          onClose={() => closeEditor(skillEditing === 'new' ? undefined : skillEditing)}
          onSaved={handleSaved}
        />
      )}
      {importing && (
        <LocalResourceImportDialog
          api={api}
          resource={importing}
          projectId={projectId}
          connected={connected}
          onClose={() => setImporting(null)}
          onSaved={handleSaved}
        />
      )}
      {removing && (
        <RemoveResource
          api={api}
          connected={connected}
          resource={removing}
          onClose={() => {
            focusSaved(removing.resource_id);
            setRemoving(null);
            catalog.reload();
          }}
          onRemoved={removed}
        />
      )}
    </section>
  );
}

function RemoveResource({
  api,
  connected,
  resource,
  onClose,
  onRemoved,
}: {
  api: ApiClient;
  connected: boolean;
  resource: ResourceView;
  onClose: () => void;
  onRemoved: (receipt: ResourceReceipt) => void;
}) {
  const write = useResourceMutation(api);
  const conflict = write.error?.code === 'version_conflict';
  return (
    <Modal title={`移除「${resource.definition.name}」`} onClose={onClose} closeDisabled={write.locked}>
      <div className="modal-body">
        <p>从资源库移除这项定义，Agent 原生配置不受影响。</p>
        {write.error && (
          <ErrorNotice
            tone="error"
            summary={
              conflict
                ? '这项资源已在别处修改，请关闭后刷新列表再试。'
                : write.uncertain
                  ? '移除结果未确认，请核对原请求。'
                  : '移除失败，请重试。'
            }
            detail={write.error}
          />
        )}
        {write.note && <p role="status">{write.note}</p>}
        {write.uncertain && (
          <div className="resource-recovery-actions">
            <Button onClick={write.reconcile} disabled={!connected || write.busy}>
              核对原请求
            </Button>
            <Button onClick={write.retry} disabled={!connected || write.busy}>
              重试同一请求
            </Button>
          </div>
        )}
      </div>
      <ModalFooter>
        <Button onClick={onClose} disabled={write.locked}>
          取消
        </Button>
        <Button
          variant="danger"
          busy={write.busy}
          disabled={!connected || write.locked || conflict}
          onClick={() =>
            write.execute(
              resource.resource_id,
              { command_id: newId('resource-command'), expected_version: resource.version },
              true,
              onRemoved,
            )
          }
        >
          移除资源
        </Button>
      </ModalFooter>
    </Modal>
  );
}
