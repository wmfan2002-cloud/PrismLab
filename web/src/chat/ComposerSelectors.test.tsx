import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { instances, project, runtimeOption } from '../test/chatFixtures';
import ComposerSelectors from './ComposerSelectors';
import type { NativeModelCatalog } from './nativeModels';
import type { AgentInstance } from './types';
import UnifiedModelPopover from './UnifiedModelPopover';

afterEach(() => {
  localStorage.removeItem('prismlab:model-combinations:v1');
});

it.each([undefined, null])('shows chrome placeholder when the instance has no effort override or native default (%s)', reasoning_effort => {
  render(<ComposerSelectors instance={{ ...instances[0], reasoning_effort }} disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
  const pill = screen.getByRole('button', { name: '思考深度' });
  expect(pill).toHaveTextContent('思考深度');
  expect(pill).toHaveAttribute('title', '思考深度');
});

it('shows the canonical English token from nativeThinking when reasoning_effort is inherited', () => {
  render(<ComposerSelectors instance={{ ...instances[0], reasoning_effort: null }} nativeThinking="max" disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
  const pill = screen.getByRole('button', { name: '思考深度：max' });
  expect(pill).toHaveTextContent('max');
  expect(pill).toHaveAttribute('title', '思考深度：max');
});

it('labels the saved effort with canonical English tokens and pending reload without treating it as a turn observation', () => {
  const open = vi.fn();
  const { rerender } = render(<ComposerSelectors instance={{ ...instances[0], model: 'provider/gpt-code', reasoning_effort: 'max' }} disabled={false} pendingModel onAgent={vi.fn()} onModel={open}/>);
  const effortPill = screen.getByRole('button', { name: '思考深度：max' });
  expect(effortPill).toHaveTextContent('max');
  expect(effortPill).toHaveAttribute('title', '思考深度：max');
  const modelButton = screen.getByRole('button', { name: '选择模型配置（当前 GPT code）' });
  expect(modelButton).toHaveAttribute('title', '模型：provider/gpt-code');
  expect(screen.getByText('待重启')).toBeVisible();
  fireEvent.click(modelButton);
  expect(open).toHaveBeenCalledOnce();
  rerender(<ComposerSelectors instance={{ ...instances[0], reasoning_effort: null }} disabled={false} onAgent={vi.fn()} onModel={open}/>);
  expect(screen.getByRole('button', { name: '思考深度' })).toBeVisible();
  expect(screen.queryByText('max')).not.toBeInTheDocument();
});

it.each([
  ['off', 'off', '思考深度：off'],
  ['none', 'none', '思考深度：none'],
  ['minimal', 'minimal', '思考深度：minimal'],
  ['low', 'low', '思考深度：low'],
  ['medium', 'medium', '思考深度：medium'],
  ['med', 'medium', '思考深度：medium'],
  ['high', 'high', '思考深度：high'],
  ['xhigh', 'xhigh', '思考深度：xhigh'],
  ['max', 'max', '思考深度：max'],
  ['ultra', 'ultra', '思考深度：ultra'],
  ['ultrathink', 'ultrathink', '思考深度：ultrathink'],
  ['auto', 'auto', '思考深度：auto'],
  ['default', 'default', '思考深度：default'],
])('renders canonical English effort caption for %s -> %s', (raw, expected, expectedTitle) => {
  render(<ComposerSelectors instance={{ ...instances[0], reasoning_effort: raw }} disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
  const pill = screen.getByRole('button', { name: `思考深度：${expected}` });
  expect(pill).toHaveTextContent(expected);
  expect(pill).toHaveAttribute('title', expectedTitle);
});

it('keeps explicit none separate from native inheritance and preserves unknown runtime values', () => {
  const { rerender } = render(<ComposerSelectors instance={{ ...instances[0], reasoning_effort: 'none' }} disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
  expect(screen.getByRole('button', { name: '思考深度：none' })).toHaveTextContent('none');
  expect(screen.getByRole('button', { name: '思考深度：none' })).toHaveAttribute('data-tier', 'off');
  rerender(<ComposerSelectors instance={{ ...instances[0], reasoning_effort: 'xhigh' }} disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
  expect(screen.getByRole('button', { name: '思考深度：xhigh' })).toHaveAttribute('data-tier', 'xhigh');
  rerender(<ComposerSelectors instance={{ ...instances[0], reasoning_effort: 'max' }} disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
  expect(screen.getByRole('button', { name: '思考深度：max' })).toHaveAttribute('data-tier', 'peak');
  rerender(<ComposerSelectors instance={{ ...instances[0], reasoning_effort: 'provider-depth' }} disabled={false} onAgent={vi.fn()} onModel={vi.fn()}/>);
  const customPill = screen.getByRole('button', { name: '思考深度：provider-depth' });
  expect(customPill).toHaveTextContent('provider-…');
  expect(customPill).toHaveAttribute('title', '思考深度：provider-depth');
});

describe('UnifiedModelPopover 3-column redesign', () => {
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
        controls: {
          fast_mode_supported: true,
          default_fast_mode: false,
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
    controls: {
      fast_mode_supported: true,
      default_fast_mode: false,
    },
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
    initialFocus?: 'agent' | 'model';
    codexControls?: NativeModelCatalog['controls'] | null;
    withQuickAdd?: boolean;
  }) {
    const api = new ApiClient('test-key');
    const availableInstances: AgentInstance[] = [
      { ...instances[0], availability: 'available', model: 'gpt-5.4', reasoning_effort: 'high' },
      { ...instances[1], availability: 'available', model: 'claude-sonnet-4-5', reasoning_effort: 'medium' },
    ];
    const currentProject = project({
      version: '3',
      coordinator: { instance_id: 'codex-one', session_id: 'session-1' },
      mode: 'automatic',
      authorization: { native_config: true, model_calls: true, max_turns: 0, used_turns: 0 },
    });

    const resolvedControls = options?.codexControls === null
      ? undefined
      : (options?.codexControls ?? codexCatalog.controls);

    const activeCodexCatalog: NativeModelCatalog = {
      ...codexCatalog,
      controls: resolvedControls,
      items: codexCatalog.items.map(item =>
        item.id === 'gpt-5.4'
          ? { ...item, controls: resolvedControls }
          : item,
      ),
    };

    vi.spyOn(api, 'agentModels').mockImplementation(async (_projectId, runtime) => {
      return runtime === 'claude' ? claudeCatalog : activeCodexCatalog;
    });
    const saveInstance = vi.spyOn(api, 'saveInstance').mockImplementation(async (_projectId, id, body) => {
      const base = availableInstances.find(item => item.instance_id === id) ?? availableInstances[0];
      return {
        ...base,
        version: String(BigInt(body.expected_version) + 1n),
        model: body.model,
        reasoning_effort: body.reasoning_effort !== undefined ? body.reasoning_effort : base.reasoning_effort,
        fast_mode: body.fast_mode !== undefined ? body.fast_mode : base.fast_mode,
      };
    });
    vi.spyOn(api, 'project').mockResolvedValue(currentProject);
    const selectCoordinator = vi.spyOn(api, 'selectCoordinator').mockResolvedValue({
      ...currentProject,
      version: '4',
      coordinator: { instance_id: 'claude-one', session_id: null },
    });
    vi.spyOn(api, 'instances').mockResolvedValue({ items: availableInstances });

    const onClose = vi.fn();
    const onCoordinatorSaved = vi.fn();
    const onModelSaved = vi.fn();
    const onControlsSaved = vi.fn();
    const onQuickAddRuntime = options?.withQuickAdd ? vi.fn() : undefined;
    const onConfigureSource = vi.fn();
    const onManageTeam = vi.fn();
    const onCreateInstance = vi.fn();
    const onRefresh = vi.fn().mockResolvedValue(undefined);

    render(
      <UnifiedModelPopover
        api={api}
        project={currentProject}
        instances={availableInstances}
        readyRuntimes={[
          { runtime: 'codex', label: 'Codex CLI', installed: true },
          { runtime: 'claude', label: 'Claude Code', installed: true },
          { runtime: 'gemini', label: 'Gemini CLI', installed: true },
        ]}
        connected={true}
        initialFocus={options?.initialFocus ?? 'model'}
        onClose={onClose}
        onCoordinatorSaved={onCoordinatorSaved}
        onModelSaved={onModelSaved}
        onControlsSaved={onControlsSaved}
        onQuickAddRuntime={onQuickAddRuntime}
        onCreateInstance={onCreateInstance}
        onConfigureInstance={vi.fn()}
        onConfigureSource={onConfigureSource}
        onManageTeam={onManageTeam}
        onRefresh={onRefresh}
        onFailure={vi.fn()}
      />,
    );

    return {
      api,
      saveInstance,
      selectCoordinator,
      onClose,
      onCoordinatorSaved,
      onModelSaved,
      onControlsSaved,
      onQuickAddRuntime,
      onConfigureSource,
      onManageTeam,
      onCreateInstance,
      onRefresh,
    };
  }

  it('renders separate scoped Agent and Model search inputs, hides bloat, and shows vertical Thinking checklist', async () => {
    setupPopover({ initialFocus: 'model' });

    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const agentSearch = within(dialog).getByLabelText('搜索 Agent');
    const modelSearch = within(dialog).getByLabelText('搜索模型');
    expect(agentSearch).toHaveAttribute('placeholder', '搜索 Agent…');
    expect(modelSearch).toHaveAttribute('placeholder', '搜索模型…');
    expect(modelSearch).toHaveFocus();

    // Removed legacy combined search, section headers, and permanent manual input box
    expect(within(dialog).queryByPlaceholderText('搜索 Agent 或模型…')).not.toBeInTheDocument();
    expect(within(dialog).queryByText('本机已安装 · 快速启用')).not.toBeInTheDocument();
    expect(within(dialog).queryByRole('button', { name: /手动输入/ })).not.toBeInTheDocument();

    // Right Thinking column waits cleanly for catalog options, then renders canonical English tokens
    expect(within(dialog).getByText('思考深度')).toBeVisible();
    const thinkingGroup = await within(dialog).findByRole('radiogroup', { name: '分析实例 思考深度' });
    expect(within(thinkingGroup).getByRole('radio', { name: /^high$/ })).toHaveAttribute('aria-checked', 'true');
    expect(within(thinkingGroup).getByRole('radio', { name: /^xhigh$/ })).toBeVisible();
    expect(within(dialog).getByRole('switch', { name: /快速模式/ })).toBeVisible();

    // Zero inline style attributes inside popover shell
    const shell = dialog.querySelector('.ump-shell');
    expect(shell?.querySelectorAll('[style]').length).toBe(0);

    // Agent search filters Agent rail ONLY and auto-previews matched Agent's models unfiltered
    const rail = within(dialog).getByRole('navigation', { name: 'Agent 列表' });
    fireEvent.change(agentSearch, { target: { value: '审查' } });
    expect(within(rail).queryByRole('button', { name: /分析实例/ })).not.toBeInTheDocument();
    expect(within(rail).getByRole('button', { name: '审查实例' })).toBeVisible();
    await within(dialog).findByRole('option', { name: /Claude Sonnet 4\.5/ });

    // Clear Agent search and return to Codex; Model search filters Models ONLY (keeps Agents intact in rail)
    fireEvent.click(within(dialog).getByRole('button', { name: '清除 Agent 搜索' }));
    const codexAgentBtn = within(rail).getByRole('button', { name: /分析实例/ });
    expect(codexAgentBtn).toBeVisible();
    fireEvent.focus(codexAgentBtn);
    await within(dialog).findByRole('option', { name: /GPT 5\.4/ });

    fireEvent.change(within(dialog).getByLabelText('搜索模型'), { target: { value: '5.3' } });
    expect(within(dialog).queryByRole('option', { name: /GPT 5\.4/ })).not.toBeInTheDocument();
    expect(within(dialog).getByRole('option', { name: /GPT 5\.3 Codex/ })).toBeVisible();
    expect(within(rail).getByRole('button', { name: '审查实例' })).toBeVisible();
  });

  it('reveals an inline custom model action ONLY when typing an unmatched query and saves it on click', async () => {
    const { saveInstance, onModelSaved } = setupPopover();
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    await within(dialog).findByRole('option', { name: /GPT 5\.4/ });

    const modelSearch = within(dialog).getByLabelText('搜索模型');
    fireEvent.change(modelSearch, { target: { value: 'o4-mini-custom' } });

    const customOption = within(dialog).getByRole('option', { name: /使用自定义模型.*o4-mini-custom/ });
    fireEvent.click(customOption);

    await waitFor(() => expect(saveInstance).toHaveBeenCalledOnce());
    expect(saveInstance.mock.calls[0][2]).toMatchObject({ model: 'o4-mini-custom' });
    expect(onModelSaved).toHaveBeenCalledOnce();
  });

  it('saves Thinking effort choices and hides Fast Mode when model does not advertise controls', async () => {
    const first = setupPopover({ codexControls: null });
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    const thinkingGroup = await within(dialog).findByRole('radiogroup', { name: '分析实例 思考深度' });
    expect(within(dialog).queryByRole('switch', { name: /快速模式/ })).not.toBeInTheDocument();

    fireEvent.click(within(thinkingGroup).getByRole('radio', { name: /^xhigh$/ }));
    await waitFor(() => expect(first.saveInstance).toHaveBeenCalledOnce());
    expect(first.saveInstance.mock.calls[0][2]).toMatchObject({
      model: 'gpt-5.4',
      reasoning_effort: 'xhigh',
    });
  });

  it('supports ★ Favorites view across agents and 1-click switching back from a starred row', async () => {
    const { saveInstance, selectCoordinator, onCoordinatorSaved } = setupPopover({ initialFocus: 'agent' });
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });
    expect(within(dialog).getByLabelText('搜索 Agent')).toHaveFocus();

    // Hover/focus Claude instance in rail and star Claude Opus 4.1 (distinct from current model & default)
    const claudeAgentBtn = within(dialog).getByRole('button', { name: '审查实例' });
    fireEvent.focus(claudeAgentBtn);
    await within(dialog).findByRole('option', { name: /Claude Opus 4\.1/ });
    fireEvent.click(within(dialog).getByRole('button', { name: '收藏 Claude Opus 4.1' }));

    // Open ★ 收藏 top item in rail and verify full-color brand avatar appears in favorites list
    const rail = within(dialog).getByRole('navigation', { name: 'Agent 列表' });
    fireEvent.click(within(rail).getByRole('button', { name: /收藏/ }));
    const favList = within(dialog).getByRole('listbox', { name: '收藏的模型列表' });
    const starredClaude = within(favList).getByRole('option', { name: /Claude opus 4 1/i });
    expect(starredClaude.querySelector('.agent-avatar-claude')).not.toBeNull();

    // Clicking the starred row immediately switches coordinator to claude-one + saves (without extra confirm modal)
    fireEvent.click(starredClaude);
    await waitFor(() => expect(onCoordinatorSaved).toHaveBeenCalledOnce());
    expect(selectCoordinator).toHaveBeenCalledOnce();
    expect(selectCoordinator.mock.calls[0][1]).toMatchObject({ instance_id: 'claude-one' });
    expect(saveInstance).toHaveBeenCalledWith(
      'project-research',
      'claude-one',
      expect.objectContaining({ runtime: 'claude', model: 'claude-opus-4-1' }),
    );
  });

  it('invokes quiet footer actions and 1-click installed runtime enablement cleanly', async () => {
    const ctx = setupPopover({ withQuickAdd: true });
    const dialog = screen.getByRole('dialog', { name: '选择主控与模型' });

    fireEvent.click(within(dialog).getByRole('button', { name: /Gemini CLI/ }));
    expect(ctx.onClose).toHaveBeenCalledOnce();
    expect(ctx.onQuickAddRuntime).toHaveBeenCalledWith('gemini');

    fireEvent.click(within(dialog).getByRole('button', { name: '配置来源' }));
    expect(ctx.onConfigureSource).toHaveBeenCalledWith('codex-one');

    fireEvent.click(within(dialog).getByRole('button', { name: '管理团队' }));
    expect(ctx.onManageTeam).toHaveBeenCalledOnce();

    fireEvent.click(within(dialog).getByRole('button', { name: '新建实例' }));
    expect(ctx.onCreateInstance).toHaveBeenCalledOnce();

    fireEvent.click(within(dialog).getByRole('button', { name: '刷新目录' }));
    await waitFor(() => expect(ctx.onRefresh).toHaveBeenCalledOnce());
  });
});
