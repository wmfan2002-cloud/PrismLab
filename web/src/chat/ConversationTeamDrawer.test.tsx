import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { ApiClient } from '../api';
import type { TeamPreferences } from '../settings/types';
import ConversationTeamDrawer from './ConversationTeamDrawer';
import type { ConversationTeamPreferencesView, RuntimeOption } from './types';

function makeRuntime(runtime: string, displayName: string, integrationStatus = 'integrated'): RuntimeOption {
  return {
    runtime,
    display_name: displayName,
    custom: false,
    driver: null,
    integration_status: integrationStatus,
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

function makeApi(initialView?: Partial<ConversationTeamPreferencesView>) {
  const globalPrefs: TeamPreferences = initialView?.global ?? {
    mode: 'selected',
    members: {
      claude: { enabled: true, default_model: null, role_description: '全局主控审查' },
    },
  };
  let state: ConversationTeamPreferencesView = {
    scope: initialView?.scope ?? 'global',
    effective: initialView?.effective ?? globalPrefs,
    global: globalPrefs,
    override_preferences: initialView?.override_preferences ?? null,
  };

  const conversationTeamPreferences = vi.fn(async () => state);
  const saveConversationTeamPreferences = vi.fn(
    async (_projectId: string, body: { scope: 'global' | 'custom'; preferences?: TeamPreferences | null }) => {
      if (body.scope === 'global') {
        state = {
          scope: 'global',
          effective: globalPrefs,
          global: globalPrefs,
          override_preferences: null,
        };
      } else {
        const nextPrefs = body.preferences ?? state.effective;
        state = {
          scope: 'custom',
          effective: nextPrefs,
          global: globalPrefs,
          override_preferences: nextPrefs,
        };
      }
      return state;
    },
  );
  const agentRuntimes = vi.fn(async () => ({
    items: [
      makeRuntime('claude', 'Claude Code', 'integrated'),
      makeRuntime('codex', 'Codex CLI', 'integrated'),
      makeRuntime('amp', 'Amp CLI', 'experimental'),
    ],
    diagnostics: [],
  }));
  const agentModels = vi.fn(async (_projectId: string, runtime: string) => ({
    runtime: makeRuntime(runtime, runtime),
    items: [{ id: 'model-a', label: 'Model A', source: 'native_config' as const, detail: '' }],
    default_model: null,
    notices: [],
  }));

  const api = {
    conversationTeamPreferences,
    saveConversationTeamPreferences,
    agentRuntimes,
    agentModels,
  } as unknown as ApiClient;

  return { api, conversationTeamPreferences, saveConversationTeamPreferences, agentRuntimes, agentModels };
}

describe('ConversationTeamDrawer', () => {
  it('displays global inheritance badge, direct role input, and zero inline styles', async () => {
    const { api } = makeApi();
    const { container } = render(
      <ConversationTeamDrawer
        api={api}
        projectId="project-1"
        embedded
        onClose={vi.fn()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByText('沿用全局默认')).toBeVisible();
    });
    expect(screen.queryByRole('button', { name: /恢复沿用全局/ })).not.toBeInTheDocument();
    expect(screen.queryByText('添加协作分工说明')).not.toBeInTheDocument();

    const roleInput = await screen.findByLabelText('Claude Code 分工说明');
    expect(roleInput).toHaveValue('全局主控审查');
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('saves custom override on edit and restores global scope cleanly', async () => {
    const { api, saveConversationTeamPreferences } = makeApi();
    const onChanged = vi.fn();
    const onOpenGlobal = vi.fn();

    render(
      <ConversationTeamDrawer
        api={api}
        projectId="project-1"
        embedded
        onClose={vi.fn()}
        onChanged={onChanged}
        onOpenGlobalTeamSettings={onOpenGlobal}
      />,
    );

    const codexSwitch = await screen.findByRole('switch', { name: '本对话接入 · Codex CLI' });
    fireEvent.click(codexSwitch);

    await waitFor(() => {
      expect(saveConversationTeamPreferences).toHaveBeenCalledWith('project-1', {
        scope: 'custom',
        preferences: expect.objectContaining({
          mode: 'selected',
          members: expect.objectContaining({
            codex: { enabled: true, default_model: null, role_description: null },
          }),
        }),
      });
    });

    expect(screen.getByText('本对话单独配置')).toBeVisible();
    expect(onChanged).toHaveBeenCalledWith(expect.objectContaining({ scope: 'custom' }));

    const resetButton = screen.getByRole('button', { name: /恢复沿用全局/ });
    fireEvent.click(resetButton);

    await waitFor(() => {
      expect(saveConversationTeamPreferences).toHaveBeenLastCalledWith('project-1', { scope: 'global' });
    });
    expect(screen.getByText('沿用全局默认')).toBeVisible();
    expect(screen.queryByRole('button', { name: /恢复沿用全局/ })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: '编辑全局默认' }));
    expect(onOpenGlobal).toHaveBeenCalledOnce();
  });

  it('returns null when closed', () => {
    const { api } = makeApi();
    const { container } = render(
      <ConversationTeamDrawer
        api={api}
        projectId="project-1"
        open={false}
        embedded
        onClose={vi.fn()}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });
});
