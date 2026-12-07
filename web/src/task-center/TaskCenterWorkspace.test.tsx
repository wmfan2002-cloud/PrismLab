import { useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import type { Project, ProjectSnapshot } from '../chat/types';
import { project } from '../test/chatFixtures';
import TaskCenterWorkspace, {
  type TaskCenterMaterialsSubView,
  type TaskCenterMonitorSubView,
  type TaskCenterTab,
} from './TaskCenterWorkspace';

vi.mock('../TaskWorkbench', () => ({
  default: ({
    view,
    embedded,
    projectId,
    onViewChange,
  }: {
    view?: string;
    embedded?: boolean;
    projectId?: string;
    onViewChange?: (next: 'tasks' | 'sessions' | 'workspace' | 'customization') => void;
  }) => (
    <div
      data-testid="mock-task-workbench"
      data-view={view ?? 'tasks'}
      data-embedded={String(Boolean(embedded))}
      data-project-id={projectId ?? ''}
    >
      <span>TaskWorkbench:{view}</span>
      {onViewChange && (
        <button type="button" onClick={() => onViewChange('tasks')}>
          模拟跳转任务视图
        </button>
      )}
    </div>
  ),
}));

vi.mock('../monitor/MonitorWorkspace', () => ({
  default: ({
    initialView,
    onSharedMaterials,
  }: {
    initialView?: 'monitor' | 'usage';
    onSharedMaterials: () => void;
  }) => (
    <div data-testid="mock-monitor-workspace" data-initial-view={initialView ?? 'monitor'}>
      <span>MonitorWorkspace:{initialView ?? 'monitor'}</span>
      <button type="button" onClick={onSharedMaterials}>
        模拟打开共享资料
      </button>
    </div>
  ),
}));

vi.mock('../materials/SharedMaterialWorkspace', () => ({
  default: ({
    projectId,
    embedded,
    onClose,
  }: {
    projectId: string;
    embedded?: boolean;
    onClose: () => void;
  }) => (
    <div
      data-testid="mock-shared-materials"
      data-project-id={projectId}
      data-embedded={String(Boolean(embedded))}
    >
      <span>SharedMaterialWorkspace:{projectId}</span>
      <button type="button" onClick={onClose}>
        关闭共享资料
      </button>
    </div>
  ),
}));

const sampleProject = project({
  project_id: 'proj-alpha',
  name: 'Alpha 实验项目',
  conversation_id: 'conv-1',
  conversation_name: '主线探讨',
  default_conversation_id: 'conv-1',
});

const sampleProjects: Project[] = [
  {
    project_id: 'proj-alpha',
    name: 'Alpha 实验项目',
    workspace: 'D:\\alpha',
    open: true,
    status: 'idle',
    default_conversation_id: 'conv-1',
  },
  {
    project_id: 'proj-beta',
    name: 'Beta 对照项目',
    workspace: 'D:\\beta',
    open: false,
    status: 'closed',
    default_conversation_id: 'conv-2',
  },
  {
    project_id: 'proj-scratch',
    name: '独立对话',
    workspace: 'D:\\scratch',
    open: true,
    status: 'idle',
    is_scratch: true,
  },
];

function StatefulHarness({
  initialTab = 'tasks',
  initialMonitorView = 'monitor',
  initialMaterialsSubView = 'shared',
  currentProject = sampleProject,
  onBackToChat,
  backDisabled = false,
  onChooseProject,
  onSelectProject,
}: {
  initialTab?: TaskCenterTab;
  initialMonitorView?: TaskCenterMonitorSubView;
  initialMaterialsSubView?: TaskCenterMaterialsSubView;
  currentProject?: ProjectSnapshot | null;
  onBackToChat?: () => void;
  backDisabled?: boolean;
  onChooseProject?: () => void;
  onSelectProject?: (projectId: string) => void;
}) {
  const [tab, setTab] = useState<TaskCenterTab>(initialTab);
  const [monitorView, setMonitorView] = useState<TaskCenterMonitorSubView>(initialMonitorView);
  const [materialsSubView, setMaterialsSubView] = useState<TaskCenterMaterialsSubView>(initialMaterialsSubView);
  const api = new ApiClient('test-token');
  const conversationApi = currentProject?.conversation_id
    ? api.forConversation(currentProject.project_id, currentProject.conversation_id)
    : api;

  return (
    <TaskCenterWorkspace
      api={api}
      conversationApi={conversationApi}
      token="test-token"
      reconnect={vi.fn()}
      connected
      project={currentProject}
      projects={sampleProjects}
      activeTab={tab}
      onTabChange={setTab}
      monitorView={monitorView}
      onMonitorViewChange={setMonitorView}
      materialsSubView={materialsSubView}
      onMaterialsSubViewChange={setMaterialsSubView}
      onBackToChat={onBackToChat}
      backDisabled={backDisabled}
      onChooseProject={onChooseProject}
      onSelectProject={onSelectProject}
      onMonitorConversation={vi.fn()}
      onMonitorTask={vi.fn()}
      onFailure={vi.fn()}
    />
  );
}

describe('TaskCenterWorkspace', () => {
  it('renders all 4 unified tabs with project subtitle and hosts embedded TaskWorkbench on the default tab', () => {
    const onBack = vi.fn();
    render(<StatefulHarness onBackToChat={onBack} />);

    expect(screen.getByRole('heading', { name: '任务中心', level: 1 })).toBeVisible();
    expect(screen.getByText('Alpha 实验项目 · 主线探讨')).toBeVisible();

    const tasksTab = screen.getByRole('tab', { name: '全部任务与运行' });
    const monitorTab = screen.getByRole('tab', { name: '监控与用量' });
    const plansTab = screen.getByRole('tab', { name: '计划与模板' });
    const materialsTab = screen.getByRole('tab', { name: '共享资料与会话' });

    expect(tasksTab).toHaveAttribute('aria-selected', 'true');
    expect(monitorTab).toHaveAttribute('aria-selected', 'false');
    expect(plansTab).toHaveAttribute('aria-selected', 'false');
    expect(materialsTab).toHaveAttribute('aria-selected', 'false');

    const workbench = screen.getByTestId('mock-task-workbench');
    expect(workbench).toHaveAttribute('data-view', 'tasks');
    expect(workbench).toHaveAttribute('data-embedded', 'true');

    fireEvent.click(screen.getByRole('button', { name: '返回对话' }));
    expect(onBack).toHaveBeenCalledOnce();
  });

  it('switches cleanly across all 4 tabs and sub-views including monitor/usage toggle and materials/sessions/workspace', () => {
    render(<StatefulHarness onBackToChat={vi.fn()} />);

    // Tab 2: 监控与用量 -> 跨对话监控 / 用量统计
    fireEvent.click(screen.getByRole('tab', { name: '监控与用量' }));
    expect(screen.getByRole('tab', { name: '监控与用量' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('mock-monitor-workspace')).toHaveAttribute('data-initial-view', 'monitor');
    expect(screen.getByRole('button', { name: '跨对话监控' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: '用量统计' })).toHaveAttribute('aria-pressed', 'false');

    fireEvent.click(screen.getByRole('button', { name: '用量统计' }));
    expect(screen.getByRole('button', { name: '用量统计' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('mock-monitor-workspace')).toHaveAttribute('data-initial-view', 'usage');

    // MonitorWorkspace's onSharedMaterials routes directly into 共享资料与会话 -> 共享资料
    fireEvent.click(screen.getByRole('button', { name: '模拟打开共享资料' }));
    expect(screen.getByRole('tab', { name: '共享资料与会话' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('mock-shared-materials')).toHaveAttribute('data-embedded', 'true');

    // Tab 4 sub-tabs: Lab 会话 & 工作区信息
    fireEvent.click(screen.getByRole('button', { name: 'Lab 会话' }));
    expect(screen.getByRole('button', { name: 'Lab 会话' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('mock-task-workbench')).toHaveAttribute('data-view', 'sessions');

    fireEvent.click(screen.getByRole('button', { name: '工作区信息' }));
    expect(screen.getByRole('button', { name: '工作区信息' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('mock-task-workbench')).toHaveAttribute('data-view', 'workspace');

    // Internal TaskWorkbench view change back to 'tasks' syncs the top Task Center tab
    fireEvent.click(screen.getByRole('button', { name: '模拟跳转任务视图' }));
    expect(screen.getByRole('tab', { name: '全部任务与运行' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('mock-task-workbench')).toHaveAttribute('data-view', 'tasks');

    // Tab 3: 计划与模板
    fireEvent.click(screen.getByRole('tab', { name: '计划与模板' }));
    expect(screen.getByRole('tab', { name: '计划与模板' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('mock-task-workbench')).toHaveAttribute('data-view', 'customization');
  });

  it('supports keyboard navigation across the tablist and respects backDisabled', () => {
    const onBack = vi.fn();
    render(<StatefulHarness onBackToChat={onBack} backDisabled />);

    const backBtn = screen.getByRole('button', { name: '返回对话' });
    expect(backBtn).toBeDisabled();
    fireEvent.click(backBtn);
    expect(onBack).not.toHaveBeenCalled();

    const tablist = screen.getByRole('tablist', { name: '任务中心视图' });
    fireEvent.keyDown(tablist, { key: 'ArrowRight' });
    expect(screen.getByRole('tab', { name: '监控与用量' })).toHaveAttribute('aria-selected', 'true');

    fireEvent.keyDown(tablist, { key: 'End' });
    expect(screen.getByRole('tab', { name: '共享资料与会话' })).toHaveAttribute('aria-selected', 'true');

    fireEvent.keyDown(tablist, { key: 'Home' });
    expect(screen.getByRole('tab', { name: '全部任务与运行' })).toHaveAttribute('aria-selected', 'true');
  });

  it('renders a calm EmptyState with project picker and quick-open chips when no project is open', () => {
    const onChooseProject = vi.fn();
    const onSelectProject = vi.fn();
    render(
      <StatefulHarness
        currentProject={null}
        onBackToChat={vi.fn()}
        onChooseProject={onChooseProject}
        onSelectProject={onSelectProject}
      />,
    );

    expect(screen.queryByRole('button', { name: '返回对话' })).not.toBeInTheDocument();
    expect(screen.getByRole('heading', { name: '尚未打开项目工作区', level: 2 })).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '选择项目' }));
    expect(onChooseProject).toHaveBeenCalledOnce();

    // Non-scratch projects appear as quick-open chips; scratch project is excluded
    expect(screen.getByRole('button', { name: 'Alpha 实验项目' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Beta 对照项目' })).toBeVisible();
    expect(screen.queryByRole('button', { name: '独立对话' })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Beta 对照项目' }));
    expect(onSelectProject).toHaveBeenCalledWith('proj-beta');

    // Switching to 监控与用量 while no project is open updates the calm empty copy cleanly
    fireEvent.click(screen.getByRole('tab', { name: '监控与用量' }));
    expect(screen.getByRole('heading', { name: '选择项目以查看监控与用量', level: 2 })).toBeVisible();
  });
});
