import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ApiClient } from '../api';
import { agent, catalog as baseCatalog, discovery } from '../test/agentConfigFixtures';
import type { AgentConfigApi } from './api';
import TeamCollaborationSettings from './TeamCollaborationSettings';
import type { Catalog, Detections, TeamPreferences } from './types';

function makeCatalog(): Catalog {
  const base = baseCatalog();
  return {
    ...base,
    agents: [
      ...base.agents.slice(0, 2),
      agent({ id: 'amp', display_name: 'Amp CLI', executable_names: ['amp'], config_writer: 'none', integration_status: 'experimental', install_guides: [] }),
      ...base.agents.slice(2),
    ],
  };
}

function makeDetections(): Detections {
  return {
    operation_id: 'scan-1',
    command_id: 'cmd-1',
    probe_versions: true,
    state: 'succeeded',
    result: {
      items: [
        discovery({ agent_id: 'claude', status: 'executable_found' }),
        discovery({
          agent_id: 'codex',
          status: 'executable_found',
          executables: [{ discovered_path: 'C:\\qa\\bin\\codex.exe', executable: 'C:\\qa\\bin\\codex.exe', node_executable: null, package_name: '@openai/codex', package_version: '0.42.0' }],
        }),
        discovery({
          agent_id: 'amp',
          status: 'executable_found',
          executables: [{ discovered_path: 'C:\\qa\\bin\\amp.exe', executable: 'C:\\qa\\bin\\amp.exe', node_executable: null, package_name: 'amp', package_version: '1.2.0' }],
        }),
      ],
    },
  };
}

function makeApis(initial?: Partial<TeamPreferences>) {
  let stored: TeamPreferences = {
    mode: initial?.mode ?? 'selected',
    members: initial?.members ?? {},
  };
  const saveTeamPreferences = vi.fn(async (next: TeamPreferences) => {
    stored = next;
    return stored;
  });
  const getTeamPreferences = vi.fn(async () => initial as TeamPreferences);
  const agentModels = vi.fn(async (agentId: string) => ({
    runtime: agentId,
    display_name: agentId,
    config_writer: 'none' as const,
    default_model: null as string | null,
    default_thinking: null as string | null,
    notices: [],
    items: [{ id: 'sonnet-4', label: 'Sonnet 4', source: 'native_config' as const, detail: '' }],
  }));
  const api = {
    getTeamPreferences,
    saveTeamPreferences,
    agentModels,
  } as unknown as AgentConfigApi;
  const runtimeApi = {
    agentRuntimes: vi.fn(async () => ({ items: [], diagnostics: [] })),
  } as unknown as ApiClient;
  return { api, runtimeApi, getTeamPreferences, saveTeamPreferences, agentModels };
}

describe('TeamCollaborationSettings', () => {
  it('clarifies global scope, defaults to selected mode, and renders without experimental noise or inline styles', async () => {
    const { api, runtimeApi } = makeApis(undefined);
    const { container } = render(
      <TeamCollaborationSettings
        api={api}
        runtimeApi={runtimeApi}
        catalog={makeCatalog()}
        detections={makeDetections()}
        connected
      />,
    );

    expect(screen.getByRole('heading', { name: '协作偏好' })).toBeVisible();
    expect(screen.getByText('仅在新对话未选用命名团队预设时作为默认成员、模型与分工生效，也可在单个对话内调整。')).toBeVisible();
    expect(screen.getByRole('note')).toHaveTextContent('团队');

    await waitFor(() => {
      expect(screen.getByText('已安装 3 · 已接入 0')).toBeVisible();
    });

    expect(screen.queryByText('实验性')).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('filters by segmented tabs and search query, and toggles enableAll/disableAll', async () => {
    const { api, runtimeApi, saveTeamPreferences } = makeApis({
      mode: 'selected',
      members: { claude: { enabled: true, default_model: null, role_description: null } },
    });

    render(
      <TeamCollaborationSettings
        api={api}
        runtimeApi={runtimeApi}
        catalog={makeCatalog()}
        detections={makeDetections()}
        connected
      />,
    );

    const list = await screen.findByRole('list', { name: '已安装的协作团队 Agent' });
    expect(within(list).getAllByRole('article')).toHaveLength(3);
    expect(screen.getByText('已安装 3 · 已接入 1')).toBeVisible();

    fireEvent.click(screen.getByRole('tab', { name: /已启用/ }));
    expect(within(list).getAllByRole('article')).toHaveLength(1);
    expect(within(list).getByRole('article', { name: 'Claude Code' })).toBeVisible();
    expect(screen.queryByRole('tab', { name: /实验性/ })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('tab', { name: /全部/ }));
    fireEvent.change(screen.getByRole('searchbox', { name: '筛选 Agent' }), { target: { value: 'codex' } });
    expect(within(list).getAllByRole('article')).toHaveLength(1);
    expect(within(list).getByRole('article', { name: 'Codex CLI' })).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '清空筛选' }));
    expect(within(list).getAllByRole('article')).toHaveLength(3);

    fireEvent.click(screen.getByRole('button', { name: '全部接入' }));
    await waitFor(() => {
      expect(saveTeamPreferences).toHaveBeenLastCalledWith(
        expect.objectContaining({ mode: 'all_installed' }),
      );
    });

    fireEvent.click(screen.getByRole('button', { name: '全部取消' }));
    await waitFor(() => {
      expect(saveTeamPreferences).toHaveBeenLastCalledWith(
        expect.objectContaining({ mode: 'selected' }),
      );
    });
  });

  it('renders direct role input without checkbox and saves/clears on blur and Enter', async () => {
    const { api, runtimeApi, saveTeamPreferences } = makeApis({
      mode: 'selected',
      members: { claude: { enabled: true, default_model: null, role_description: '初始职责' } },
    });

    render(
      <TeamCollaborationSettings
        api={api}
        runtimeApi={runtimeApi}
        catalog={makeCatalog()}
        detections={makeDetections()}
        connected
      />,
    );

    const roleInput = await screen.findByLabelText('Claude Code 分工说明');
    expect(roleInput).toHaveValue('初始职责');
    expect(screen.queryByText('添加协作分工说明')).not.toBeInTheDocument();

    fireEvent.change(roleInput, { target: { value: '负责前端重构与代码审查' } });
    fireEvent.keyDown(roleInput, { key: 'Enter' });

    await waitFor(() => {
      expect(saveTeamPreferences).toHaveBeenCalledWith({
        mode: 'selected',
        members: {
          claude: {
            enabled: true,
            default_model: null,
            role_description: '负责前端重构与代码审查',
          },
        },
      });
    });

    fireEvent.change(roleInput, { target: { value: '   ' } });
    fireEvent.blur(roleInput);

    await waitFor(() => {
      expect(saveTeamPreferences).toHaveBeenLastCalledWith({
        mode: 'selected',
        members: {
          claude: {
            enabled: true,
            default_model: null,
            role_description: null,
          },
        },
      });
    });
  });

  it('shows the concrete native default_model name in the empty default option when loaded', async () => {
    const { api, runtimeApi, agentModels } = makeApis({
      mode: 'selected',
      members: { claude: { enabled: true, default_model: null, role_description: null } },
    });
    agentModels.mockResolvedValue({
      runtime: 'claude',
      display_name: 'Claude Code',
      config_writer: 'none' as const,
      default_model: 'claude-sonnet-4-5',
      default_thinking: null,
      notices: [],
      items: [{ id: 'claude-sonnet-4-5', label: 'Claude Sonnet 4.5', source: 'native_config' as const, detail: '' }],
    });

    render(
      <TeamCollaborationSettings
        api={api}
        runtimeApi={runtimeApi}
        catalog={makeCatalog()}
        detections={makeDetections()}
        connected
      />,
    );

    const modelSelect = await screen.findByLabelText('默认模型');
    fireEvent.focus(modelSelect);
    await waitFor(() => {
      expect(within(modelSelect).getByRole('option', { name: 'claude-sonnet-4-5（默认）' })).toBeInTheDocument();
    });
    expect(modelSelect).toHaveAttribute('title', 'claude-sonnet-4-5（默认）');
  });
});
