import { useEffect, useState } from 'react';
import { ArrowUpRight, ChevronDown, Plus, Settings2, SlidersHorizontal, Users } from 'lucide-react';
import type { ApiClient } from '../api';
import { Button, TextButton } from '../ui';
import AgentAvatar from './AgentAvatar';
import ModelBrandIcon from './ModelBrandIcon';
import ConversationTeamDrawer from './ConversationTeamDrawer';
import CoordinatorBadge from './CoordinatorBadge';
import { AVAILABILITY, instanceRuntimeLabel, modeLabel } from './labels';
import { displayInstanceModel, effectiveInstanceModel, modelTerm } from './runtimeModel';
import type { AgentInstance, ProjectSnapshot } from './types';

export type TeamPanelProps = {
  project: ProjectSnapshot;
  instances: AgentInstance[];
  initializing: boolean;
  disabled: boolean;
  onSetup: () => void;
  onModel: (instanceId: string) => void;
  onSource: (instanceId: string) => void;
  onAuthorization: () => void;
  api?: ApiClient;
  onOpenConversationTeam?: () => void;
  teamScope?: 'global' | 'custom';
};

/** The selected team, separate from task/run status. All actions keep the current conversation's instances. */
export default function TeamPanel({
  project,
  instances,
  initializing,
  disabled,
  onSetup,
  onModel,
  onSource,
  onAuthorization,
  api,
  onOpenConversationTeam,
  teamScope,
}: TeamPanelProps) {
  const [fetchedScope, setFetchedScope] = useState<'global' | 'custom'>('global');
  const [drawerOpen, setDrawerOpen] = useState(false);

  useEffect(() => {
    if (teamScope !== undefined || !api || !project.project_id) return;
    let active = true;
    api.conversationTeamPreferences(project.project_id)
      .then(view => {
        if (!active) return;
        setFetchedScope(view.scope === 'custom' ? 'custom' : 'global');
      })
      .catch(() => { /* Keep default global badge when endpoint is unavailable. */ });
    return () => { active = false; };
  }, [api, project.project_id, teamScope]);

  const effectiveScope = teamScope ?? fetchedScope;
  const canOpenConversationTeam = Boolean(onOpenConversationTeam || api);
  const coordinator = instances.find(item => item.instance_id === project.coordinator?.instance_id);

  function handleOpenConversationTeam() {
    if (onOpenConversationTeam) {
      onOpenConversationTeam();
      return;
    }
    if (api) {
      setDrawerOpen(true);
    }
  }

  function member(id: string, lead = false) {
    const instance = instances.find(item => item.instance_id === id);
    return (
      <article key={id} className={`roster-member${lead ? ' roster-lead' : ''}`}>
        <header>
          <AgentAvatar runtime={instance?.runtime} />
          <div>
            <strong>{instance?.label ?? '实例信息待载入'}</strong>
            <span>{instance ? instanceRuntimeLabel(instance) : '配置状态待核对'}</span>
          </div>
          {lead ? (
            <CoordinatorBadge
              label={instance?.label}
              runtimeLabel={instance ? instanceRuntimeLabel(instance) : null}
              size="sm"
              focusable
            />
          ) : (
            <span className="team-role">执行者</span>
          )}
        </header>
        {instance && (
          <>
            <button
              type="button"
              className="team-model"
              onClick={() => onModel(id)}
              disabled={disabled}
              aria-label={`修改 ${instance.label} 的${modelTerm(instance.runtime)}配置`}
            >
              <span className="team-model-identity">
                <ModelBrandIcon model={effectiveInstanceModel(instance)} size={14} />
                <span>{displayInstanceModel(instance)}</span>
              </span>
              <ChevronDown size={14} strokeWidth={1.75} />
            </button>
            <footer>
              <span
                className={`team-availability ${instance.availability === 'available' ? 'available' : ''}`}
                title={instance.detail ?? undefined}
              >
                <i aria-hidden />
                {AVAILABILITY[instance.availability]}
              </span>
              <button
                type="button"
                className="icon-button"
                aria-label={`配置 ${instance.label} 的来源`}
                title="配置来源"
                onClick={() => onSource(id)}
                disabled={disabled}
              >
                <Settings2 size={16} strokeWidth={1.75} />
              </button>
            </footer>
          </>
        )}
      </article>
    );
  }

  return (
    <section className="team-panel" aria-label="当前对话团队">
      <div className="side-section-heading">
        <div>
          <span className="eyebrow">团队</span>
          <h3>{initializing ? '正在载入…' : `${(project.coordinator ? 1 : 0) + project.executor_ids.length} 位助手`}</h3>
        </div>
        <Button size="sm" variant="quiet" icon={<Plus size={14} strokeWidth={1.75} />} disabled={disabled} onClick={onSetup}>
          配置团队
        </Button>
      </div>

      <div className="team-panel-scope-row">
        <span className="team-panel-scope-badge" data-scope={effectiveScope}>
          {effectiveScope === 'custom' ? '本对话自定义' : '沿用全局'}
        </span>
        <Button
          size="sm"
          variant="quiet"
          className="team-panel-scope-trigger"
          icon={<SlidersHorizontal size={14} strokeWidth={1.75} aria-hidden />}
          disabled={disabled || !canOpenConversationTeam}
          onClick={handleOpenConversationTeam}
        >
          本对话团队
        </Button>
      </div>

      {project.coordinator ? (
        member(project.coordinator.instance_id, true)
      ) : (
        !initializing && (
          <div className="team-empty">
            <Users size={24} strokeWidth={1.75} />
            <h3>还没有主控</h3>
            <Button size="sm" onClick={onSetup} disabled={disabled}>
              选择成员
            </Button>
          </div>
        )
      )}

      {project.executor_ids.length > 0 && (
        <div className={`team-members${coordinator ? ' with-lead' : ''}`} aria-label="执行者">
          {project.executor_ids.map(id => member(id))}
        </div>
      )}

      {!initializing && !project.executor_ids.length && (
        <button type="button" className="team-add" onClick={onSetup} disabled={disabled}>
          <Users size={17} strokeWidth={1.75} />
          <span>
            执行者：自动安排
          </span>
        </button>
      )}

      <div className="team-policy">
        <span>{modeLabel(project.mode)}</span>
        <TextButton disabled={disabled} onClick={onAuthorization}>
          用量设置
          <ArrowUpRight size={14} strokeWidth={1.75} />
        </TextButton>
      </div>

      {api && !onOpenConversationTeam && (
        <ConversationTeamDrawer
          api={api}
          projectId={project.project_id}
          open={drawerOpen}
          connected={!disabled}
          disabled={disabled}
          onClose={() => setDrawerOpen(false)}
          onChanged={view => setFetchedScope(view.scope)}
        />
      )}
    </section>
  );
}
