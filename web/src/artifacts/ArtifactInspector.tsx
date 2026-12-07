import { useId, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import {
  Activity,
  ArrowRight,
  Cpu,
  ExternalLink,
  FileCode2,
  MessageSquareText,
  Quote,
  ShieldCheck,
  Terminal,
  X,
} from 'lucide-react';
import {
  aggregateOrxLines,
  buildSparklinePoints,
  formatBytes,
  formatDurationSec,
  formatMetricValue,
  hasOrxSignals,
  normalizeOrxStream,
  parseOrxLine,
  shortSha256,
  type ArtifactCodeItem,
  type ArtifactEnvInfo,
  type ArtifactLogLine,
  type ArtifactMessageItem,
  type ArtifactReviewNote,
  type ArtifactReviewSeverity,
  type ContextManifestMember,
  type ContextManifestView,
  type OrxAggregatedStream,
  type OrxLogLineInput,
  type RustExperimentMetricStream,
} from './orxClient';

export type ArtifactTabId = 'code' | 'log' | 'messages' | 'env' | 'review';

export interface ArtifactFileTarget {
  path: string;
  line?: number;
  endLine?: number;
}

export interface ArtifactInspectorProps {
  title?: string;
  subtitle?: string | null;
  defaultTab?: ArtifactTabId;
  activeTab?: ArtifactTabId;
  onTabChange?: (tab: ArtifactTabId) => void;
  codeArtifacts?: readonly ArtifactCodeItem[];
  logs?: readonly ArtifactLogLine[];
  metricStream?: OrxAggregatedStream | RustExperimentMetricStream | null;
  messages?: readonly ArtifactMessageItem[];
  environment?: ArtifactEnvInfo | null;
  contextManifest?: ContextManifestView | null;
  reviews?: readonly ArtifactReviewNote[];
  onOpenFile?: (target: ArtifactFileTarget) => void;
  onReferenceFile?: (target: ArtifactFileTarget) => void;
  onClose?: () => void;
  className?: string;
}

const NOT_REPORTED = '原生未报告';
const SPARKLINE_WIDTH = 120;
const SPARKLINE_HEIGHT = 28;

const TABS: readonly {
  id: ArtifactTabId;
  label: string;
  icon: typeof FileCode2;
}[] = [
  { id: 'code', label: '代码', icon: FileCode2 },
  { id: 'log', label: '日志', icon: Terminal },
  { id: 'messages', label: '消息', icon: MessageSquareText },
  { id: 'env', label: '环境', icon: Cpu },
  { id: 'review', label: '评审', icon: ShieldCheck },
];

const SEVERITY_LABEL: Record<ArtifactReviewSeverity, string> = {
  blocker: '阻断',
  major: '重要',
  minor: '次要',
  note: '备注',
};

const DELIVERY_META: Record<string, { label: string; tone: 'success' | 'neutral' | 'warning' | 'danger' }> = {
  delivered: { label: '已送达', tone: 'success' },
  queued: { label: '排队中', tone: 'neutral' },
  writing: { label: '投递中', tone: 'neutral' },
  reconcile: { label: '待核对', tone: 'warning' },
  failed: { label: '失败', tone: 'danger' },
};

function formatClockTime(ms: number | null | undefined): string {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return '—';
  return new Date(ms).toLocaleTimeString('zh-CN', {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
}

function resolveDeliveryMeta(status: string): { label: string; tone: 'success' | 'neutral' | 'warning' | 'danger' } {
  return DELIVERY_META[status] ?? { label: status || '已记录', tone: 'neutral' };
}

function normalizeLogEntries(logs: readonly ArtifactLogLine[]): Array<{
  key: string;
  text: string;
  observedAtMs: number | null;
  stream?: 'stdout' | 'stderr' | 'system';
  isOrx: boolean;
}> {
  return logs.map((entry, index) => {
    const text = typeof entry === 'string' ? entry : entry.text;
    const observedAtMs =
      typeof entry === 'string'
        ? null
        : typeof entry.observedAtMs === 'number' && Number.isFinite(entry.observedAtMs)
          ? entry.observedAtMs
          : null;
    const stream = typeof entry === 'string' ? undefined : entry.stream;
    const id = typeof entry === 'string' ? `log-${index}` : entry.id ?? `log-${index}`;
    return {
      key: id,
      text,
      observedAtMs,
      stream,
      isOrx: parseOrxLine(text) !== null,
    };
  });
}

function formatLineAnchor(path: string, line?: number | null, endLine?: number | null): string {
  if (typeof line === 'number' && Number.isFinite(line) && line > 0) {
    if (typeof endLine === 'number' && Number.isFinite(endLine) && endLine > line) {
      return `${path}:${line}-${endLine}`;
    }
    return `${path}:${line}`;
  }
  return path;
}

function manifestMembersOf(manifest: ContextManifestView): readonly ContextManifestMember[] {
  return manifest.members ?? manifest.team_members ?? [];
}

/**
 * Optional Five-Tab Research Artifact Inspector (`代码 / 日志 / 消息 / 环境 / 评审`).
 * Strict CSP: zero inline styles, native `<progress>` and pure SVG `<polyline>` sparklines,
 * truthful empty states (never fabricates ETA or metrics).
 */
export default function ArtifactInspector({
  title = '研究工件检查器',
  subtitle = null,
  defaultTab = 'code',
  activeTab,
  onTabChange,
  codeArtifacts = [],
  logs = [],
  metricStream = null,
  messages = [],
  environment = null,
  contextManifest = null,
  reviews = [],
  onOpenFile,
  onReferenceFile,
  onClose,
  className,
}: ArtifactInspectorProps) {
  const baseId = useId();
  const [uncontrolledTab, setUncontrolledTab] = useState<ArtifactTabId>(defaultTab);
  const currentTab = activeTab ?? uncontrolledTab;
  const tabRefs = useRef<Partial<Record<ArtifactTabId, HTMLButtonElement | null>>>({});

  const normalizedLogs = useMemo(() => normalizeLogEntries(logs), [logs]);

  const resolvedOrxStream = useMemo<OrxAggregatedStream>(() => {
    const provided = normalizeOrxStream(metricStream);
    if (hasOrxSignals(provided)) return provided;

    const inputs: OrxLogLineInput[] = normalizedLogs.map(entry =>
      entry.observedAtMs !== null
        ? { line: entry.text, observedAtMs: entry.observedAtMs }
        : entry.text,
    );
    return aggregateOrxLines(inputs);
  }, [metricStream, normalizedLogs]);

  const sortedMessages = useMemo(() => {
    return messages
      .map((item, index) => ({ item, index }))
      .sort((a, b) => {
        const ta = a.item.timestampMs;
        const tb = b.item.timestampMs;
        if (typeof ta === 'number' && typeof tb === 'number' && ta !== tb) {
          return ta - tb;
        }
        return a.index - b.index;
      })
      .map(entry => entry.item);
  }, [messages]);

  const manifestSkillsSplit = useMemo(() => {
    if (!contextManifest) {
      return { fullInjected: [], onDemand: [] };
    }
    const fullInjected = contextManifest.skills.filter(skill => skill.delivery_mode === 'full_injected');
    const onDemand = contextManifest.skills.filter(skill => skill.delivery_mode === 'on_demand_reference');
    return { fullInjected, onDemand };
  }, [contextManifest]);

  const reviewCounts = useMemo(() => {
    const counts: Record<ArtifactReviewSeverity, number> = {
      blocker: 0,
      major: 0,
      minor: 0,
      note: 0,
    };
    for (const review of reviews) {
      counts[review.severity] += 1;
    }
    return counts;
  }, [reviews]);

  const tabCounts: Record<ArtifactTabId, number> = {
    code: codeArtifacts.length,
    log: resolvedOrxStream.series.length > 0 ? resolvedOrxStream.series.length : normalizedLogs.length,
    messages: sortedMessages.length,
    env: contextManifest ? contextManifest.skills.length + contextManifest.materials.length + contextManifest.mcp_servers.length : 0,
    review: reviews.length,
  };

  function selectTab(next: ArtifactTabId, moveFocus = false) {
    if (activeTab === undefined) {
      setUncontrolledTab(next);
    }
    onTabChange?.(next);
    if (moveFocus) {
      tabRefs.current[next]?.focus();
    }
  }

  function handleTabKeyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let nextIndex: number | null = null;
    if (event.key === 'ArrowRight') {
      nextIndex = (index + 1) % TABS.length;
    } else if (event.key === 'ArrowLeft') {
      nextIndex = (index - 1 + TABS.length) % TABS.length;
    } else if (event.key === 'Home') {
      nextIndex = 0;
    } else if (event.key === 'End') {
      nextIndex = TABS.length - 1;
    }

    if (nextIndex !== null) {
      event.preventDefault();
      selectTab(TABS[nextIndex]!.id, true);
    }
  }

  const showOrxCard = hasOrxSignals(resolvedOrxStream);
  const progress = resolvedOrxStream.progress;
  const progressPercent =
    progress && progress.total > 0
      ? Math.min(100, Math.max(0, Math.round((progress.done / progress.total) * 100)))
      : null;

  const panelId = `${baseId}-panel-${currentTab}`;
  const activeTabButtonId = `${baseId}-tab-${currentTab}`;

  return (
    <section
      className={className ? `artifact-inspector ${className}` : 'artifact-inspector'}
      aria-label={title}
    >
      <header className="ainsp-header">
        <div className="ainsp-heading">
          <h3 className="ainsp-title">{title}</h3>
          {subtitle && <p className="ainsp-subtitle">{subtitle}</p>}
        </div>
        {onClose && (
          <button
            type="button"
            className="ainsp-icon-btn"
            onClick={onClose}
            aria-label="关闭研究工件检查器"
          >
            <X size={14} aria-hidden="true" />
          </button>
        )}
      </header>

      <div className="ainsp-tabs" role="tablist" aria-label="研究工件检查器标签">
        {TABS.map((item, index) => {
          const Icon = item.icon;
          const isActive = currentTab === item.id;
          const count = tabCounts[item.id];
          return (
            <button
              key={item.id}
              ref={node => {
                tabRefs.current[item.id] = node;
              }}
              id={`${baseId}-tab-${item.id}`}
              type="button"
              role="tab"
              aria-selected={isActive}
              aria-controls={`${baseId}-panel-${item.id}`}
              tabIndex={isActive ? 0 : -1}
              data-active={isActive ? 'true' : undefined}
              className="ainsp-tab"
              onClick={() => selectTab(item.id)}
              onKeyDown={event => handleTabKeyDown(event, index)}
            >
              <Icon size={13} className="ainsp-tab-icon" aria-hidden="true" />
              <span className="ainsp-tab-label">{item.label}</span>
              {count > 0 && <span className="ainsp-tab-count">{count}</span>}
            </button>
          );
        })}
      </div>

      <div
        id={panelId}
        role="tabpanel"
        aria-labelledby={activeTabButtonId}
        tabIndex={0}
        className="ainsp-body"
      >
        {currentTab === 'code' && (
          <div className="ainsp-pane" data-pane="code">
            {codeArtifacts.length === 0 ? (
              <p className="ainsp-empty">当前运行暂无代码产物或文件改动记录。</p>
            ) : (
              <ul className="ainsp-list">
                {codeArtifacts.map((artifact, index) => {
                  const hasAdditions =
                    typeof artifact.additions === 'number' && Number.isFinite(artifact.additions);
                  const hasDeletions =
                    typeof artifact.deletions === 'number' && Number.isFinite(artifact.deletions);
                  return (
                    <li key={artifact.id ?? `${artifact.path}-${index}`} className="ainsp-card">
                      <div className="ainsp-card-head">
                        <div className="ainsp-code-meta">
                          <span className="ainsp-path-pill" title={artifact.path}>
                            {artifact.path}
                          </span>
                          {artifact.language && (
                            <span className="ainsp-pill">{artifact.language}</span>
                          )}
                          {(hasAdditions || hasDeletions) && (
                            <span className="ainsp-diff-stats">
                              {hasAdditions && (
                                <span className="ainsp-diff-add">+{artifact.additions}</span>
                              )}
                              {hasDeletions && (
                                <span className="ainsp-diff-del">-{artifact.deletions}</span>
                              )}
                            </span>
                          )}
                        </div>
                        {(onOpenFile || onReferenceFile) && (
                          <div className="ainsp-card-actions">
                            {onOpenFile && (
                              <button
                                type="button"
                                className="ainsp-action"
                                onClick={() => onOpenFile({ path: artifact.path })}
                              >
                                <ExternalLink size={12} aria-hidden="true" />
                                <span>打开文件</span>
                              </button>
                            )}
                            {onReferenceFile && (
                              <button
                                type="button"
                                className="ainsp-action"
                                onClick={() => onReferenceFile({ path: artifact.path })}
                              >
                                <Quote size={12} aria-hidden="true" />
                                <span>引用到对话</span>
                              </button>
                            )}
                          </div>
                        )}
                      </div>
                      {artifact.summary && (
                        <p className="ainsp-card-summary">{artifact.summary}</p>
                      )}
                      {artifact.snippet && (
                        <pre className="ainsp-code-snippet">
                          <code>{artifact.snippet}</code>
                        </pre>
                      )}
                    </li>
                  );
                })}
              </ul>
            )}
          </div>
        )}

        {currentTab === 'log' && (
          <div className="ainsp-pane" data-pane="log">
            {showOrxCard && (
              <section className="ainsp-orx-card" aria-label="::orx:: 实验指标卡">
                <header className="ainsp-section-head">
                  <div className="ainsp-section-title-group">
                    <Activity size={13} className="ainsp-live-icon" aria-hidden="true" />
                    <h4 className="ainsp-kicker">::orx:: 实验指标卡</h4>
                  </div>
                  {resolvedOrxStream.latestStatus && (
                    <span className="ainsp-pill" data-tone="live">
                      {resolvedOrxStream.latestStatus.phase}
                    </span>
                  )}
                </header>

                {resolvedOrxStream.latestStatus?.note && (
                  <p className="ainsp-status-note">
                    {resolvedOrxStream.latestStatus.note}
                    {resolvedOrxStream.latestStatus.observedAtMs > 0 && (
                      <span className="ainsp-meta-time">
                        {' '}
                        · {formatClockTime(resolvedOrxStream.latestStatus.observedAtMs)}
                      </span>
                    )}
                  </p>
                )}

                {progress && (
                  <div className="ainsp-progress-block">
                    <div className="ainsp-progress-head">
                      <span className="ainsp-mono">
                        {formatMetricValue(progress.done)} / {formatMetricValue(progress.total)}
                        {progress.unit ? ` ${progress.unit}` : ''}
                      </span>
                      <span className="ainsp-mono ainsp-muted">
                        {progressPercent !== null ? `${progressPercent}%` : '—'}
                      </span>
                    </div>
                    <progress
                      className="ainsp-progress"
                      value={Math.min(progress.done, progress.total)}
                      max={progress.total}
                      aria-label="实验进度"
                    />
                    <div className="ainsp-eta-row">
                      <span className="ainsp-eta-item">
                        预计剩余：
                        <span className="ainsp-mono">
                          {progress.estimatedEtaSec !== null
                            ? formatDurationSec(progress.estimatedEtaSec)
                            : '未足够样本计算'}
                        </span>
                      </span>
                      {progress.reportedEtaSec !== null && (
                        <span className="ainsp-eta-item">
                          实验自报 ETA：
                          <span className="ainsp-mono">
                            {formatDurationSec(progress.reportedEtaSec)}
                          </span>
                        </span>
                      )}
                    </div>
                  </div>
                )}

                {resolvedOrxStream.series.length > 0 && (
                  <div className="ainsp-table-wrap">
                    <table className="ainsp-metric-table">
                      <thead>
                        <tr>
                          <th scope="col">指标</th>
                          <th scope="col">最新</th>
                          <th scope="col">范围</th>
                          <th scope="col">趋势</th>
                        </tr>
                      </thead>
                      <tbody>
                        {resolvedOrxStream.series.map(series => {
                          const pointsAttr = buildSparklinePoints(
                            series.points,
                            SPARKLINE_WIDTH,
                            SPARKLINE_HEIGHT,
                          );
                          return (
                            <tr key={series.name}>
                              <td className="ainsp-metric-name" title={series.name}>
                                {series.name}
                              </td>
                              <td className="ainsp-mono">{formatMetricValue(series.latest)}</td>
                              <td className="ainsp-mono ainsp-muted">
                                {formatMetricValue(series.min)} – {formatMetricValue(series.max)}
                              </td>
                              <td className="ainsp-sparkline-cell">
                                <svg
                                  className="ainsp-sparkline"
                                  viewBox={`0 0 ${SPARKLINE_WIDTH} ${SPARKLINE_HEIGHT}`}
                                  role="img"
                                  aria-label={`${series.name} 趋势曲线，共 ${series.points.length} 个观测点`}
                                >
                                  <polyline
                                    className="ainsp-sparkline-line"
                                    fill="none"
                                    points={pointsAttr}
                                  />
                                </svg>
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                    {resolvedOrxStream.droppedSeries > 0 && (
                      <p className="ainsp-caption">
                        已达指标序列上限，忽略 {resolvedOrxStream.droppedSeries} 条新增序列。
                      </p>
                    )}
                  </div>
                )}

                {resolvedOrxStream.artifacts.length > 0 && (
                  <div className="ainsp-subsection">
                    <span className="ainsp-subkicker">声明产物</span>
                    <ul className="ainsp-artifact-list">
                      {resolvedOrxStream.artifacts.map(item => (
                        <li key={item.path} className="ainsp-artifact-row">
                          <div className="ainsp-artifact-info">
                            <span className="ainsp-path-pill" title={item.path}>
                              {item.path}
                            </span>
                            {item.kind && <span className="ainsp-pill">{item.kind}</span>}
                            {item.label && <span className="ainsp-muted">{item.label}</span>}
                          </div>
                          {onOpenFile && (
                            <button
                              type="button"
                              className="ainsp-action"
                              onClick={() => onOpenFile({ path: item.path })}
                            >
                              打开文件
                            </button>
                          )}
                        </li>
                      ))}
                    </ul>
                  </div>
                )}
              </section>
            )}

            {normalizedLogs.length > 0 ? (
              <section className="ainsp-log-section" aria-label="原始执行日志">
                <header className="ainsp-section-head">
                  <h4 className="ainsp-kicker">原始执行日志</h4>
                  <span className="ainsp-mono ainsp-muted">{normalizedLogs.length} 行</span>
                </header>
                <ol className="ainsp-log-list">
                  {normalizedLogs.map((entry, idx) => (
                    <li
                      key={entry.key}
                      className="ainsp-log-line"
                      data-orx={entry.isOrx ? 'true' : undefined}
                      data-stream={entry.stream}
                    >
                      <span className="ainsp-log-num" aria-hidden="true">
                        {idx + 1}
                      </span>
                      {entry.observedAtMs !== null && (
                        <span className="ainsp-log-time">
                          {formatClockTime(entry.observedAtMs)}
                        </span>
                      )}
                      <span className="ainsp-log-text">{entry.text}</span>
                    </li>
                  ))}
                </ol>
              </section>
            ) : (
              !showOrxCard && (
                <p className="ainsp-empty">当前运行暂无执行日志或 ::orx:: 指标输出。</p>
              )
            )}
          </div>
        )}

        {currentTab === 'messages' && (
          <div className="ainsp-pane" data-pane="messages">
            {sortedMessages.length === 0 ? (
              <p className="ainsp-empty">当前运行暂无跨 Agent 协作消息记录。</p>
            ) : (
              <ol className="ainsp-list">
                {sortedMessages.map(msg => {
                  const delivery = resolveDeliveryMeta(msg.deliveryStatus);
                  return (
                    <li key={msg.id} className="ainsp-card ainsp-message-card">
                      <div className="ainsp-message-head">
                        <div className="ainsp-message-route">
                          <span className="ainsp-actor">{msg.senderLabel}</span>
                          <ArrowRight size={12} className="ainsp-route-arrow" aria-hidden="true" />
                          <span className="ainsp-actor">{msg.receiverLabel}</span>
                          {msg.kindLabel && <span className="ainsp-pill">{msg.kindLabel}</span>}
                        </div>
                        <div className="ainsp-message-meta">
                          <span className="ainsp-pill" data-tone={delivery.tone}>
                            {delivery.label}
                          </span>
                          <span className="ainsp-meta-time">
                            {formatClockTime(msg.timestampMs)}
                          </span>
                        </div>
                      </div>
                      <p className="ainsp-message-text">{msg.text}</p>
                    </li>
                  );
                })}
              </ol>
            )}
          </div>
        )}

        {currentTab === 'env' && (
          <div className="ainsp-pane" data-pane="env">
            {!environment && !contextManifest ? (
              <p className="ainsp-empty">当前运行暂无环境元数据或 ContextManifest 审计清单。</p>
            ) : (
              <>
                <section className="ainsp-card" aria-label="运行环境元数据">
                  <header className="ainsp-section-head">
                    <h4 className="ainsp-kicker">运行环境</h4>
                    {environment?.runId && (
                      <span className="ainsp-mono ainsp-muted">{environment.runId}</span>
                    )}
                  </header>
                  {environment ? (
                    <dl className="ainsp-facts">
                      <div>
                        <dt>运行时</dt>
                        <dd>{environment.runtime?.trim() || NOT_REPORTED}</dd>
                      </div>
                      <div>
                        <dt>模型</dt>
                        <dd>{environment.model?.trim() || NOT_REPORTED}</dd>
                      </div>
                      <div>
                        <dt>思考深度</dt>
                        <dd>{environment.reasoningEffort?.trim() || NOT_REPORTED}</dd>
                      </div>
                      <div>
                        <dt>工作目录</dt>
                        <dd title={environment.workingDir ?? undefined}>
                          {environment.workingDir?.trim() || NOT_REPORTED}
                        </dd>
                      </div>
                      {environment.sessionId && (
                        <div>
                          <dt>原生会话</dt>
                          <dd title={environment.sessionId}>{environment.sessionId}</dd>
                        </div>
                      )}
                      {typeof environment.startedAtMs === 'number' &&
                        Number.isFinite(environment.startedAtMs) && (
                          <div>
                            <dt>启动时间</dt>
                            <dd>{formatClockTime(environment.startedAtMs)}</dd>
                          </div>
                        )}
                    </dl>
                  ) : (
                    <p className="ainsp-caption">本次运行未附带环境元数据。</p>
                  )}
                </section>

                <section className="ainsp-card" aria-label="ContextManifest 审计面板">
                  <header className="ainsp-section-head">
                    <h4 className="ainsp-kicker">ContextManifest 审计</h4>
                    {contextManifest && (
                      <div className="ainsp-manifest-badges">
                        <span
                          className="ainsp-pill ainsp-mono"
                          title={contextManifest.digest_sha256 ?? '未提供 SHA-256 摘要'}
                        >
                          sha256:{shortSha256(contextManifest.digest_sha256)}
                        </span>
                        <span className="ainsp-pill ainsp-mono">
                          {formatBytes(contextManifest.total_injected_bytes)}
                        </span>
                        {contextManifest.truncated && (
                          <span className="ainsp-pill" data-tone="warning">
                            已裁剪
                          </span>
                        )}
                      </div>
                    )}
                  </header>

                  {!contextManifest ? (
                    <p className="ainsp-caption">本次运行暂无冻结的 ContextManifest 清单。</p>
                  ) : (
                    <div className="ainsp-manifest-body">
                      <dl className="ainsp-facts">
                        <div>
                          <dt>Run ID</dt>
                          <dd>{contextManifest.run_id}</dd>
                        </div>
                        <div>
                          <dt>已注入总字节</dt>
                          <dd>
                            {formatBytes(contextManifest.total_injected_bytes)} (
                            {contextManifest.total_injected_bytes} B)
                          </dd>
                        </div>
                        {contextManifest.executor_instance && (
                          <div>
                            <dt>执行实例</dt>
                            <dd>{contextManifest.executor_instance}</dd>
                          </div>
                        )}
                        {typeof contextManifest.revision === 'number' && (
                          <div>
                            <dt>任务修订</dt>
                            <dd>r{contextManifest.revision}</dd>
                          </div>
                        )}
                      </dl>

                      {manifestMembersOf(contextManifest).length > 0 && (
                        <div className="ainsp-subsection">
                          <span className="ainsp-subkicker">
                            可见团队成员（{manifestMembersOf(contextManifest).length}）
                          </span>
                          <ul className="ainsp-manifest-list">
                            {manifestMembersOf(contextManifest).map(member => (
                              <li key={member.instance_id} className="ainsp-manifest-row">
                                <span className="ainsp-manifest-primary">
                                  {member.display_name || member.instance_id}
                                </span>
                                <span className="ainsp-pill">{member.role}</span>
                                {member.model && (
                                  <span className="ainsp-mono ainsp-muted">{member.model}</span>
                                )}
                              </li>
                            ))}
                          </ul>
                        </div>
                      )}

                      <div className="ainsp-subsection" data-section="skills-full">
                        <span className="ainsp-subkicker">
                          已全量注入（{manifestSkillsSplit.fullInjected.length}）
                        </span>
                        {manifestSkillsSplit.fullInjected.length === 0 ? (
                          <p className="ainsp-caption">无全量注入的 Skill。</p>
                        ) : (
                          <ul className="ainsp-manifest-list">
                            {manifestSkillsSplit.fullInjected.map(skill => (
                              <li
                                key={`full-${skill.skill_id}-${skill.reference_path}`}
                                className="ainsp-manifest-row"
                              >
                                <div className="ainsp-manifest-skill-info">
                                  <span className="ainsp-manifest-primary">
                                    {skill.skill_id}
                                    {skill.version ? `@${skill.version}` : ''}
                                  </span>
                                  <span className="ainsp-mono ainsp-muted">
                                    {skill.reference_path}
                                  </span>
                                </div>
                                <div className="ainsp-manifest-skill-meta">
                                  {skill.core_sha256 && (
                                    <span className="ainsp-mono ainsp-muted" title={skill.core_sha256}>
                                      #{shortSha256(skill.core_sha256, 8)}
                                    </span>
                                  )}
                                  <span className="ainsp-pill ainsp-mono" data-tone="success">
                                    {formatBytes(skill.injected_bytes)}
                                  </span>
                                </div>
                              </li>
                            ))}
                          </ul>
                        )}
                      </div>

                      <div className="ainsp-subsection" data-section="skills-ondemand">
                        <span className="ainsp-subkicker">
                          按需引用 (0 bytes)（{manifestSkillsSplit.onDemand.length}）
                        </span>
                        {manifestSkillsSplit.onDemand.length === 0 ? (
                          <p className="ainsp-caption">无按需引用的 Skill。</p>
                        ) : (
                          <ul className="ainsp-manifest-list">
                            {manifestSkillsSplit.onDemand.map(skill => (
                              <li
                                key={`ref-${skill.skill_id}-${skill.reference_path}`}
                                className="ainsp-manifest-row"
                              >
                                <div className="ainsp-manifest-skill-info">
                                  <span className="ainsp-manifest-primary">
                                    {skill.skill_id}
                                    {skill.version ? `@${skill.version}` : ''}
                                  </span>
                                  <span className="ainsp-mono ainsp-muted">
                                    {skill.reference_path}
                                  </span>
                                </div>
                                <span className="ainsp-pill ainsp-mono">0 B</span>
                              </li>
                            ))}
                          </ul>
                        )}
                      </div>

                      <div className="ainsp-subsection" data-section="mcp-servers">
                        <span className="ainsp-subkicker">
                          已获准 MCP 服务器（{contextManifest.mcp_servers.length}）
                        </span>
                        {contextManifest.mcp_servers.length === 0 ? (
                          <p className="ainsp-caption">本次运行未挂载 MCP 服务器。</p>
                        ) : (
                          <ul className="ainsp-manifest-list">
                            {contextManifest.mcp_servers.map(server => (
                              <li key={server.server_id} className="ainsp-manifest-row">
                                <div className="ainsp-manifest-skill-info">
                                  <span className="ainsp-manifest-primary">
                                    {server.display_name || server.server_id}
                                  </span>
                                  {server.tools.length > 0 && (
                                    <span className="ainsp-mono ainsp-muted">
                                      {server.tools.join(', ')}
                                    </span>
                                  )}
                                </div>
                                <span className="ainsp-pill ainsp-mono">
                                  {formatBytes(server.injected_bytes)}
                                </span>
                              </li>
                            ))}
                          </ul>
                        )}
                      </div>

                      <div className="ainsp-subsection" data-section="materials">
                        <span className="ainsp-subkicker">
                          输入材料（{contextManifest.materials.length}）
                        </span>
                        {contextManifest.materials.length === 0 ? (
                          <p className="ainsp-caption">本次运行未附带版本化材料。</p>
                        ) : (
                          <ul className="ainsp-manifest-list">
                            {contextManifest.materials.map(material => (
                              <li
                                key={`${material.material_id}@v${material.version}`}
                                className="ainsp-manifest-row"
                              >
                                <div className="ainsp-manifest-skill-info">
                                  <span className="ainsp-manifest-primary">
                                    {material.display_name}
                                  </span>
                                  <span className="ainsp-mono ainsp-muted">
                                    v{material.version} · #{shortSha256(material.content_sha256, 8)}
                                  </span>
                                </div>
                                <span className="ainsp-pill ainsp-mono">
                                  {formatBytes(material.injected_bytes)}
                                </span>
                              </li>
                            ))}
                          </ul>
                        )}
                      </div>
                    </div>
                  )}
                </section>
              </>
            )}
          </div>
        )}

        {currentTab === 'review' && (
          <div className="ainsp-pane" data-pane="review">
            {reviews.length === 0 ? (
              <p className="ainsp-empty">当前运行尚无独立评审记录。</p>
            ) : (
              <>
                <div className="ainsp-review-summary" aria-label="评审严重性统计">
                  {(['blocker', 'major', 'minor', 'note'] as const).map(severity =>
                    reviewCounts[severity] > 0 ? (
                      <span
                        key={severity}
                        className="ainsp-severity-pill"
                        data-severity={severity}
                      >
                        {SEVERITY_LABEL[severity]} {reviewCounts[severity]}
                      </span>
                    ) : null,
                  )}
                </div>

                <ul className="ainsp-list">
                  {reviews.map(note => {
                    const anchorLabel = note.evidencePath
                      ? formatLineAnchor(note.evidencePath, note.evidenceLine, note.evidenceEndLine)
                      : null;
                    return (
                      <li
                        key={note.id}
                        className="ainsp-card ainsp-review-card"
                        data-severity={note.severity}
                      >
                        <div className="ainsp-review-head">
                          <span className="ainsp-severity-pill" data-severity={note.severity}>
                            {SEVERITY_LABEL[note.severity]}
                          </span>
                          <span className="ainsp-review-reviewer">{note.reviewerLabel}</span>
                          {note.reviewedAtMs !== null && note.reviewedAtMs !== undefined && (
                            <span className="ainsp-meta-time">
                              {formatClockTime(note.reviewedAtMs)}
                            </span>
                          )}
                        </div>
                        <p className="ainsp-review-summary-text">{note.summary}</p>
                        {anchorLabel && (
                          <div className="ainsp-review-evidence">
                            <span className="ainsp-review-label">证据</span>
                            {onOpenFile && note.evidencePath ? (
                              <button
                                type="button"
                                className="ainsp-anchor-btn"
                                onClick={() =>
                                  onOpenFile({
                                    path: note.evidencePath!,
                                    line: note.evidenceLine ?? undefined,
                                    endLine: note.evidenceEndLine ?? undefined,
                                  })
                                }
                              >
                                {anchorLabel}
                              </button>
                            ) : (
                              <span className="ainsp-path-pill">{anchorLabel}</span>
                            )}
                          </div>
                        )}
                        {note.evidenceExcerpt && (
                          <pre className="ainsp-code-snippet">
                            <code>{note.evidenceExcerpt}</code>
                          </pre>
                        )}
                        {note.suggestion && (
                          <p className="ainsp-review-suggestion">
                            <span className="ainsp-review-label">建议</span>
                            <span>{note.suggestion}</span>
                          </p>
                        )}
                      </li>
                    );
                  })}
                </ul>
              </>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
