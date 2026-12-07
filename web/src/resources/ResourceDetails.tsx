import { useCallback, useEffect, useState } from 'react';
import { ApiClient, asApiError } from '../api';
import { Button, Modal, ModalFooter, Notice, StatusChip } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import { ResourceSwitch } from './ResourceCard';
import { readResourceSnapshot } from './resourceReads';
import { localResourceNote } from './localResourceInfo';
import { observationLabel, RESOURCE_LABELS, ResourceIcon } from './ResourceRows';
import { notifyResourceRoutingChanged, subscribeResourceRoutingChanged } from './routingClient';
import { whileBusy } from './useNativeMcpMode';
import McpOAuthControls from './McpOAuthControls';
import SavedSkillReview from './SavedSkillReview';
import type { LocalResource, McpCheck, ObservedResource, ResourceRouting, ResourceView } from './types';

/**
 * Whether Agents may use this saved resource on demand. A Skill is text and is offered unless turned off; an MCP
 * definition runs a program or reaches an address, so it is used only after the user allows it here.
 */
function OnDemandControls({
  api,
  resource,
  connected,
  routing,
  busy,
  error,
  onToggle,
}: {
  api: ApiClient;
  resource: ResourceView;
  connected: boolean;
  routing: ResourceRouting | null;
  busy: boolean;
  error: string;
  onToggle: () => void;
}) {
  const kind = resource.definition.kind;
  const id = resource.resource_id;
  const [check, setCheck] = useState<McpCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkError, setCheckError] = useState('');

  useEffect(() => {
    setCheck(null);
    setCheckError('');
  }, [id, resource.version]);

  if (kind === 'prompt') return null;
  const held = resource.skill_import?.held === true;
  const enabled = routing
    ? kind === 'mcp'
      ? routing.mcp_allowed.includes(id)
      : !held && !routing.skills_off.includes(id)
    : false;

  async function run() {
    setChecking(true);
    setCheckError('');
    try {
      setCheck(await api.checkMcp(id));
    } catch (value) {
      setCheckError(asApiError(value).message);
    } finally {
      setChecking(false);
    }
  }

  const combinedError = error || checkError;

  return (
    <section className="resource-detail-group resource-on-demand">
      <h3>按需使用与连通性</h3>
      <dl className="resource-info-facts">
        <div>
          <dt>全局状态</dt>
          <dd>
            {kind === 'mcp'
              ? enabled
                ? '已允许按需调用（任务需要时经 Lab 启动，不改动 Agent 原生配置）'
                : '尚未允许 Agent 调用'
              : held
                ? '等待核对启用'
                : enabled
                  ? '已全局启用，任务需要时按需注入正文'
                  : '已全局停用'}
          </dd>
        </div>
      </dl>
      <div className="resource-on-demand-actions">
        <Button
          size="sm"
          variant={enabled ? undefined : 'primary'}
          busy={busy}
          disabled={!connected || busy || !routing || held}
          onClick={onToggle}
        >
          {kind === 'mcp'
            ? enabled
              ? '停止调用'
              : '允许调用'
            : held
              ? '等待核对启用'
              : enabled
                ? '停用'
                : '启用按需提供'}
        </Button>
        {kind === 'mcp' && (
          <Button size="sm" busy={checking} disabled={!connected || checking} onClick={() => void run()}>
            {checking ? '正在连接…' : '测试连接'}
          </Button>
        )}
      </div>
      {check &&
        (check.ok ? (
          <Notice tone="success" compact>
            <span>
              连接成功，提供 {check.tools.length} 个工具
              {check.tools.length > 0 &&
                `：${check.tools
                  .slice(0, 8)
                  .map(tool => tool.name)
                  .join('、')}${check.tools.length > 8 ? ' 等' : ''}`}
              。
            </span>
          </Notice>
        ) : (
          <ErrorNotice
            tone={check.starting ? 'info' : 'error'}
            compact
            role="alert"
            summary={check.starting ? '服务正在启动，请稍后再试。' : '连接失败，请检查配置后重试。'}
            detail={check.reason}
            action={
              check.starting ? (
                <Button size="sm" onClick={() => void run()} disabled={checking}>
                  再试一次
                </Button>
              ) : undefined
            }
          />
        ))}
      {combinedError && (
        <ErrorNotice tone="error" compact role="alert" summary="操作没有完成，请重试。" detail={combinedError} />
      )}
    </section>
  );
}

export type ResourceDetail =
  | { source: 'local'; resource: LocalResource }
  | { source: 'saved'; resource: ResourceView }
  | { source: 'observed'; resource: ObservedResource };

export default function ResourceDetails({
  api,
  detail,
  canUse,
  connected,
  error,
  onClose,
  onImport,
  onUse,
  onEdit,
  onDelete,
  onOpenTask,
  onResourceChanged,
}: {
  api?: ApiClient;
  detail: ResourceDetail;
  canUse: boolean;
  connected: boolean;
  error?: string;
  onClose: () => void;
  onImport: (resource: LocalResource) => void;
  onUse: () => void;
  onEdit: (resource: ResourceView) => void;
  onDelete: (resource: ResourceView) => void;
  onOpenTask?: (taskId: string, runId: string) => void;
  onResourceChanged?: (resource: ResourceView) => void;
}) {
  const [authPending, setAuthPending] = useState(false);
  const [routing, setRouting] = useState<ResourceRouting | null>(null);
  const [routingBusy, setRoutingBusy] = useState(false);
  const [routingError, setRoutingError] = useState('');

  const definition = detail.source === 'saved' ? detail.resource.definition : detail.resource;
  const name = definition.name;
  const kind = definition.kind;
  const savedResource = detail.source === 'saved' ? detail.resource : null;
  const savedId = savedResource?.resource_id;
  const savedVersion = savedResource?.version;
  const savedHeld = savedResource?.skill_import?.held === true;
  const hasRoutingControl = !!api && !!savedResource && kind !== 'prompt';

  useEffect(() => {
    if (!hasRoutingControl || !api) {
      setRouting(null);
      setRoutingError('');
      return;
    }
    let active = true;
    setRouting(null);
    setRoutingError('');
    void readResourceSnapshot(() => api.resourceRouting(), () => !active)
      .then(value => {
        if (active) setRouting(value);
      })
      .catch(value => {
        if (active) setRoutingError(asApiError(value).message);
      });
    const unsubscribe = subscribeResourceRoutingChanged(next => {
      if (active && next) setRouting(next);
    });
    return () => {
      active = false;
      unsubscribe();
    };
  }, [api, hasRoutingControl, savedId, savedVersion, savedHeld]);

  const routingEnabled =
    hasRoutingControl && routing && savedId
      ? kind === 'mcp'
        ? routing.mcp_allowed.includes(savedId)
        : !savedHeld && !routing.skills_off.includes(savedId)
      : false;

  const toggleRouting = useCallback(async () => {
    if (!api || !savedId || kind === 'prompt' || savedHeld) return;
    setRoutingBusy(true);
    setRoutingError('');
    try {
      const updated = await whileBusy(() =>
        api.routeResource(savedId, kind === 'mcp' ? 'mcp' : 'skill', !routingEnabled),
      );
      setRouting(updated);
      notifyResourceRoutingChanged(updated);
    } catch (value) {
      setRoutingError(asApiError(value).message);
    } finally {
      setRoutingBusy(false);
    }
  }, [api, savedId, kind, savedHeld, routingEnabled]);

  return (
    <Modal
      title={name}
      subtitle={
        <span className="resource-detail-subtitle">
          <ResourceIcon kind={kind} size={12} />
          {RESOURCE_LABELS[kind]} ·{' '}
          {detail.source === 'saved'
            ? `已保存 v${detail.resource.version}`
            : detail.source === 'local'
              ? '本机已有'
              : '运行记录'}
        </span>
      }
      onClose={onClose}
      closeDisabled={authPending}
      wide
      className="resource-info-dialog"
    >
      <div className="modal-body resource-info-body">
        {definition.description && (
          <section className="resource-detail-group">
            <h3>用途</h3>
            <p className="resource-full-description">{definition.description}</p>
          </section>
        )}

        {detail.source === 'local' && (
          <>
            <section className="resource-detail-group">
              <h3>本机状态</h3>
              <dl className="resource-info-facts">
                <div>
                  <dt>状态</dt>
                  <dd>
                    {detail.resource.state === 'disabled'
                      ? '原配置已停用'
                      : kind === 'mcp'
                        ? '已在本机配置'
                        : '已发现技能目录'}
                  </dd>
                </div>
                {detail.resource.transport && (
                  <div>
                    <dt>连接方式</dt>
                    <dd>{detail.resource.transport === 'stdio' ? '本地程序' : 'HTTP'}</dd>
                  </div>
                )}
              </dl>
            </section>
            <section className="resource-detail-group">
              <h3>来源与位置</h3>
              <dl className="resource-info-sources">
                {detail.resource.sources.map(source => (
                  <div key={`${source.agent_id}/${source.path}`}>
                    <dt>{source.label}</dt>
                    <dd>{source.path}</dd>
                  </div>
                ))}
              </dl>
            </section>
            {detail.resource.import_note && (
              <Notice tone="info" compact>
                {localResourceNote(detail.resource.import_note)}
              </Notice>
            )}
          </>
        )}

        {detail.source === 'saved' && (
          <>
            <section className="resource-detail-group">
              <h3>版本信息</h3>
              <dl className="resource-info-facts">
                <div>
                  <dt>版本</dt>
                  <dd>v{detail.resource.version}</dd>
                </div>
                <div>
                  <dt>保存时间</dt>
                  <dd>{new Date(detail.resource.updated_at_ms).toLocaleString()}</dd>
                </div>
              </dl>
            </section>

            {detail.resource.definition.kind === 'prompt' ? (
              <section className="resource-detail-group">
                <h3>提示词正文</h3>
                <pre className="resource-full-text">{detail.resource.definition.body}</pre>
              </section>
            ) : detail.resource.definition.kind === 'skill' ? (
              api ? (
                <SavedSkillReview
                  key={detail.resource.resource_id}
                  api={api}
                  resource={detail.resource}
                  connected={connected}
                  onChanged={resource => onResourceChanged?.(resource)}
                />
              ) : (
                <section className="resource-detail-group">
                  <h3>技能文件 · {detail.resource.definition.files.length} 项</h3>
                  <ul className="skill-import-files">
                    {detail.resource.definition.files.map(file => (
                      <li key={file.path}>
                        <span>{file.path}</span>
                        <span>{file.byte_length} 字节</span>
                      </li>
                    ))}
                  </ul>
                </section>
              )
            ) : (
              <section className="resource-detail-group">
                <h3>连接配置</h3>
                <dl className="resource-info-facts">
                  <div>
                    <dt>连接方式</dt>
                    <dd>{detail.resource.definition.transport === 'stdio' ? '本地程序' : 'HTTP'}</dd>
                  </div>
                  <div>
                    <dt>{detail.resource.definition.transport === 'stdio' ? '程序' : '地址'}</dt>
                    <dd className="resource-detail-endpoint">
                      {detail.resource.definition.command ?? detail.resource.definition.url}
                    </dd>
                  </div>
                  {detail.resource.definition.transport === 'http' && (
                    <div>
                      <dt>网络范围</dt>
                      <dd>
                        {detail.resource.definition.allow_private_network ? (
                          <StatusChip tone="amber">允许内网/私网访问</StatusChip>
                        ) : (
                          <StatusChip tone="neutral">仅公网地址</StatusChip>
                        )}
                      </dd>
                    </div>
                  )}
                  <div>
                    <dt>私有字段</dt>
                    <dd className="tabular-nums">
                      {detail.resource.definition.args.length} 项参数 ·{' '}
                      {Object.keys(detail.resource.definition.env).length} 个环境变量 ·{' '}
                      {Object.keys(detail.resource.definition.headers).length} 个请求头
                    </dd>
                  </div>
                  {Object.keys(detail.resource.definition.env).length > 0 && (
                    <div>
                      <dt>环境变量</dt>
                      <dd>{Object.keys(detail.resource.definition.env).join('、')}</dd>
                    </div>
                  )}
                  {Object.keys(detail.resource.definition.headers).length > 0 && (
                    <div>
                      <dt>请求头</dt>
                      <dd>{Object.keys(detail.resource.definition.headers).join('、')}</dd>
                    </div>
                  )}
                </dl>
                {detail.resource.definition.transport === 'http' && detail.resource.definition.allow_private_network && (
                  <Notice tone="warning" compact>
                    已允许此服务及其 OAuth 访问局域网/私网地址和代理 Fake-IP（198.18.0.0/15）。
                  </Notice>
                )}
              </section>
            )}
          </>
        )}

        {detail.source === 'observed' && (
          <section className="resource-detail-group">
            <h3>运行观察记录</h3>
            <dl className="resource-info-facts">
              <div>
                <dt>状态</dt>
                <dd>{observationLabel(detail.resource)}</dd>
              </div>
              <div>
                <dt>运行时</dt>
                <dd>
                  {detail.resource.runtime} {detail.resource.runtimeVersion}
                </dd>
              </div>
              <div>
                <dt>任务</dt>
                <dd>{detail.resource.taskTitle}</dd>
              </div>
              <div>
                <dt>任务／运行</dt>
                <dd>
                  {detail.resource.taskId} / {detail.resource.runId}
                </dd>
              </div>
              <div>
                <dt>启动尝试</dt>
                <dd>{detail.resource.attemptId}</dd>
              </div>
              <div>
                <dt>配置来源</dt>
                <dd>
                  {detail.resource.configured === 'inherited'
                    ? '沿用 Agent 原生配置'
                    : detail.resource.configured === 'inherited_plus_pinned'
                      ? '原生配置＋附加已批准资源'
                      : detail.resource.configured === 'disabled'
                        ? '该尝试已禁用'
                        : '未取得配置记录'}
                </dd>
              </div>
              {detail.resource.scope && (
                <div>
                  <dt>范围</dt>
                  <dd>{detail.resource.scope}</dd>
                </div>
              )}
              <div>
                <dt>记录时间</dt>
                <dd>{detail.resource.observedAt ? new Date(detail.resource.observedAt).toLocaleString() : '未报告'}</dd>
              </div>
            </dl>
          </section>
        )}

        {hasRoutingControl && savedResource && api && (
          <OnDemandControls
            api={api}
            resource={savedResource}
            connected={connected}
            routing={routing}
            busy={routingBusy}
            error={routingError}
            onToggle={() => void toggleRouting()}
          />
        )}

        {api &&
          detail.source === 'saved' &&
          detail.resource.definition.kind === 'mcp' &&
          (detail.resource.definition.transport === 'http' ||
            detail.resource.oauth_owned ||
            detail.resource.oauth_enabled) && (
            <McpOAuthControls
              key={detail.resource.resource_id}
              api={api}
              resource={detail.resource}
              connected={connected}
              onPendingChange={setAuthPending}
            />
          )}

        {error && (
          <Notice tone="error" role="alert">
            {error}
          </Notice>
        )}
      </div>

      <ModalFooter>
        {detail.source === 'saved' && (
          <div className="resource-detail-management">
            <Button variant="danger-quiet" onClick={() => onDelete(detail.resource)} disabled={!connected || authPending}>
              移除
            </Button>
            <Button onClick={() => onEdit(detail.resource)} disabled={!connected || authPending}>
              编辑
            </Button>
            {hasRoutingControl && !savedHeld && (
              <div className="resource-detail-footer-toggle">
                <ResourceSwitch
                  checked={routingEnabled}
                  label={
                    kind === 'mcp'
                      ? `${routingEnabled ? '停止按需调用' : '允许按需调用'} ${name}`
                      : `${routingEnabled ? '停用' : '启用'} ${name}`
                  }
                  busy={routingBusy}
                  disabled={!connected || routingBusy || !routing || authPending}
                  onChange={() => void toggleRouting()}
                />
                <span>
                  {kind === 'mcp'
                    ? routingEnabled
                      ? '按需可用'
                      : '未允许'
                    : routingEnabled
                      ? '按需提供'
                      : '已停用'}
                </span>
              </div>
            )}
          </div>
        )}
        {detail.source === 'observed' && onOpenTask && (
          <Button onClick={() => onOpenTask(detail.resource.taskId, detail.resource.runId)}>打开原任务</Button>
        )}
        <Button onClick={onClose} disabled={authPending}>
          关闭
        </Button>
        {detail.source === 'local'
          ? detail.resource.importable && (
              <Button variant="primary" onClick={() => onImport(detail.resource)} disabled={!connected}>
                导入资源库
              </Button>
            )
          : canUse && (
              <Button
                variant="primary"
                onClick={onUse}
                disabled={authPending || (detail.source === 'saved' && detail.resource.skill_import?.held === true)}
              >
                {kind === 'prompt' ? '填入草稿' : '请求使用'}
              </Button>
            )}
      </ModalFooter>
    </Modal>
  );
}
