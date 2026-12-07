import { useId, useMemo, useRef, useState, type KeyboardEvent } from 'react';
import {
  Activity,
  ArrowLeft,
  BarChart3,
  BookOpen,
  ClipboardList,
  FolderOpen,
  Layers3,
  Share2,
} from 'lucide-react';
import type { ApiClient, ApiError } from '../api';
import type { Project, ProjectSnapshot } from '../chat/types';
import type { WorkspaceFileTarget } from '../files/types';
import SharedMaterialWorkspace from '../materials/SharedMaterialWorkspace';
import MonitorWorkspace, { type MonitorAttention, type MonitorFilter } from '../monitor/MonitorWorkspace';
import { PageActionsTarget } from '../shell/PageActions';
import type { ConfigurationSettingsRequest } from '../shell/useConfigurationReturn';
import TaskWorkbench, { type WorkbenchView } from '../TaskWorkbench';
import { Button, EmptyState } from '../ui';

export type TaskCenterTab = 'tasks' | 'monitor' | 'plans' | 'materials';
export type TaskCenterMonitorSubView = 'monitor' | 'usage';
export type TaskCenterMaterialsSubView = 'shared' | 'sessions' | 'workspace';

export type TaskCenterWorkspaceProps = {
  api: ApiClient;
  conversationApi: ApiClient;
  token: string;
  reconnect: (token: string) => void;
  connected: boolean;
  project: ProjectSnapshot | null;
  projects: readonly Project[];
  activeTab: TaskCenterTab;
  onTabChange: (tab: TaskCenterTab) => void;
  monitorView: TaskCenterMonitorSubView;
  onMonitorViewChange: (view: TaskCenterMonitorSubView) => void;
  monitorConversationId?: string;
  monitorFilter?: MonitorFilter;
  materialsSubView: TaskCenterMaterialsSubView;
  onMaterialsSubViewChange: (view: TaskCenterMaterialsSubView) => void;
  initialTaskId?: string;
  initialRunId?: string;
  preserveTasksWorkbench?: boolean;
  visible?: boolean;
  interactionLocked?: boolean;
  backDisabled?: boolean;
  onBackToChat?: () => void;
  onChooseProject?: () => void;
  onSelectProject?: (projectId: string) => void;
  onConfigureChannels?: (request: ConfigurationSettingsRequest) => void;
  onOpenFile?: (target: WorkspaceFileTarget) => void;
  onMonitorConversation: (conversationId: string) => void;
  onMonitorAttention?: (conversationId: string, kind: MonitorAttention) => void;
  onMonitorTask: (conversationId: string, taskId: string) => void;
  onPendingChange?: (pending: boolean) => void;
  onFailure: (error: ApiError) => void;
};

type MainTabSpec = {
  id: TaskCenterTab;
  label: string;
  icon: typeof ClipboardList;
};

const MAIN_TABS: readonly MainTabSpec[] = [
  { id: 'tasks', label: '全部任务与运行', icon: ClipboardList },
  { id: 'monitor', label: '监控与用量', icon: Activity },
  { id: 'plans', label: '计划与模板', icon: BookOpen },
  { id: 'materials', label: '共享资料与会话', icon: Layers3 },
];

const MONITOR_VIEWS: readonly { id: TaskCenterMonitorSubView; label: string; icon: typeof Activity }[] = [
  { id: 'monitor', label: '跨对话监控', icon: Activity },
  { id: 'usage', label: '用量统计', icon: BarChart3 },
];

const MATERIALS_VIEWS: readonly { id: TaskCenterMaterialsSubView; label: string; icon: typeof Share2 }[] = [
  { id: 'shared', label: '共享资料', icon: Share2 },
  { id: 'sessions', label: 'Lab 会话', icon: Layers3 },
  { id: 'workspace', label: '工作区信息', icon: FolderOpen },
];

function formatProjectSubtitle(project: ProjectSnapshot | null): string {
  if (!project) return '尚未选择项目';
  const rawName = project.name?.trim() ?? '';
  const workspaceLabel =
    project.is_scratch && (!rawName || rawName === '快速对话' || rawName === '快捷对话')
      ? '独立对话'
      : rawName || '本地工作区';
  const convName = project.conversation_name?.trim();
  if (convName && convName !== workspaceLabel) {
    return `${workspaceLabel} · ${convName}`;
  }
  return workspaceLabel;
}

export default function TaskCenterWorkspace({
  api,
  conversationApi,
  token,
  reconnect,
  connected,
  project,
  projects,
  activeTab,
  onTabChange,
  monitorView,
  onMonitorViewChange,
  monitorConversationId,
  monitorFilter = 'all',
  materialsSubView,
  onMaterialsSubViewChange,
  initialTaskId,
  initialRunId,
  preserveTasksWorkbench = false,
  visible = true,
  interactionLocked = false,
  backDisabled = false,
  onBackToChat,
  onChooseProject,
  onSelectProject,
  onConfigureChannels,
  onOpenFile,
  onMonitorConversation,
  onMonitorAttention,
  onMonitorTask,
  onPendingChange,
  onFailure,
}: TaskCenterWorkspaceProps) {
  const baseId = useId();
  const [localPageActions, setLocalPageActions] = useState<HTMLElement | null>(null);
  const tabRefs = useRef<Partial<Record<TaskCenterTab, HTMLButtonElement | null>>>({});

  const sharedConnection = useMemo(() => ({ token, reconnect }), [token, reconnect]);
  const subtitle = formatProjectSubtitle(project);
  const scopeKey = project
    ? `${project.project_id}:${project.conversation_id ?? project.default_conversation_id ?? 'default'}`
    : 'none';

  const workbenchView: WorkbenchView | null =
    activeTab === 'tasks'
      ? 'tasks'
      : activeTab === 'plans'
        ? 'customization'
        : activeTab === 'materials' && materialsSubView === 'sessions'
          ? 'sessions'
          : activeTab === 'materials' && materialsSubView === 'workspace'
            ? 'workspace'
            : null;

  const isWorkbenchActive = workbenchView !== null;
  const shouldMountWorkbench = Boolean(project) && (isWorkbenchActive || preserveTasksWorkbench);
  const effectiveWorkbenchView: WorkbenchView = workbenchView ?? 'tasks';
  const selectableProjects = useMemo(
    () => projects.filter(item => !item.is_scratch).slice(0, 6),
    [projects],
  );

  function handleTabKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const currentIndex = MAIN_TABS.findIndex(item => item.id === activeTab);
    if (currentIndex < 0) return;
    let nextIndex: number | null = null;
    if (event.key === 'ArrowRight') nextIndex = (currentIndex + 1) % MAIN_TABS.length;
    else if (event.key === 'ArrowLeft') nextIndex = (currentIndex - 1 + MAIN_TABS.length) % MAIN_TABS.length;
    else if (event.key === 'Home') nextIndex = 0;
    else if (event.key === 'End') nextIndex = MAIN_TABS.length - 1;
    if (nextIndex === null) return;
    event.preventDefault();
    const nextTab = MAIN_TABS[nextIndex].id;
    onTabChange(nextTab);
    tabRefs.current[nextTab]?.focus();
  }

  function handleWorkbenchViewChange(next: WorkbenchView) {
    if (next === 'tasks') {
      onTabChange('tasks');
    } else if (next === 'customization') {
      onTabChange('plans');
    } else if (next === 'sessions') {
      onMaterialsSubViewChange('sessions');
      onTabChange('materials');
    } else if (next === 'workspace') {
      onMaterialsSubViewChange('workspace');
      onTabChange('materials');
    }
  }

  const workbenchPanelTab: TaskCenterTab = isWorkbenchActive ? activeTab : 'tasks';

  return (
    <section
      className="task-center-workspace"
      aria-label="任务中心"
      data-active-tab={activeTab}
    >
      <header className="task-center-header">
        <div className="task-center-header-main">
          <div className="task-center-identity">
            <h1>任务中心</h1>
            <p className="task-center-subtitle" title={subtitle}>
              {subtitle}
            </p>
          </div>

          <div
            className="task-center-tabs"
            role="tablist"
            aria-label="任务中心视图"
            onKeyDown={handleTabKeyDown}
          >
            {MAIN_TABS.map(tab => {
              const Icon = tab.icon;
              const selected = activeTab === tab.id;
              return (
                <button
                  key={tab.id}
                  ref={node => {
                    tabRefs.current[tab.id] = node;
                  }}
                  type="button"
                  role="tab"
                  id={`${baseId}-tab-${tab.id}`}
                  className="task-center-tab"
                  aria-selected={selected}
                  aria-controls={`${baseId}-panel-${tab.id}`}
                  tabIndex={selected ? 0 : -1}
                  onClick={() => onTabChange(tab.id)}
                >
                  <Icon size={14} aria-hidden="true" />
                  <span>{tab.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        <div className="task-center-header-end">
          <span className="task-center-page-actions" ref={setLocalPageActions} />
          {project && onBackToChat && (
            <Button
              size="sm"
              variant="quiet"
              className="task-center-back-btn"
              icon={<ArrowLeft size={14} />}
              disabled={backDisabled}
              onClick={onBackToChat}
            >
              返回对话
            </Button>
          )}
        </div>
      </header>

      {project && activeTab === 'monitor' && (
        <div className="task-center-subbar">
          <div className="task-center-subbar-group" role="group" aria-label="监控与用量视图">
            {MONITOR_VIEWS.map(item => {
              const Icon = item.icon;
              const pressed = monitorView === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  className="task-center-subtab"
                  aria-pressed={pressed}
                  onClick={() => onMonitorViewChange(item.id)}
                >
                  <Icon size={14} aria-hidden="true" />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      {project && activeTab === 'materials' && (
        <div className="task-center-subbar">
          <div className="task-center-subbar-group" role="group" aria-label="共享资料与会话视图">
            {MATERIALS_VIEWS.map(item => {
              const Icon = item.icon;
              const pressed = materialsSubView === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  className="task-center-subtab"
                  aria-pressed={pressed}
                  onClick={() => onMaterialsSubViewChange(item.id)}
                >
                  <Icon size={14} aria-hidden="true" />
                  <span>{item.label}</span>
                </button>
              );
            })}
          </div>
        </div>
      )}

      <div className="task-center-body">
        {!project ? (
          <section
            className="task-center-panel task-center-empty-panel"
            role="tabpanel"
            id={`${baseId}-panel-${activeTab}`}
            aria-labelledby={`${baseId}-tab-${activeTab}`}
          >
            <div className="task-center-empty-card">
              <EmptyState
                icon={<FolderOpen size={24} />}
                title={activeTab === 'monitor' ? '选择项目以查看监控与用量' : '尚未打开项目工作区'}
                headingLevel={2}
                action={
                  onChooseProject ? (
                    <Button size="sm" variant="primary" onClick={onChooseProject}>
                      选择项目
                    </Button>
                  ) : undefined
                }
              >
                打开一个项目后，即可在此统一查看全部任务与运行、跨对话监控与用量、计划与模板，以及共享资料与 Lab 会话。
              </EmptyState>
              {selectableProjects.length > 0 && onSelectProject && (
                <div className="task-center-quick-projects" aria-label="快速打开项目">
                  <span className="task-center-quick-label">快速打开已有项目</span>
                  <div className="task-center-quick-list">
                    {selectableProjects.map(item => (
                      <button
                        key={item.project_id}
                        type="button"
                        className="task-center-quick-chip"
                        onClick={() => onSelectProject(item.project_id)}
                      >
                        <FolderOpen size={14} aria-hidden="true" />
                        <span>{item.name}</span>
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          </section>
        ) : (
          <>
            {shouldMountWorkbench && (
              <section
                className="task-center-panel task-center-panel-workbench"
                role={isWorkbenchActive ? 'tabpanel' : undefined}
                id={isWorkbenchActive ? `${baseId}-panel-${workbenchPanelTab}` : undefined}
                aria-labelledby={isWorkbenchActive ? `${baseId}-tab-${workbenchPanelTab}` : undefined}
                hidden={!isWorkbenchActive}
                inert={!isWorkbenchActive || interactionLocked || undefined}
              >
                <PageActionsTarget.Provider value={visible && isWorkbenchActive ? localPageActions : null}>
                  <TaskWorkbench
                    key={scopeKey}
                    embedded
                    visible={visible && isWorkbenchActive}
                    view={effectiveWorkbenchView}
                    onViewChange={handleWorkbenchViewChange}
                    projectId={project.project_id}
                    projectName={project.name}
                    conversationId={project.conversation_id}
                    conversationName={project.conversation_name}
                    initialTaskId={initialTaskId}
                    initialRunId={initialRunId}
                    sharedConnection={sharedConnection}
                    onConfigureChannels={onConfigureChannels}
                    onOpenFile={onOpenFile}
                  />
                </PageActionsTarget.Provider>
              </section>
            )}

            {activeTab === 'monitor' && (
              <section
                className="task-center-panel task-center-panel-monitor"
                role="tabpanel"
                id={`${baseId}-panel-monitor`}
                aria-labelledby={`${baseId}-tab-monitor`}
                inert={interactionLocked || undefined}
              >
                <PageActionsTarget.Provider value={visible ? localPageActions : null}>
                  <MonitorWorkspace
                    key={`${project.project_id}:${monitorView}:${monitorConversationId ?? 'all'}:${monitorFilter}`}
                    api={api}
                    project={project}
                    projects={projects}
                    connected={connected}
                    initialView={monitorView}
                    initialConversationId={monitorConversationId}
                    initialFilter={monitorFilter}
                    onFailure={onFailure}
                    onConversation={onMonitorConversation}
                    onAttention={onMonitorAttention}
                    onTask={onMonitorTask}
                    onSharedMaterials={() => {
                      onMaterialsSubViewChange('shared');
                      onTabChange('materials');
                    }}
                  />
                </PageActionsTarget.Provider>
              </section>
            )}

            {activeTab === 'materials' && materialsSubView === 'shared' && (
              <section
                className="task-center-panel task-center-panel-materials"
                role="tabpanel"
                id={`${baseId}-panel-materials`}
                aria-labelledby={`${baseId}-tab-materials`}
              >
                <SharedMaterialWorkspace
                  api={conversationApi}
                  projectId={project.project_id}
                  conversationName={project.conversation_name}
                  connected={connected}
                  embedded
                  visible={visible}
                  onClose={onBackToChat ?? (() => onTabChange('tasks'))}
                  onFailure={onFailure}
                  onPendingChange={onPendingChange}
                />
              </section>
            )}
          </>
        )}
      </div>
    </section>
  );
}
