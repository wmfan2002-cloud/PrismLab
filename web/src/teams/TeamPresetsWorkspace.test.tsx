import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { Project, RuntimeOption } from '../chat/types';
import { clearToastHistory, dismissToast, ToastHost } from '../ui';
import type { TeamPresetsApi } from './api';
import TeamPresetsWorkspace from './TeamPresetsWorkspace';
import type { TeamPreset, TeamPresetInput } from './types';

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

function makeRuntime(runtime: string, displayName: string): RuntimeOption {
  return {
    runtime,
    display_name: displayName,
    custom: false,
    driver: null,
    integration_status: 'integrated',
    launch: { state: 'dedicated', verified: true, code: null, reason: '' },
    detection: { status: 'found', count: 1, version: '1.2.0', version_source: 'package_metadata', code: null, reason: null },
    modes: { automatic: true, fine: true, summary_only: false, reason: null },
    roles: ['coordinator', 'executor'],
    model_arguments: true,
    exact_resume: true,
    capabilities: [],
    notices: [],
  };
}

function makePreset(overrides: Partial<TeamPreset> = {}): TeamPreset {
  return {
    id: 'preset-research',
    name: '论文与实验小队',
    description: '主控规划，双执行者并行写代码与跑实验',
    members: {
      claude: { enabled: true, default_model: 'claude-sonnet-4-6', role_description: '主控与审查' },
      codex: { enabled: true, default_model: 'gpt-5.4', role_description: '后端实现' },
    },
    created_at: '2026-12-01T08:00:00Z',
    updated_at: '2026-12-04T09:00:00Z',
    ...overrides,
  };
}

function makeMocks(items: TeamPreset[] = [makePreset()], defaultPresetId: string | null = 'preset-research') {
  const teamPresetsApi = {
    list: vi.fn().mockResolvedValue({ default_preset_id: defaultPresetId, items }),
    create: vi.fn().mockImplementation(async (input: TeamPresetInput) =>
      makePreset({
        id: `preset-${Math.random().toString(36).slice(2, 7)}`,
        name: input.name,
        description: input.description ?? null,
        members: input.members,
      }),
    ),
    update: vi.fn().mockImplementation(async (id: string, input: TeamPresetInput) =>
      makePreset({
        id,
        name: input.name,
        description: input.description ?? null,
        members: input.members,
      }),
    ),
    remove: vi.fn().mockResolvedValue({ id: 'preset-research', removed: true }),
    setDefault: vi.fn().mockImplementation(async (presetId: string | null) => ({ default_preset_id: presetId })),
    applyToConversation: vi.fn(),
    saveConversationAsPreset: vi.fn(),
  } as unknown as TeamPresetsApi;

  const runtimeClient = {
    agentRuntimes: vi.fn().mockResolvedValue({
      items: [
        makeRuntime('claude', 'Claude Code'),
        makeRuntime('codex', 'Codex CLI'),
        makeRuntime('gemini', 'Gemini CLI'),
      ],
      diagnostics: [],
    }),
  };

  return { teamPresetsApi, runtimeClient };
}

afterEach(() => {
  vi.restoreAllMocks();
  dismissToast();
  clearToastHistory();
});

describe('TeamPresetsWorkspace', () => {
  it('renders preset cards with default badge, starts new conversation, toggles default, duplicates, and maintains strict CSP', async () => {
    const { teamPresetsApi, runtimeClient } = makeMocks();
    const onStartWithPreset = vi.fn();
    const onOpenGlobalSettings = vi.fn();

    const { container } = render(
      <>
        <TeamPresetsWorkspace
          token="test-token"
          connected
          projects={[makeProject()]}
          activeProjectId="proj-alpha"
          onStartWithPreset={onStartWithPreset}
          onOpenGlobalSettings={onOpenGlobalSettings}
          teamPresetsApi={teamPresetsApi}
          runtimeClient={runtimeClient}
        />
        <ToastHost />
      </>,
    );

    expect(await screen.findByText('论文与实验小队')).toBeVisible();
    expect(screen.getByText('默认')).toBeVisible();
    expect(screen.getByText('Claude Code')).toBeVisible();
    expect(screen.getByText('Codex CLI')).toBeVisible();

    // Global default link works.
    fireEvent.click(screen.getByRole('button', { name: /协作偏好/ }));
    expect(onOpenGlobalSettings).toHaveBeenCalledOnce();

    // 用于新对话 calls onStartWithPreset with the selected preset.
    fireEvent.click(screen.getByRole('button', { name: '用于新对话' }));
    await waitFor(() =>
      expect(onStartWithPreset).toHaveBeenCalledWith(
        expect.objectContaining({ id: 'preset-research', name: '论文与实验小队' }),
      ),
    );

    // Toggle default off via 取消默认.
    fireEvent.click(screen.getByRole('button', { name: '取消默认' }));
    await waitFor(() => expect(teamPresetsApi.setDefault).toHaveBeenCalledWith(null));

    // Duplicate preset creates a copy.
    fireEvent.click(screen.getByRole('button', { name: '复制 论文与实验小队' }));
    await waitFor(() =>
      expect(teamPresetsApi.create).toHaveBeenCalledWith(
        expect.objectContaining({ name: '论文与实验小队（副本）' }),
      ),
    );

    // Strict CSP: zero inline styles or <style> elements.
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
    expect(container.querySelectorAll('style')).toHaveLength(0);
  });

  it('creates a new team preset with coordinator runtime, control mode, parallel limit, and per-member role', async () => {
    const { teamPresetsApi, runtimeClient } = makeMocks([], null);

    render(
      <>
        <TeamPresetsWorkspace
          token="test-token"
          connected
          projects={[makeProject()]}
          teamPresetsApi={teamPresetsApi}
          runtimeClient={runtimeClient}
        />
        <ToastHost />
      </>,
    );

    await screen.findByText('还没有保存的团队预设');
    const createButtons = screen.getAllByRole('button', { name: '新建团队预设' });
    fireEvent.click(createButtons[0]);

    const studio = screen.getByRole('form', { name: '新建团队预设' });
    fireEvent.change(within(studio).getByLabelText('预设名称'), {
      target: { value: '精细审查小队' },
    });
    const coordinatorGroup = within(studio).getByRole('radiogroup', { name: '主控 Agent' });
    fireEvent.click(within(coordinatorGroup).getByRole('radio', { name: /Gemini CLI/ }));
    fireEvent.click(within(studio).getByRole('radio', { name: /精细模式/ }));
    fireEvent.click(within(studio).getByRole('radio', { name: '自定义并行上限' }));
    fireEvent.change(within(studio).getByLabelText('自定义并行上限数值'), {
      target: { value: '16' },
    });
    fireEvent.change(within(studio).getByLabelText('Codex CLI 分工说明'), {
      target: { value: '负责核心算法实现与严格单测' },
    });

    fireEvent.click(within(studio).getByRole('button', { name: '保存预设' }));
    await waitFor(() =>
      expect(teamPresetsApi.create).toHaveBeenCalledWith(
        expect.objectContaining({
          name: '精细审查小队',
          coordinator_runtime: 'gemini',
          control_mode: 'fine',
          parallel_limit: 16,
          members: expect.objectContaining({
            codex: expect.objectContaining({
              enabled: true,
              role_description: '负责核心算法实现与严格单测',
            }),
          }),
        }),
      ),
    );
    expect(await screen.findByText('精细审查小队')).toBeVisible();
  });

  it('deletes a team preset after confirmation', async () => {
    const { teamPresetsApi, runtimeClient } = makeMocks();

    render(
      <TeamPresetsWorkspace
        token="test-token"
        connected
        projects={[makeProject()]}
        teamPresetsApi={teamPresetsApi}
        runtimeClient={runtimeClient}
      />,
    );

    await screen.findByText('论文与实验小队');
    fireEvent.click(screen.getByRole('button', { name: '删除 论文与实验小队' }));
    const dialog = screen.getByRole('dialog', { name: '删除团队预设' });
    fireEvent.click(within(dialog).getByRole('button', { name: '确认删除' }));

    await waitFor(() => expect(teamPresetsApi.remove).toHaveBeenCalledWith('preset-research'));
    await waitFor(() => expect(screen.queryByText('论文与实验小队')).not.toBeInTheDocument());
  });
});
