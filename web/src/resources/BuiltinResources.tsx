import { useCallback, useEffect, useMemo, useState } from 'react';
import { Check, Plus } from 'lucide-react';
import { ApiClient, asApiError } from '../api';
import { Button, Modal, ModalFooter, Notice } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import ResourceCard, { ResourceSwitch } from './ResourceCard';
import ResourceGrid from './ResourceGrid';
import { resourceMatches } from './resourceData';
import { readResourceSnapshot } from './resourceReads';
import { ResourceIcon } from './ResourceRows';
import { notifyResourceRoutingChanged } from './routingClient';
import { whileBusy } from './useNativeMcpMode';
import type { BuiltinCatalog, BuiltinMcp, BuiltinSkill, ResourceRouting, ResourceStatusFilter } from './types';

export type BuiltinCatalogMeta = {
  skillIds: string[];
  skillTotal: number;
  skillEnabled: number;
  mcpTotal: number;
  activeCategory: string;
  activeCategoryEnabledSkillIds: string[];
};

function applyRoutingToCatalog(catalog: BuiltinCatalog, routing: ResourceRouting): BuiltinCatalog {
  const skillsOff = new Set(routing.skills_off);
  const mcpAllowed = new Set(routing.mcp_allowed);
  return {
    ...catalog,
    routing,
    skills: catalog.skills.map(item => ({ ...item, offered: !skillsOff.has(item.id) })),
    mcp: catalog.mcp.map(item => ({
      ...item,
      allowed: !!item.saved_resource_id && mcpAllowed.has(item.saved_resource_id),
    })),
  };
}

/**
 * What ships with PrismLab. A Skill here is offered to Agents on demand: a session loads its text only when the
 * task calls for it. An MCP entry is a template; it runs nothing until the user saves it and allows its use.
 */
export default function BuiltinResources({
  api,
  kind,
  query,
  statusFilter = 'all',
  connected,
  revision,
  browsing,
  onCount,
  onMetaChange,
  onRoutingChange,
  onAddMcp,
  onOpenSaved,
}: {
  api: ApiClient;
  kind: 'skill' | 'mcp';
  query: string;
  statusFilter?: ResourceStatusFilter;
  connected: boolean;
  revision: number;
  browsing: { scopeKey: string; offset: number; onOffsetChange: (offset: number) => void };
  onCount: (counts: { skill: number; mcp: number }) => void;
  onMetaChange?: (meta: BuiltinCatalogMeta) => void;
  onRoutingChange?: (routing: ResourceRouting) => void;
  onAddMcp: (template: BuiltinMcp) => void;
  onOpenSaved: (resourceId: string) => void;
}) {
  const [catalog, setCatalog] = useState<BuiltinCatalog | null>(null);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(false);
  const [detail, setDetail] = useState<BuiltinSkill | null>(null);
  const [template, setTemplate] = useState<BuiltinMcp | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  // One chosen category per kind; '' shows every category.
  const [chosen, setChosen] = useState<{ skill: string; mcp: string }>({ skill: '', mcp: '' });

  useEffect(() => {
    let active = true;
    if (!connected) return;
    setLoading(true);
    setError('');
    void readResourceSnapshot(() => api.builtinResources(), () => !active)
      .then(value => {
        if (!active) return;
        setCatalog(value);
        onCount({ skill: value.skills.length, mcp: value.mcp.length });
      })
      .catch(value => {
        if (active) setError(asApiError(value).message);
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, [api, connected, revision, reload, onCount]);

  const route = useCallback(
    async (id: string, routedKind: 'skill' | 'mcp', enabled: boolean) => {
      setBusy(id);
      setError('');
      try {
        const updated = await whileBusy(() => api.routeResource(id, routedKind, enabled));
        setCatalog(current => (current ? applyRoutingToCatalog(current, updated) : current));
        onRoutingChange?.(updated);
        notifyResourceRoutingChanged(updated);
      } catch (value) {
        setError(asApiError(value).message);
      } finally {
        setBusy(null);
      }
    },
    [api, onRoutingChange],
  );

  const matchedSkills = useMemo(
    () =>
      (catalog?.skills ?? []).filter(item => {
        if (!resourceMatches(item.title, `${item.name} ${item.summary} ${item.description} ${item.category}`, query)) {
          return false;
        }
        if (statusFilter === 'enabled') return item.offered;
        if (statusFilter === 'disabled') return !item.offered;
        return true;
      }),
    [catalog?.skills, query, statusFilter],
  );

  const matchedServers = useMemo(
    () =>
      (catalog?.mcp ?? []).filter(item =>
        resourceMatches(item.name, `${item.description} ${item.category}`, query),
      ),
    [catalog?.mcp, query],
  );

  const categories = useMemo(
    () => [
      ...(kind === 'skill' ? matchedSkills : matchedServers).reduce(
        (counts, item) => counts.set(item.category, (counts.get(item.category) ?? 0) + 1),
        new Map<string, number>(),
      ),
    ],
    [kind, matchedSkills, matchedServers],
  );

  const category = categories.some(([name]) => name === chosen[kind]) ? chosen[kind] : '';
  const choose = (name: string) => {
    setChosen(value => ({ ...value, [kind]: name }));
    browsing.onOffsetChange(0);
  };

  const skills = useMemo(
    () => matchedSkills.filter(item => !category || item.category === category),
    [matchedSkills, category],
  );
  const servers = useMemo(
    () => matchedServers.filter(item => !category || item.category === category),
    [matchedServers, category],
  );

  useEffect(() => {
    if (!catalog || !onMetaChange) return;
    const activeSkillCategory = kind === 'skill' ? category : '';
    const activeCategoryEnabledSkillIds = activeSkillCategory
      ? catalog.skills.filter(item => item.category === activeSkillCategory && item.offered).map(item => item.id)
      : [];
    onMetaChange({
      skillIds: catalog.skills.map(item => item.id),
      skillTotal: catalog.skills.length,
      skillEnabled: catalog.skills.filter(item => item.offered).length,
      mcpTotal: catalog.mcp.length,
      activeCategory: activeSkillCategory,
      activeCategoryEnabledSkillIds,
    });
  }, [catalog, kind, category, onMetaChange]);

  const current = detail && catalog?.skills.find(item => item.id === detail.id);
  const currentTemplate = template && catalog?.mcp.find(item => item.id === template.id);

  const emptyMessage =
    loading && !catalog
      ? '正在读取内置资源…'
      : error
        ? '内置资源未能读取'
        : query.trim()
          ? '没有匹配的内置资源'
          : kind === 'skill' && statusFilter === 'disabled'
            ? '当前没有已停用的内置技能'
            : kind === 'skill' && statusFilter === 'enabled'
              ? '当前没有已启用的内置技能'
              : kind === 'skill'
                ? '这一版没有内置技能'
                : '这一版没有内置的 MCP 模板';

  const empty = (
    <div className="resource-empty">
      <ResourceIcon kind={kind} size={28} />
      <h3>{emptyMessage}</h3>
      {error && (
        <Button size="sm" onClick={() => setReload(value => value + 1)} disabled={!connected}>
          重新读取
        </Button>
      )}
    </div>
  );

  return (
    <section className="resource-pane" aria-label="内置资源">
      {categories.length > 1 && (
        <div className="resource-builtin-categories" role="group" aria-label="分类">
          <button type="button" aria-pressed={!category} onClick={() => choose('')}>
            全部<span>{kind === 'skill' ? matchedSkills.length : matchedServers.length}</span>
          </button>
          {categories.map(([name, count]) => (
            <button key={name} type="button" aria-pressed={category === name} onClick={() => choose(name)}>
              {name}
              <span>{count}</span>
            </button>
          ))}
        </div>
      )}
      {error && catalog && (
        <ErrorNotice tone="error" compact role="alert" summary="内置资源没有更新，请重试。" detail={error} />
      )}
      {kind === 'skill' ? (
        <ResourceGrid
          items={skills}
          getId={item => item.id}
          scopeKey={`${browsing.scopeKey}:${category}:${statusFilter}`}
          offset={browsing.offset}
          onOffsetChange={browsing.onOffsetChange}
          ready={!!catalog && !loading}
          label="内置技能"
          empty={empty}
          renderItem={item => (
            <ResourceCard
              kind="skill"
              name={item.title}
              description={item.summary || item.description}
              source={item.category}
              state={item.offered ? '按需提供' : '已停用'}
              stateTone={item.offered ? 'ok' : 'neutral'}
              disabled={!item.offered}
              onOpen={() => setDetail(item)}
              toggle={{
                checked: item.offered,
                label: `${item.offered ? '停用' : '启用'} ${item.title}`,
                busy: busy === item.id,
                disabled: !connected || busy !== null,
                onChange: next => void route(item.id, 'skill', next),
              }}
              action={
                <Button size="sm" variant="quiet" onClick={() => setDetail(item)}>
                  详情
                </Button>
              }
            />
          )}
        />
      ) : (
        <ResourceGrid
          items={servers}
          getId={item => item.id}
          scopeKey={`${browsing.scopeKey}:${category}`}
          offset={browsing.offset}
          onOffsetChange={browsing.onOffsetChange}
          ready={!!catalog && !loading}
          label="内置 MCP 模板"
          empty={empty}
          renderItem={item => (
            <ResourceCard
              kind="mcp"
              name={item.name}
              description={item.description}
              source={item.category}
              badge={
                item.saved_resource_id ? (
                  <span className="resource-card-added-badge">
                    <Check size={11} aria-hidden />
                    已添加
                  </span>
                ) : undefined
              }
              state={
                item.saved_resource_id
                  ? item.allowed
                    ? '按需可用'
                    : '未允许按需'
                  : (item.requires ?? undefined)
              }
              stateTone={item.saved_resource_id ? (item.allowed ? 'ok' : 'neutral') : 'neutral'}
              disabled={!!item.saved_resource_id && !item.allowed}
              onOpen={() => setTemplate(item)}
              toggle={
                item.saved_resource_id
                  ? {
                      checked: item.allowed,
                      label: `${item.allowed ? '停止按需调用' : '允许按需调用'} ${item.name}`,
                      busy: busy === item.saved_resource_id,
                      disabled: !connected || busy !== null,
                      onChange: next => void route(item.saved_resource_id!, 'mcp', next),
                    }
                  : undefined
              }
              action={
                item.saved_resource_id ? (
                  <Button size="sm" variant="quiet" onClick={() => onOpenSaved(item.saved_resource_id!)}>
                    查看
                  </Button>
                ) : (
                  <Button size="sm" icon={<Plus size={13} />} disabled={!connected} onClick={() => onAddMcp(item)}>
                    添加
                  </Button>
                )
              }
            />
          )}
        />
      )}

      {current && (
        <BuiltinSkillDetail
          api={api}
          skill={current}
          connected={connected}
          busy={busy === current.id}
          onRoute={enabled => void route(current.id, 'skill', enabled)}
          onClose={() => setDetail(null)}
        />
      )}

      {currentTemplate && (
        <Modal
          title={currentTemplate.name}
          subtitle={
            <span className="resource-detail-subtitle">
              <ResourceIcon kind="mcp" size={12} />
              MCP · 内置模板 · {currentTemplate.category}
            </span>
          }
          onClose={() => setTemplate(null)}
          wide
          className="resource-info-dialog"
        >
          <div className="modal-body resource-info-body">
            <section className="resource-detail-group">
              <h3>用途</h3>
              <p className="resource-full-description">{currentTemplate.description}</p>
            </section>
            <section className="resource-detail-group">
              <h3>模板信息</h3>
              <dl className="resource-info-facts">
                <div>
                  <dt>连接方式</dt>
                  <dd>{currentTemplate.transport === 'stdio' ? '本地程序' : 'HTTP'}</dd>
                </div>
                {currentTemplate.requires && (
                  <div>
                    <dt>需要先安装</dt>
                    <dd>{currentTemplate.requires}</dd>
                  </div>
                )}
                {currentTemplate.license && (
                  <div>
                    <dt>许可</dt>
                    <dd>{currentTemplate.license}</dd>
                  </div>
                )}
                <div>
                  <dt>主页</dt>
                  <dd>{currentTemplate.homepage}</dd>
                </div>
              </dl>
            </section>
            <section className="resource-detail-group">
              <h3>{currentTemplate.transport === 'stdio' ? '启动命令' : '地址'}</h3>
              <pre className="resource-full-text">
                {currentTemplate.transport === 'stdio'
                  ? [currentTemplate.command, ...currentTemplate.args].join(' ')
                  : currentTemplate.url}
              </pre>
            </section>
            {currentTemplate.env.length + currentTemplate.headers.length > 0 && (
              <section className="resource-detail-group">
                <h3>需要填写</h3>
                <dl className="resource-info-sources">
                  {[...currentTemplate.env, ...currentTemplate.headers].map(item => (
                    <div key={item.name}>
                      <dt>
                        {item.name}
                        {item.required ? '（必填）' : '（可选）'}
                      </dt>
                      <dd>{item.description}</dd>
                    </div>
                  ))}
                </dl>
              </section>
            )}
            {currentTemplate.data_flow && (
              <Notice tone="info" compact>
                {currentTemplate.data_flow}
              </Notice>
            )}
          </div>
          <ModalFooter>
            {currentTemplate.saved_resource_id && (
              <div className="resource-detail-footer-toggle">
                <ResourceSwitch
                  checked={currentTemplate.allowed}
                  label={`${currentTemplate.allowed ? '停止按需调用' : '允许按需调用'} ${currentTemplate.name}`}
                  busy={busy === currentTemplate.saved_resource_id}
                  disabled={!connected || busy !== null}
                  onChange={next => void route(currentTemplate.saved_resource_id!, 'mcp', next)}
                />
                <span>{currentTemplate.allowed ? '已允许按需调用' : '未允许按需调用'}</span>
              </div>
            )}
            <Button onClick={() => setTemplate(null)}>关闭</Button>
            {currentTemplate.saved_resource_id ? (
              <Button
                onClick={() => {
                  const id = currentTemplate.saved_resource_id!;
                  setTemplate(null);
                  onOpenSaved(id);
                }}
              >
                查看定义
              </Button>
            ) : (
              <Button
                variant="primary"
                disabled={!connected}
                onClick={() => {
                  const value = currentTemplate;
                  setTemplate(null);
                  onAddMcp(value);
                }}
              >
                添加到资源库
              </Button>
            )}
          </ModalFooter>
        </Modal>
      )}
    </section>
  );
}

function BuiltinSkillDetail({
  api,
  skill,
  connected,
  busy,
  onRoute,
  onClose,
}: {
  api: ApiClient;
  skill: BuiltinSkill;
  connected: boolean;
  busy: boolean;
  onRoute: (enabled: boolean) => void;
  onClose: () => void;
}) {
  const [file, setFile] = useState('SKILL.md');
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState('');

  useEffect(() => {
    let active = true;
    setText(null);
    setError('');
    void readResourceSnapshot(() => api.builtinSkillText(skill.id, file), () => !active)
      .then(value => {
        if (active) setText(value.text);
      })
      .catch(value => {
        if (active) setError(asApiError(value).message);
      });
    return () => {
      active = false;
    };
  }, [api, skill.id, file]);

  return (
    <Modal
      title={skill.title}
      subtitle={
        <span className="resource-detail-subtitle">
          <ResourceIcon kind="skill" size={12} />
          Skill · 内置 · {skill.category} · {skill.offered ? '按需提供' : '已停用'}
        </span>
      }
      onClose={onClose}
      wide
      className="resource-info-dialog"
    >
      <div className="modal-body resource-info-body">
        <section className="resource-detail-group">
          <h3>用途</h3>
          <p className="resource-full-description">{skill.summary || skill.description}</p>
        </section>
        <section className="resource-detail-group">
          <h3>基本信息</h3>
          <dl className="resource-info-facts">
            <div>
              <dt>原名</dt>
              <dd>{skill.name}</dd>
            </div>
            <div>
              <dt>许可</dt>
              <dd>
                {skill.license} · {skill.copyright}
              </dd>
            </div>
            <div>
              <dt>来源</dt>
              <dd>{skill.source}</dd>
            </div>
            <div>
              <dt>调用标识</dt>
              <dd>{skill.id}</dd>
            </div>
          </dl>
        </section>
        <section className="resource-detail-group">
          <h3>文件 · {skill.files.length} 项</h3>
          <label className="resource-builtin-file">
            <span className="sr-only">查看的文件</span>
            <select className="select" value={file} onChange={event => setFile(event.target.value)}>
              {skill.files.map(item => (
                <option key={item.path} value={item.path}>
                  {item.path}（{item.byte_length} 字节）
                </option>
              ))}
            </select>
          </label>
          {error ? (
            <ErrorNotice tone="error" compact role="alert" summary="文件内容没有载入，请重新打开。" detail={error} />
          ) : (
            <pre className="resource-full-text resource-builtin-text" aria-busy={text === null}>
              {text ?? '正在读取…'}
            </pre>
          )}
        </section>
      </div>
      <ModalFooter>
        <div className="resource-detail-footer-toggle">
          <ResourceSwitch
            checked={skill.offered}
            label={`${skill.offered ? '停用' : '启用'} ${skill.title}`}
            busy={busy}
            disabled={!connected || busy}
            onChange={onRoute}
          />
          <span>{skill.offered ? '已全局启用（按需提供）' : '已全局停用'}</span>
        </div>
        <Button onClick={onClose}>关闭</Button>
      </ModalFooter>
    </Modal>
  );
}
