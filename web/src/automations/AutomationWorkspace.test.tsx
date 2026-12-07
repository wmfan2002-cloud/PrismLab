import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Project, RuntimeOption } from '../chat/types';
import type { TeamPresetsApi } from '../teams/api';
import { clearToastHistory, dismissToast, ToastHost } from '../ui';
import type { AutomationsApi } from './api';
import AutomationWorkspace, { formatScheduleSummary } from './AutomationWorkspace';
import type { AutomationInput, AutomationRunRecord, AutomationTask } from './types';

function makeProject(overrides: Partial<Project> = {}): Project {
  return {
    project_id: 'proj-alpha',
    name: 'Alpha Lab',
    workspace: 'D:\\work\\alpha',
    open: true,
    status: 'idle',
    default_conversation_id: 'conv-default',
    ...overrides,
  };
}

function makeTask(overrides: Partial<AutomationTask> = {}): AutomationTask {
  return {
    id: 'auto-1',
    name: '每日代码巡检',
    description: '每天早晨总结仓库变化',
    schedule: 'daily',
    schedule_expression: '09:00',
    timezone: 'Asia/Shanghai',
    session_mode: 'new_conversation',
    control_mode: 'automatic',
    enabled: true,
    prompt: '请检查过去 24 小时提交并输出简报',
    project_id: 'proj-alpha',
    conversation_id: null,
    unread: true,
    last_run_at: '2026-12-04T09:00:00Z',
    next_run_at: '2026-12-05T09:00:00Z',
    created_at: '2026-12-01T08:00:00Z',
    updated_at: '2026-12-04T09:00:00Z',
    ...overrides,
  };
}

function makeRun(overrides: Partial<AutomationRunRecord> = {}): AutomationRunRecord {
  return {
    id: 'run-1',
    automation_id: 'auto-1',
    status: 'succeeded',
    started_at: '2026-12-04T09:00:00Z',
    finished_at: '2026-12-04T09:02:00Z',
    error: null,
    conversation_id: 'conv-auto-1',
    ...overrides,
  };
}

function makeRuntime(runtime: string, displayName: string): RuntimeOption {
  return {
    runtime,
    display_name: displayName,
    custom: false,
    driver: null,
    integration_status: 'integrated',
    launch: { state: 'dedicated', verified: true, code: null, reason: '' },
    detection: { status: 'found', count: 1, version: '1.0.0', version_source: 'package_metadata', code: null, reason: null },
    modes: { automatic: true, fine: true, summary_only: false, reason: null },
    roles: ['coordinator', 'executor'],
    model_arguments: true,
    exact_resume: true,
    capabilities: [],
    notices: [],
  };
}

function makeMocks(tasks: AutomationTask[] = [makeTask()], runs: AutomationRunRecord[] = [makeRun()]) {
  const automationsApi = {
    list: vi.fn().mockResolvedValue({ items: tasks, runs }),
    create: vi.fn().mockImplementation(async (input: AutomationInput) =>
      makeTask({
        id: 'auto-created',
        name: input.name,
        description: input.description ?? null,
        prompt: input.prompt,
        schedule: input.schedule,
        schedule_expression: input.schedule_expression ?? null,
        session_mode: input.session_mode,
        control_mode: input.control_mode,
        project_id: input.project_id ?? null,
        enabled: input.enabled ?? true,
        unread: false,
      }),
    ),
    update: vi.fn().mockImplementation(async (id: string, input: AutomationInput) =>
      makeTask({ id, ...input, unread: false }),
    ),
    remove: vi.fn().mockResolvedValue({ id: 'auto-1', removed: true }),
    toggle: vi.fn().mockImplementation(async (id: string, enabled: boolean) =>
      makeTask({ id, enabled, unread: false }),
    ),
    runNow: vi.fn().mockResolvedValue(
      makeRun({ id: 'run-now-1', status: 'running', finished_at: null }),
    ),
    markRead: vi.fn().mockImplementation(async (id: string) => makeTask({ id, unread: false })),
  } as unknown as AutomationsApi;

  const teamPresetsApi = {
    list: vi.fn().mockResolvedValue({
      default_preset_id: 'preset-1',
      items: [
        {
          id: 'preset-1',
          name: '默认研发团队',
          description: null,
          members: { claude: { enabled: true } },
          created_at: '2026-12-01T00:00:00Z',
          updated_at: '2026-12-01T00:00:00Z',
        },
      ],
    }),
  } as unknown as TeamPresetsApi;

  const runtimeClient = {
    agentRuntimes: vi.fn().mockResolvedValue({
      items: [makeRuntime('claude', 'Claude Code'), makeRuntime('codex', 'Codex CLI')],
      diagnostics: [],
    }),
  };

  return { automationsApi, teamPresetsApi, runtimeClient };
}

afterEach(() => {
  vi.restoreAllMocks();
  dismissToast();
  clearToastHistory();
});

describe('formatScheduleSummary', () => {
  it('formats recurring, interval, weekly, and manual schedules into readable labels', () => {
    expect(formatScheduleSummary('daily', '09:00')).toBe('每天 09:00');
    expect(formatScheduleSummary('weekdays', '08:30')).toBe('工作日 08:30');
    expect(formatScheduleSummary('weekly', '1,3,5@10:00')).toBe('每周一、三、五 10:00');
    expect(formatScheduleSummary('hourly', '2h')).toBe('每 2 小时');
    expect(formatScheduleSummary('interval', '30m')).toBe('每隔 30 分钟');
    expect(formatScheduleSummary('manual', null)).toBe('仅手动触发');
  });
});

describe('AutomationWorkspace', () => {
  it('lists scheduled automations, toggles enabled, runs now, expands history with jump link, and keeps strict CSP', async () => {
    const { automationsApi, teamPresetsApi, runtimeClient } = makeMocks();
    const onOpenConversation = vi.fn();

    const { container } = render(
      <>
        <AutomationWorkspace
          token="test-token"
          connected
          projects={[makeProject()]}
          onOpenConversation={onOpenConversation}
          automationsApi={automationsApi}
          teamPresetsApi={teamPresetsApi}
          runtimeClient={runtimeClient}
        />
        <ToastHost />
      </>,
    );

    expect(await screen.findByText('每日代码巡检')).toBeVisible();
    expect(screen.getByText('每天 09:00')).toBeVisible();
    expect(screen.getByText('新结果')).toBeVisible();

    // Expanding run history marks unread task read and reveals 打开对话 jump link.
    fireEvent.click(screen.getByRole('button', { name: /运行记录（1）/ }));
    await waitFor(() => expect(automationsApi.markRead).toHaveBeenCalledWith('auto-1'));
    const jumpButton = screen.getByRole('button', { name: '打开对话' });
    fireEvent.click(jumpButton);
    expect(onOpenConversation).toHaveBeenCalledWith('proj-alpha', 'conv-auto-1');

    // Toggle switch calls automationsApi.toggle.
    const enableSwitch = screen.getByRole('switch', { name: '启用 每日代码巡检' });
    fireEvent.click(enableSwitch);
    await waitFor(() => expect(automationsApi.toggle).toHaveBeenCalledWith('auto-1', false));

    // Clicking 立即运行 calls runNow and prepends run record.
    fireEvent.click(screen.getByRole('button', { name: '立即运行' }));
    await waitFor(() => expect(automationsApi.runNow).toHaveBeenCalledWith('auto-1'));

    // Strict CSP: zero inline styles or <style> tags.
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);
  });

  it('pre-fills the create modal from 常用模板 and creates an automation with fine-mode note', async () => {
    const { automationsApi, teamPresetsApi, runtimeClient } = makeMocks([], []);

    render(
      <>
        <AutomationWorkspace
          token="test-token"
          connected
          projects={[makeProject()]}
          automationsApi={automationsApi}
          teamPresetsApi={teamPresetsApi}
          runtimeClient={runtimeClient}
        />
        <ToastHost />
      </>,
    );

    await screen.findByText('还没有自动化任务');

    // Switch to 常用模板 tab and click 使用此模板 on 回归测试监控 (fine mode).
    fireEvent.click(screen.getByRole('tab', { name: /常用模板/ }));
    expect(screen.getByText('每日项目巡检')).toBeVisible();
    expect(screen.getByText('回归测试监控')).toBeVisible();

    const templateHeading = screen.getByRole('heading', { name: '回归测试监控' });
    const templateCard = templateHeading.closest('.automation-template-card') as HTMLElement;
    fireEvent.click(within(templateCard).getByRole('button', { name: '使用此模板' }));

    const dialog = screen.getByRole('dialog', { name: '新建自动化任务' });
    expect(within(dialog).getByLabelText('标题')).toHaveValue('回归测试监控');
    expect(
      within(dialog).getByText(/精细模式下，计划时间到达时不会直接自动执行改动或外部命令/),
    ).toBeVisible();

    fireEvent.click(within(dialog).getByRole('button', { name: '创建任务' }));
    await waitFor(() =>
      expect(automationsApi.create).toHaveBeenCalledWith(
        expect.objectContaining({
          name: '回归测试监控',
          schedule: 'weekdays',
          schedule_expression: '08:30',
          control_mode: 'fine',
          session_mode: 'reuse_conversation',
        }),
      ),
    );
    expect(await screen.findByText('回归测试监控')).toBeVisible();
  });

  it('deletes an automation after confirmation', async () => {
    const { automationsApi, teamPresetsApi, runtimeClient } = makeMocks();

    render(
      <AutomationWorkspace
        token="test-token"
        connected
        projects={[makeProject()]}
        automationsApi={automationsApi}
        teamPresetsApi={teamPresetsApi}
        runtimeClient={runtimeClient}
      />,
    );

    await screen.findByText('每日代码巡检');
    fireEvent.click(screen.getByRole('button', { name: '删除 每日代码巡检' }));

    const dialog = screen.getByRole('dialog', { name: '删除自动化任务' });
    fireEvent.click(within(dialog).getByRole('button', { name: '确认删除' }));
    await waitFor(() => expect(automationsApi.remove).toHaveBeenCalledWith('auto-1'));
    await waitFor(() => expect(screen.queryByText('每日代码巡检')).not.toBeInTheDocument());
  });
});
