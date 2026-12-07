import { useId, useState } from 'react';
import { BookOpen, ChevronDown, FileText, RotateCcw, Sparkles } from 'lucide-react';
import { ApiClient, asApiError } from '../api';
import { Button } from '../ui';
import ErrorNotice from '../settings/ErrorNotice';
import NativeMcpMode from './NativeMcpMode';
import { batchRouteResources, resolveSkillsAutoRouting, setSkillsAutoRouting } from './routingClient';
import type { LocalResource, ResourceKind, ResourceRouting, ResourceStatusFilter, ResourceView } from './types';

const SKILL_GUIDE_ITEMS = [
  {
    title: '按任务自动精选并完整注入',
    body: '派发或执行任务时，Lab 根据任务目标从全局已启用的 Skill 中挑选高相关项，把完整 SKILL.md 注入会话，避免全量塞入挤占上下文。',
  },
  {
    title: '全局停用即刻生效',
    body: '直接切换卡片上的启用开关，停用的 Skill 不会再参与任何项目的自动选用；已停用项会轻度置灰方便区分。',
  },
  {
    title: '一次导入，全 Agent 复用',
    body: '导入到 PrismLab 资源库的 Skill 与内置 Skill 一样，跨项目、跨 Claude / Codex / Antigravity / OpenCode / Pi 统一按需提供，无需逐个 Agent 手动拷贝目录。',
  },
] as const;

export default function ResourceGovernanceBar({
  api,
  kind,
  source,
  curatedOpen,
  connected,
  routing,
  localItems,
  savedResources,
  builtinSkillTotal,
  builtinSkillEnabled,
  activeCategory,
  activeCategoryEnabledIds,
  statusFilter,
  onStatusFilterChange,
  onRoutingChange,
  onRefreshAll,
}: {
  api: ApiClient;
  kind: ResourceKind;
  source: 'builtin' | 'local' | 'saved' | 'observed';
  curatedOpen: boolean;
  connected: boolean;
  routing: ResourceRouting | null;
  localItems: LocalResource[] | null;
  savedResources: ResourceView[] | null;
  builtinSkillTotal?: number;
  builtinSkillEnabled?: number;
  activeCategory?: string;
  activeCategoryEnabledIds?: string[];
  statusFilter: ResourceStatusFilter;
  onStatusFilterChange: (next: ResourceStatusFilter) => void;
  onRoutingChange: (next: ResourceRouting | null) => void;
  onRefreshAll: () => void;
}) {
  const [helpOpen, setHelpOpen] = useState(false);
  const [modeBusy, setModeBusy] = useState(false);
  const [batchAction, setBatchAction] = useState<'reset' | 'disable_category' | null>(null);
  const [localVersion, setLocalVersion] = useState(0);
  const [report, setReport] = useState('');
  const [error, setError] = useState('');
  const helpId = useId();

  if (kind === 'mcp') {
    return (
      <NativeMcpMode
        api={api}
        connected={connected}
        localItems={localItems}
        savedResources={savedResources}
        routing={routing}
        onRoutingChange={next => onRoutingChange(next)}
        onImported={onRefreshAll}
      />
    );
  }

  if (kind === 'prompt') {
    const promptCount = (savedResources ?? []).filter(item => item.definition.kind === 'prompt').length;
    return (
      <section className="resource-governance-bar is-prompt" aria-label="提示词模板概览">
        <div className="resource-gov-top">
          <div className="resource-gov-identity">
            <span className="resource-gov-icon" data-kind="prompt" aria-hidden>
              <FileText size={15} />
            </span>
            <div className="resource-gov-title-block">
              <div className="resource-gov-title-row">
                <strong>全局提示词模板</strong>
                <span className="resource-gov-pill">
                  已保存 {promptCount} 个可复用提示词模板 · 适用于所有项目与对话
                </span>
              </div>
              <p className="resource-gov-prompt-hint">
                使用方法：点击卡片查看或编辑正文，在任意对话中可一键填入输入框草稿，不会自动发送。
              </p>
            </div>
          </div>
        </div>
      </section>
    );
  }

  // kind === 'skill'
  void localVersion;
  const skillsAuto = resolveSkillsAutoRouting(routing);
  const savedSkillCount = (savedResources ?? []).filter(item => item.definition.kind === 'skill').length;
  const disabledSkillIds = routing?.skills_off ?? [];
  const showBatchControls = !curatedOpen && (source === 'builtin' || source === 'saved');
  const categoryIds = activeCategoryEnabledIds ?? [];
  const canDisableCategory = source === 'builtin' && !!activeCategory && categoryIds.length > 0;

  async function handleAutoMode(enabled: boolean) {
    if (skillsAuto.enabled === enabled && skillsAuto.source !== 'default') return;
    setModeBusy(true);
    setError('');
    setReport('');
    try {
      const outcome = await setSkillsAutoRouting(api, enabled);
      if (outcome.routing) {
        onRoutingChange(outcome.routing);
      } else {
        setLocalVersion(v => v + 1);
      }
      setReport(
        outcome.persisted === 'server'
          ? enabled
            ? '已切换为「按任务自动选用」，新任务将从全局已启用的 Skill 中自动精选。'
            : '已切换为「仅手动指定」，仅提供你在派工或对话中显式选中的 Skill。'
          : enabled
            ? '已保存本机偏好为「按任务自动选用」（待本地服务同步支持）。'
            : '已保存本机偏好为「仅手动指定」（待本地服务同步支持）。',
      );
    } catch (reason) {
      setError(asApiError(reason).message);
    } finally {
      setModeBusy(false);
    }
  }

  async function handleResetDefaults() {
    if (disabledSkillIds.length === 0) return;
    setBatchAction('reset');
    setError('');
    setReport('');
    try {
      const result = await batchRouteResources(api, { kind: 'skill', action: 'reset_defaults' }, disabledSkillIds);
      if (result.routing) onRoutingChange(result.routing);
      onRefreshAll();
      setReport(
        result.failedIds.length
          ? `已恢复启用 ${result.updatedCount} 项，另有 ${result.failedIds.length} 项未能更新。`
          : `已恢复全部默认启用（共 ${Math.max(result.updatedCount, disabledSkillIds.length)} 项）。`,
      );
    } catch (reason) {
      setError(asApiError(reason).message);
    } finally {
      setBatchAction(null);
    }
  }

  async function handleDisableCategory() {
    if (!activeCategory || categoryIds.length === 0) return;
    setBatchAction('disable_category');
    setError('');
    setReport('');
    try {
      const result = await batchRouteResources(
        api,
        { kind: 'skill', action: 'disable', ids: categoryIds },
        categoryIds,
      );
      if (result.routing) onRoutingChange(result.routing);
      onRefreshAll();
      setReport(
        result.failedIds.length
          ? `已停用「${activeCategory}」下 ${result.updatedCount} 项，另有 ${result.failedIds.length} 项未能更新。`
          : `已停用「${activeCategory}」分类下全部 ${categoryIds.length} 项 Skill。`,
      );
    } catch (reason) {
      setError(asApiError(reason).message);
    } finally {
      setBatchAction(null);
    }
  }

  return (
    <section className="resource-governance-bar" aria-label="全局 Skill 按需选用与默认管控">
      <div className="resource-gov-top">
        <div className="resource-gov-identity">
          <span className="resource-gov-icon" data-kind="skill" aria-hidden>
            <Sparkles size={15} />
          </span>
          <div className="resource-gov-title-block">
            <div className="resource-gov-title-row">
              <strong>全局 Skill 按需选用与默认管控</strong>
              <span className="resource-gov-pill" data-tone={skillsAuto.enabled ? 'live' : 'neutral'}>
                {skillsAuto.enabled ? '按任务自动选用' : '仅手动指定'}
              </span>
              <span className="resource-gov-pill">
                {builtinSkillTotal !== undefined
                  ? `已启用 ${builtinSkillEnabled ?? builtinSkillTotal} / ${builtinSkillTotal} 项内置 · `
                  : ''}
                {savedSkillCount} 项已保存
              </span>
              {skillsAuto.source === 'local' && (
                <span className="resource-gov-pill" data-tone="warning">
                  本机偏好
                </span>
              )}
            </div>
          </div>
        </div>
        <div className="resource-gov-actions">
          <div role="group" aria-label="全局 Skill 选用方式" className="resource-gov-segment">
            <button
              type="button"
              aria-pressed={skillsAuto.enabled}
              disabled={!connected || modeBusy}
              onClick={() => void handleAutoMode(true)}
            >
              按任务自动选用<small>推荐</small>
            </button>
            <button
              type="button"
              aria-pressed={!skillsAuto.enabled}
              disabled={!connected || modeBusy}
              onClick={() => void handleAutoMode(false)}
            >
              仅手动指定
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

      {showBatchControls && (
        <div className="resource-gov-controls">
          <div role="group" aria-label="按启用状态筛选" className="resource-gov-status-filter">
            {(
              [
                ['all', '全部'],
                ['enabled', '已启用'],
                ['disabled', '已停用'],
              ] as const
            ).map(([value, label]) => (
              <button
                key={value}
                type="button"
                aria-pressed={statusFilter === value}
                onClick={() => onStatusFilterChange(value)}
              >
                {label}
                {value === 'disabled' && disabledSkillIds.length > 0 && <span>{disabledSkillIds.length}</span>}
              </button>
            ))}
          </div>
          <div className="resource-gov-batch-actions">
            {canDisableCategory && (
              <Button
                size="sm"
                variant="quiet"
                busy={batchAction === 'disable_category'}
                disabled={!connected || batchAction !== null}
                onClick={() => void handleDisableCategory()}
              >
                全部停用当前分类
              </Button>
            )}
            <Button
              size="sm"
              variant="quiet"
              icon={<RotateCcw size={13} />}
              busy={batchAction === 'reset'}
              disabled={!connected || batchAction !== null || disabledSkillIds.length === 0}
              onClick={() => void handleResetDefaults()}
            >
              恢复全部默认启用
            </Button>
          </div>
        </div>
      )}

      {helpOpen && (
        <div id={helpId} className="resource-gov-guide">
          <ol className="resource-gov-guide-grid">
            {SKILL_GUIDE_ITEMS.map((item, index) => (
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
      {error && <ErrorNotice tone="error" compact role="alert" summary="操作未能完成，请重试。" detail={error} />}
    </section>
  );
}
