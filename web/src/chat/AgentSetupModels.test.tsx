import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { catalogLaunchView, instances, project, runtimeCatalog, runtimeOption } from '../test/chatFixtures';
import AgentSetup from './AgentSetup';
import type { AgentInstance, RuntimeOption } from './types';
import { PRESERVED_MODEL_HINT } from './labels';

function setup(sessionModels: boolean, existing: boolean, override: Partial<RuntimeOption> = {}) {
  const api = new ApiClient('key');
  const targetOption = runtimeOption({
    runtime: override.runtime ?? 'opencode',
    display_name: override.display_name ?? 'OpenCode',
    model_arguments: false,
    ...(sessionModels ? { model_selection: 'session_config' as const } : {}),
    ...override,
  });
  const instance: AgentInstance = { ...instances[0], runtime: targetOption.runtime, label: '阅读助手', model: null };
  vi.spyOn(api, 'agentRuntimes').mockResolvedValue({ ...runtimeCatalog, items: runtimeCatalog.items.map(item => item.runtime === 'opencode' ? targetOption : item) });
  vi.spyOn(api, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
  vi.spyOn(api, 'agentModels').mockResolvedValue({ runtime: targetOption, items: [], default_model: null, notices: [] });
  vi.spyOn(api, 'nativeProfile').mockResolvedValue({ configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } });
  vi.spyOn(api, 'instanceLaunch').mockImplementation(async () => catalogLaunchView(instance, targetOption, false));
  vi.spyOn(api, 'saveInstanceLaunch').mockImplementation(async (_project, id) => ({ ...instance, instance_id: id, version: '2', availability: 'available' as const }));
  const save = vi.spyOn(api, 'saveInstance').mockImplementation(async (_project, id, body) => ({ ...instance, ...body, instance_id: id, version: '2' }));
  render(<AgentSetup api={api} project={project()} instances={existing ? [instance] : []} connected onClose={vi.fn()} onSaved={vi.fn()} onRefresh={vi.fn().mockResolvedValue(undefined)} onFailure={vi.fn()}/>);
  return { api, save };
}

function chooseCustomModel(label: RegExp, modelId: string) {
  fireEvent.click(screen.getByRole('combobox', { name: label }));
  const picker = screen.getByRole('dialog', { name: '选择模型' });
  fireEvent.click(within(picker).getByRole('button', { name: '自定义模型 ID' }));
  const custom = screen.getByRole('dialog', { name: '自定义模型' });
  fireEvent.change(within(custom).getByLabelText('模型 ID'), { target: { value: modelId } });
  fireEvent.click(within(custom).getByRole('button', { name: '采用此模型' }));
}

describe('collaboration instance model capability', () => {
  it('edits an existing instance using advertised session configuration', async () => {
    const { save } = setup(true, true);
    await waitFor(() => expect(screen.getByRole('button', { name: '修改模型 阅读助手' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '修改模型 阅读助手' }));
    chooseCustomModel(/^模型/, 'provider/research');
    fireEvent.click(screen.getByRole('button', { name: '保存模型' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][2].model).toBe('provider/research');
  });
  it.each([true, false])('preserves new-instance model support and older-service fallback when session capability is %s', async sessionModels => {
    const { save } = setup(sessionModels, false);
    fireEvent.click(await screen.findByRole('radio', { name: /OpenCode/ }));
    fireEvent.click(screen.getByText('名称与说明', { selector: 'summary' }));
    fireEvent.change(screen.getByLabelText(/^名称/), { target: { value: '文献助手' } });
    if (sessionModels) {
      chooseCustomModel(/^模型名称/, 'provider/research');
    } else {
      expect(screen.getByText('此 Agent 当前使用 默认模型。')).toBeVisible();
      fireEvent.click(screen.getByRole('combobox', { name: /^模型名称/ }));
      const picker = screen.getByRole('dialog', { name: '选择模型' });
      expect(within(picker).queryByRole('button', { name: '自定义模型 ID' })).not.toBeInTheDocument();
      fireEvent.click(within(picker).getByRole('button', { name: '关闭对话框' }));
    }
    fireEvent.click(screen.getByRole('button', { name: '仅添加' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][2]).toMatchObject({ runtime: 'opencode', model: sessionModels ? 'provider/research' : null });
  });
  it.each([true, false])('explains fast-agent model recovery for an existing=%s instance while allowing its intended save', async existing => {
    const { api, save } = setup(false, existing, { runtime: 'fast-agent', display_name: 'fast-agent', model_arguments: true, model_selection: 'arguments', model_resume: 'preserve' });
    const send = vi.spyOn(api, 'sendMessage');
    if (existing) {
      await waitFor(() => expect(screen.getByRole('button', { name: '修改模型 阅读助手' })).toBeEnabled());
      fireEvent.click(screen.getByRole('button', { name: '修改模型 阅读助手' }));
      expect(screen.getByText(PRESERVED_MODEL_HINT)).toBeVisible();
      expect(screen.queryByText(/会提示重启以加载新模型/)).not.toBeInTheDocument();
      chooseCustomModel(/^模型/, 'provider/next');
    } else {
      fireEvent.click(await screen.findByRole('radio', { name: /fast-agent/ }));
      expect(screen.getByText(PRESERVED_MODEL_HINT)).toBeVisible();
      fireEvent.click(screen.getByText('名称与说明', { selector: 'summary' }));
      fireEvent.change(screen.getByLabelText(/^名称/), { target: { value: '新阅读助手' } });
      chooseCustomModel(/^模型名称/, 'provider/next');
    }
    expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: existing ? '保存模型' : '仅添加' }));
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][2]).toMatchObject({ runtime: 'fast-agent', model: 'provider/next' });
    expect(send).not.toHaveBeenCalled();
  });
});
