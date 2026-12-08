import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { instances, project, runtimeOption } from '../test/chatFixtures';
import type { NativeModelCatalog } from './nativeModels';
import type { AgentInstance } from './types';
import UnifiedModelPopover from './UnifiedModelPopover';

afterEach(() => {
  localStorage.removeItem('prismlab:model-combinations:v1');
});

const codexCatalog: NativeModelCatalog = {
  runtime: runtimeOption({
    runtime: 'codex',
    display_name: 'Codex CLI',
    driver: 'codex_app_server',
    integration_status: 'integrated',
    launch: { state: 'dedicated', verified: true, code: null, reason: '' },
    detection: { status: 'found', count: 1, version: '0.2.0', version_source: null, code: null, reason: null },
    modes: { automatic: true, fine: true, summary_only: false, reason: '' },
    model_arguments: true,
  }),
  items: [
    {
      id: 'gpt-5.4',
      label: 'GPT 5.4',
      source: 'native_config',
      detail: 'Default Codex model',
      thinking: {
        model: 'gpt-5.4',
        current: 'medium',
        selectable: true,
        options: [
          { value: 'low', label: 'low' },
          { value: 'medium', label: 'medium' },
          { value: 'high', label: 'high' },
          { value: 'xhigh', label: 'xhigh' },
        ],
      },
    },
    {
      id: 'gpt-5.3-codex',
      label: 'GPT 5.3 Codex',
      source: 'native_cache',
      detail: 'Fast coding model',
    },
  ],
  default_model: 'gpt-5.4',
  default_thinking: 'medium',
  notices: [],
};

const claudeCatalog: NativeModelCatalog = {
  runtime: runtimeOption({
    runtime: 'claude',
    display_name: 'Claude Code',
    driver: 'claude_stream_json',
    integration_status: 'integrated',
    launch: { state: 'dedicated', verified: true, code: null, reason: '' },
    detection: { status: 'found', count: 1, version: '2.0.0', version_source: null, code: null, reason: null },
    modes: { automatic: true, fine: true, summary_only: true, reason: '' },
    model_arguments: true,
  }),
  items: [
    {
      id: 'claude-sonnet-4-5',
      label: 'Claude Sonnet 4.5',
      source: 'native_alias',
      detail: 'Sonnet',
      thinking: {
        model: 'claude-sonnet-4-5',
        current: 'auto',
        selectable: true,
        options: [
          { value: 'off', label: 'off' },
          { value: 'low', label: 'low' },
          { value: 'medium', label: 'medium' },
          { value: 'high', label: 'high' },
          { value: 'max', label: 'max' },
        ],
      },
    },
    {
      id: 'claude-opus-4-1',
      label: 'Claude Opus 4.1',
      source: 'native_alias',
      detail: 'Opus',
    },
  ],
  default_model: 'claude-sonnet-4-5',
  default_thinking: 'auto',
  notices: [],
};

function setupPopover(options?: {
  claudeModel?: string | null;
  includeUnavailable?: boolean;
}) {
  const api = new ApiClient('test-key');
  const availableInstances: AgentInstance[] = [
    { ...instances[0], availability: 'available', model: 'gpt-5.4', reasoning_effort: 'high' },
    {
      ...instances[1],
      availability: 'available',
      model: options?.claudeModel === undefined ? 'claude-sonnet-4-5' : options.claudeModel,
      reasoning_effort: 'medium',
    },
    ...(options?.includeUnavailable
      ? [{ ...instances[1], instance_id: 'missing-one', label: '离线实例', runtime: 'gemini', availability: 'missing' as const }]
      : []),
  ];
  const currentProject = project({
    version: '3',
    coordinator: { instance_id: 'codex-one', session_id: 'session-1' },
    mode: 'automatic',
    authorization: { native_config: true, model_calls: true, max_turns: 0, used_turns: 0 },
  });

  vi.spyOn(api, 'agentModels').mockImplementation(async (_projectId, runtime) => {
    return runtime === 'claude' ? claudeCatalog : codexCatalog;
  });
  const saveInstance = vi.spyOn(api, 'saveInstance').mockImplementation(async (_projectId, id, body) => {
    const base = availableInstances.find(item => item.instance_id === id) ?? availableInstances[0];
    return {
      ...base,
      version: String(BigInt(body.expected_version) + 1n),
      model: body.model,
      reasoning_effort: body.reasoning_effort !== undefined ? body.reasoning_effort : base.reasoning_effort,
    };
  });
  vi.spyOn(api, 'project').mockResolvedValue(currentProject);
  const selectCoordinator = vi.spyOn(api, 'selectCoordinator').mockImplementation(async (_projectId, body) => ({
    ...currentProject,
    version: '4',
    coordinator: body.instance_id ? { instance_id: body.instance_id, session_id: null } : null,
  }));
  vi.spyOn(api, 'instances').mockResolvedValue({ items: availableInstances });

  const onClose = vi.fn();
  const onCoordinatorSaved = vi.fn();
  const onModelSaved = vi.fn();

  render(
    <UnifiedModelPopover
      api={api}
      project={currentProject}
      instances={availableInstances}
      connected={true}
      onClose={onClose}
      onCoordinatorSaved={onCoordinatorSaved}
      onModelSaved={onModelSaved}
      onCreateInstance={vi.fn()}
      onConfigureInstance={vi.fn()}
      onManageTeam={vi.fn()}
      onRefresh={vi.fn().mockResolvedValue(undefined)}
      onFailure={vi.fn()}
    />,
  );

  return { api, saveInstance, selectCoordinator, onClose, onCoordinatorSaved, onModelSaved };
}

describe('UnifiedModelPopover rail browsing & click-model-to-switch', () => {
  it('does not switch browseTarget on mouse hover and clicking a rail Agent only previews its models without switching coordinator', async () => {
    const { selectCoordinator, saveInstance, onCoordinatorSaved } = setupPopover({ includeUnavailable: true });
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const rail = within(dialog).getByRole('navigation', { name: 'Agent 列表' });

    await within(dialog).findByRole('option', { name: /GPT 5\.4/ });

    const codexBtn = within(rail).getByRole('button', { name: /分析实例/ });
    const claudeBtn = within(rail).getByRole('button', { name: /审查实例/ });
    const missingBtn = within(rail).getByRole('button', { name: /离线实例/ });

    expect(codexBtn).toHaveAttribute('title', '分析实例 · Codex');
    expect(claudeBtn).toHaveAttribute('title', '审查实例 · Claude Code');
    expect(missingBtn).toHaveAttribute('title', '离线实例 · gemini');

    // Hovering over Claude rail button must NOT switch middle column away from Codex models
    fireEvent.mouseEnter(claudeBtn);
    expect(within(dialog).getByRole('option', { name: /GPT 5\.4/ })).toBeVisible();
    expect(within(dialog).queryByRole('option', { name: /Claude Sonnet 4\.5/ })).not.toBeInTheDocument();
    expect(selectCoordinator).not.toHaveBeenCalled();

    // Clicking Claude rail button previews Claude models in middle column, STILL without switching coordinator
    fireEvent.click(claudeBtn);
    await within(dialog).findByRole('option', { name: /Claude Sonnet 4\.5/ });
    expect(claudeBtn).toHaveAttribute('aria-current', 'true');
    expect(selectCoordinator).not.toHaveBeenCalled();
    expect(saveInstance).not.toHaveBeenCalled();
    expect(onCoordinatorSaved).not.toHaveBeenCalled();

    // Zero inline style attributes inside popover
    const shell = dialog.querySelector('.ump-shell');
    expect(shell?.querySelectorAll('[style]').length).toBe(0);
    expect(shell?.querySelectorAll('style').length).toBe(0);
  });

  it('switches coordinator when clicking the browsed Agent default model row in the middle column', async () => {
    const { selectCoordinator, saveInstance, onCoordinatorSaved } = setupPopover({ claudeModel: 'claude-opus-4-1' });
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const rail = within(dialog).getByRole('navigation', { name: 'Agent 列表' });

    fireEvent.click(within(rail).getByRole('button', { name: /审查实例/ }));
    const defaultRow = await within(dialog).findByRole('option', { name: /Claude Sonnet 4\.5/ });
    expect(selectCoordinator).not.toHaveBeenCalled();

    // Clicking the default model row switches coordinator to claude-one and clears model override to null
    fireEvent.click(defaultRow);
    await waitFor(() => expect(onCoordinatorSaved).toHaveBeenCalledOnce());
    expect(selectCoordinator).toHaveBeenCalledWith(
      'project-research',
      expect.objectContaining({ instance_id: 'claude-one' }),
    );
    expect(saveInstance).toHaveBeenCalledWith(
      'project-research',
      'claude-one',
      expect.objectContaining({ model: null }),
    );
  });

  it('switches coordinator cleanly when clicking an already-saved model row on a non-current browsed Agent', async () => {
    const { selectCoordinator, saveInstance, onCoordinatorSaved } = setupPopover({ claudeModel: 'claude-sonnet-4-5' });
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const rail = within(dialog).getByRole('navigation', { name: 'Agent 列表' });

    fireEvent.click(within(rail).getByRole('button', { name: /审查实例/ }));
    const savedRow = await within(dialog).findByRole('option', { name: /Claude Sonnet 4\.5/ });

    fireEvent.click(savedRow);
    await waitFor(() => expect(onCoordinatorSaved).toHaveBeenCalledOnce());
    expect(selectCoordinator).toHaveBeenCalledWith(
      'project-research',
      expect.objectContaining({ instance_id: 'claude-one' }),
    );
    expect(saveInstance).not.toHaveBeenCalled();
  });

  it('switches coordinator and applies custom typed model when browsing a non-current Agent', async () => {
    const { selectCoordinator, saveInstance, onCoordinatorSaved } = setupPopover();
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const rail = within(dialog).getByRole('navigation', { name: 'Agent 列表' });

    fireEvent.click(within(rail).getByRole('button', { name: /审查实例/ }));
    await within(dialog).findByRole('option', { name: /Claude Sonnet 4\.5/ });

    fireEvent.change(within(dialog).getByLabelText('搜索模型'), { target: { value: 'claude-custom-x' } });
    const customOption = within(dialog).getByRole('option', { name: /使用自定义模型.*claude-custom-x/ });
    fireEvent.click(customOption);

    await waitFor(() => expect(onCoordinatorSaved).toHaveBeenCalledOnce());
    expect(saveInstance).toHaveBeenCalledWith(
      'project-research',
      'claude-one',
      expect.objectContaining({ model: 'claude-custom-x' }),
    );
    expect(selectCoordinator).toHaveBeenCalledWith(
      'project-research',
      expect.objectContaining({ instance_id: 'claude-one' }),
    );
    // Model override must be persisted BEFORE selecting the coordinator so
    // backend coordinator warmup spawns with the chosen model immediately.
    expect(saveInstance.mock.invocationCallOrder[0]).toBeLessThan(
      selectCoordinator.mock.invocationCallOrder[0],
    );
  });

  it('applies Thinking effort to the browsed non-current Agent (switching coordinator + saving effort)', async () => {
    const { selectCoordinator, saveInstance, onCoordinatorSaved } = setupPopover();
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const rail = within(dialog).getByRole('navigation', { name: 'Agent 列表' });

    fireEvent.click(within(rail).getByRole('button', { name: /审查实例/ }));
    const thinkingGroup = await within(dialog).findByRole('radiogroup', { name: '审查实例 思考深度' });
    expect(selectCoordinator).not.toHaveBeenCalled();

    fireEvent.click(within(thinkingGroup).getByRole('radio', { name: /^max$/ }));
    await waitFor(() => expect(onCoordinatorSaved).toHaveBeenCalledOnce());
    expect(selectCoordinator).toHaveBeenCalledWith(
      'project-research',
      expect.objectContaining({ instance_id: 'claude-one' }),
    );
    expect(saveInstance).toHaveBeenCalledWith(
      'project-research',
      'claude-one',
      expect.objectContaining({ model: 'claude-sonnet-4-5', reasoning_effort: 'max' }),
    );
  });

  it('exposes data-effort-tier on trait rows and surfaces Ultracode & custom efforts for channel/non-Claude models on Claude Code', async () => {
    const api = new ApiClient('test-key');
    const availableInstances: AgentInstance[] = [
      { ...instances[1], availability: 'available', model: 'deepseek-r1', reasoning_effort: 'xhigh' },
    ];
    const currentProject = project({
      version: '3',
      coordinator: { instance_id: 'claude-one', session_id: 'session-1' },
      mode: 'automatic',
      authorization: { native_config: true, model_calls: true, max_turns: 0, used_turns: 0 },
    });
    vi.spyOn(api, 'agentModels').mockResolvedValue(claudeCatalog);
    const configApi = {
      channels: vi.fn().mockResolvedValue({
        items: [{
          id: 'ch-custom',
          version: '1',
          name: 'OpenRouter Proxy',
          preset_id: null,
          provider_label: 'Proxy',
          protocol: 'anthropic-messages',
          base_url: 'https://proxy.example.com',
          auth: 'x-api-key',
          key_mask: 'sk-***',
          default_model: 'deepseek-r1',
          models: [{
            id: 'deepseek-r1',
            label: 'DeepSeek R1',
            origin: 'remote',
            observed_at: null,
            custom_efforts: ['low', 'high', 'xhigh', 'max'],
            default_effort: 'high',
            fast_offered: true,
          }],
        }],
      }),
    } as unknown as import('../settings/api').AgentConfigApi;

    render(
      <UnifiedModelPopover
        api={api}
        configApi={configApi}
        project={currentProject}
        instances={availableInstances}
        connected={true}
        onClose={vi.fn()}
        onCoordinatorSaved={vi.fn()}
        onModelSaved={vi.fn()}
        onCreateInstance={vi.fn()}
        onConfigureInstance={vi.fn()}
        onManageTeam={vi.fn()}
        onRefresh={vi.fn().mockResolvedValue(undefined)}
        onFailure={vi.fn()}
      />,
    );

    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const channelTab = await within(dialog).findByRole('button', { name: 'OpenRouter Proxy' });
    fireEvent.click(channelTab);

    const thinkingGroup = await within(dialog).findByRole('radiogroup', { name: '审查实例 思考深度' });
    expect(within(thinkingGroup).getByRole('radio', { name: /^xhigh$/ })).toHaveAttribute('data-effort-tier', 'xhigh');
    expect(within(thinkingGroup).getByRole('radio', { name: /^max$/ })).toHaveAttribute('data-effort-tier', 'peak');
    expect(within(dialog).getByRole('switch', { name: /Ultracode/ })).toBeVisible();
    expect(within(dialog).getByRole('switch', { name: /快速模式/ })).toBeVisible();
    expect(dialog.querySelectorAll('[style]').length).toBe(0);
  });
});
