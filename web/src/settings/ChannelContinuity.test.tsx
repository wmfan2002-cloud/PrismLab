import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { agentConfigBackend, channel, SECRET } from '../test/agentConfigFixtures';
import ChannelSettings from './ChannelSettings';
import type { ChannelWrite } from './types';

function setup(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void) {
  const backend = agentConfigBackend(); prepare?.(backend); vi.stubGlobal('fetch', backend.transport);
  const view = render(<ChannelSettings token="key" connected/>); return { ...backend, ...view };
}
const puts = (state: ReturnType<typeof agentConfigBackend>['state']) => state.requests.filter(request => request.method === 'PUT');
const nonLoginStatus = (state: ReturnType<typeof agentConfigBackend>['state']) => state.requests.filter(request => request.path !== '/api/v1/agent-runtimes/login-status');
async function writers() {
  fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
  await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
  const select = (name: string) => {
    const navBtn = within(screen.getByRole('navigation', { name: '选择要配置的 Agent' })).getByRole('button', { name: new RegExp(`^${name}(?:\\s|$)`) });
    if (navBtn.getAttribute('aria-current') !== 'true') fireEvent.click(navBtn);
    const configTab = screen.getByRole('tab', { name: '配置' });
    if (configTab.getAttribute('aria-selected') !== 'true') fireEvent.click(configTab);
    return screen.getByRole('article', { name: `${name} 渠道` });
  };
  return { get codex() { return select('Codex CLI'); }, get claude() { return select('Claude Code'); } };
}
function fillNew(name: string) {
  fireEvent.change(screen.getByRole('textbox', { name: '渠道名称' }), { target: { value: name } });
  fireEvent.change(screen.getByRole('textbox', { name: 'API 地址' }), { target: { value: 'https://synthetic.example/v1' } });
  fireEvent.change(screen.getByLabelText(/API 密钥/), { target: { value: SECRET } });
  fireEvent.change(screen.getByRole('textbox', { name: '模型 ID' }), { target: { value: 'synthetic-responses' } });
}
function writer(card: HTMLElement) {
  const name = card.getAttribute('aria-label')!.replace(/ 渠道$/, '');
  const navBtn = within(screen.getByRole('navigation', { name: '选择要配置的 Agent' })).getByRole('button', { name: new RegExp(`^${name}(?:\\s|$)`) });
  if (navBtn.getAttribute('aria-current') !== 'true') fireEvent.click(navBtn);
  const configTab = screen.getByRole('tab', { name: '配置' });
  if (configTab.getAttribute('aria-selected') !== 'true') fireEvent.click(configTab);
  const sourceBtn = within(card).getByRole('button', { name: '使用 API 渠道' });
  if (sourceBtn.getAttribute('aria-pressed') !== 'true') fireEvent.click(sourceBtn);
  return within(card);
}
afterEach(() => vi.unstubAllGlobals());

describe('Agent channel continuity', () => {
  it('creates for the selected Agent, returns to it, and previews only after a separate action', async () => {
    const { state } = setup(); const { codex, claude } = await writers();
    const otherSelection = writer(claude).getByRole('combobox', { name: '选择渠道' });
    fireEvent.click(writer(codex).getByRole('button', { name: '新建渠道' }));
    const dialog = screen.getByRole('dialog', { name: '为 Codex CLI 新建渠道' });
    expect(within(dialog).getByRole('combobox', { name: '协议', hidden: true })).toHaveValue('openai-responses');
    expect(within(dialog).getByRole('combobox', { name: '认证方式', hidden: true })).toHaveValue('bearer');
    expect(within(dialog).getByText('更多设置').closest('summary')).toHaveTextContent('OpenAI Responses');
    expect(within(dialog).getByLabelText('提供方名称')).not.toBeVisible();
    fillNew('新研究连接'); expect(nonLoginStatus(state).every(request => request.method === 'GET')).toBe(true);
    fireEvent.click(within(dialog).getByRole('button', { name: '保存并继续' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    const selection = writer(codex).getByRole('combobox', { name: '选择渠道' });
    expect(screen.getByRole('tab', { name: 'Agent 管理' })).toHaveAttribute('aria-selected', 'true');
    expect(selection).toHaveDisplayValue('新研究连接'); expect(selection).toHaveFocus();
    expect(otherSelection).toHaveValue('channel-a');
    expect(puts(state)[0].body).toMatchObject({ protocol: 'openai-responses', auth: 'bearer', provider_label: '新研究连接', default_model: 'synthetic-responses' });
    expect(nonLoginStatus(state).filter(request => request.method === 'POST')).toHaveLength(0);
    fireEvent.click(writer(codex).getByRole('button', { name: '预览应用' }));
    await screen.findByRole('dialog', { name: '应用到 Codex CLI' });
    await waitFor(() => expect(state.requests.some(request => request.path === '/agents/codex/preview')).toBe(true));
    expect(state.requests.find(request => request.path === '/agents/codex/preview')?.body).toMatchObject({ channel_id: (selection as HTMLSelectElement).value, channel_version: '1' });
    expect(state.requests.some(request => request.path.endsWith('/apply'))).toBe(false);
  });

  it('repairs a selected channel in place without rewriting its protocol or another Agent selection', async () => {
    const { state } = setup(next => { next.state.channels = [channel({ models: [], default_model: null }), channel({ id: 'responses', name: 'Codex 已选连接', protocol: 'openai-responses', auth: 'bearer' })]; });
    const { claude, codex } = await writers();
    fireEvent.click(writer(claude).getByRole('button', { name: '编辑所选渠道' }));
    expect(screen.getByRole('combobox', { name: '协议', hidden: true })).toHaveValue('anthropic-messages');
    fireEvent.change(screen.getByRole('textbox', { name: '模型 ID' }), { target: { value: 'synthetic-model' } });
    fireEvent.click(screen.getByRole('button', { name: '保存并继续' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(writer(claude).getByRole('combobox', { name: '选择渠道' })).toHaveFocus();
    expect(writer(claude).getByRole('button', { name: '预览应用' })).toBeEnabled();
    expect(writer(codex).getByRole('combobox', { name: '选择渠道' })).toHaveValue('responses');
    expect(puts(state)[0].body).toMatchObject({ expected_version: '1', provider_label: '合成提供方', protocol: 'anthropic-messages', auth: 'x-api-key', key: { op: 'keep' }, default_model: 'synthetic-model' });
    expect(state.requests.some(request => request.path.endsWith('/apply'))).toBe(false);
  });

  it('keeps the original Agent and request through an unknown save, then returns after the same request succeeds', async () => {
    const { state, fail } = setup(); fail('PUT /channels/', 'network'); const { codex } = await writers();
    fireEvent.click(writer(codex).getByRole('button', { name: '新建渠道' })); fillNew('待核对连接');
    fireEvent.click(screen.getByRole('button', { name: '保存并继续' }));
    await screen.findByText('提交结果尚未确认');
    expect(screen.getByRole('dialog', { name: '为 Codex CLI 新建渠道' })).toBeVisible();
    expect(screen.getByRole('textbox', { name: '渠道名称' })).toHaveValue('待核对连接');
    expect(screen.getByRole('button', { name: '取消' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试同一请求' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(puts(state)[1].body).toEqual(puts(state)[0].body);
    expect(writer(codex).getByRole('combobox', { name: '选择渠道' })).toHaveDisplayValue('待核对连接');
    expect(writer(codex).getByRole('combobox', { name: '选择渠道' })).toHaveFocus();
  });

  it('allows a different preset but keeps its incompatibility visible after saving for an Agent', async () => {
    const { state } = setup(); const { codex } = await writers();
    fireEvent.click(writer(codex).getByRole('button', { name: '新建渠道' }));
    fireEvent.click(within(screen.getByRole('group', { name: '提供方预设' })).getByRole('button', { name: 'Anthropic' }));
    fireEvent.change(screen.getByLabelText(/API 密钥/), { target: { value: SECRET } });
    fireEvent.change(screen.getByRole('textbox', { name: '模型 ID' }), { target: { value: 'synthetic-claude' } });
    fireEvent.click(screen.getByRole('button', { name: '保存并继续' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(writer(codex).getByRole('combobox', { name: '选择渠道' })).toHaveDisplayValue('Anthropic（需调整）');
    expect(writer(codex).getByRole('button', { name: '预览应用' })).toBeDisabled();
    expect(writer(codex).getByText('Codex 只支持 OpenAI Responses 协议。')).toBeVisible();
    expect((puts(state)[0].body as ChannelWrite).protocol).toBe('anthropic-messages');
    expect(state.requests.some(request => request.path.endsWith('/preview') || request.path.endsWith('/apply'))).toBe(false);
  });

  it('restores the creation trigger after cancellation and disables creation and editing offline', async () => {
    const { state, rerender } = setup(); const { codex } = await writers();
    const create = writer(codex).getByRole('button', { name: '新建渠道' }); create.focus(); fireEvent.click(create);
    fireEvent.click(screen.getByRole('button', { name: '取消' })); expect(create).toHaveFocus();
    rerender(<ChannelSettings token="key" connected={false}/>);
    expect(create).toBeDisabled(); expect(writer(codex).getByRole('button', { name: '编辑所选渠道' })).toBeDisabled();
    expect(nonLoginStatus(state).every(request => request.method === 'GET')).toBe(true);
  });

  it.each([false, true])('keeps an untouched suggestion when the list reorders (initially empty: %s)', async initiallyEmpty => {
    const first = channel({ id: 'first', protocol: 'openai-responses', auth: 'bearer' });
    const { state } = setup(next => { next.state.channels = initiallyEmpty ? [] : [first]; });
    const { claude, codex } = await writers();
    if (initiallyEmpty) {
      expect(writer(claude).getByRole('combobox', { name: '选择渠道' })).toBeDisabled();
      state.channels.push(first); fireEvent.click(screen.getByRole('button', { name: '刷新设置' }));
      await waitFor(() => expect(writer(claude).getByRole('combobox', { name: '选择渠道' })).toHaveValue('first'));
    }
    expect(writer(claude).getByRole('combobox', { name: '选择渠道' })).toHaveValue('first');
    state.channels.unshift(channel({ id: 'sorted-first', name: '新的排序首项', protocol: 'openai-responses', auth: 'bearer' }));
    fireEvent.click(screen.getByRole('button', { name: '刷新设置' }));
    await writer(codex).findByRole('option', { name: '新的排序首项' });
    expect(writer(codex).getByRole('combobox', { name: '选择渠道' })).toHaveValue('first');
    expect(writer(claude).getByRole('combobox', { name: '选择渠道' })).toHaveValue('first');
    expect(nonLoginStatus(state).every(request => request.method === 'GET')).toBe(true);
  });

  it('reveals an invalid provider override before focusing the error and preserves it on save', async () => {
    const { state } = setup();
    fireEvent.click(await screen.findByRole('tab', { name: '模型与服务商' }));
    fireEvent.click(await screen.findByRole('tab', { name: 'API 渠道' }));
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' }));
    const summary = screen.getByText('更多设置').closest('summary')!; fireEvent.click(summary);
    fireEvent.change(screen.getByRole('textbox', { name: '提供方名称' }), { target: { value: ' wrong ' } });
    fireEvent.click(summary); expect(screen.getByLabelText('提供方名称')).not.toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '保存修改' }));
    expect(screen.getByRole('textbox', { name: '提供方名称' })).toHaveFocus();
    expect(screen.getByRole('alert')).toHaveTextContent('请填写提供方名称'); expect(puts(state)).toHaveLength(0);
    fireEvent.change(screen.getByRole('textbox', { name: '提供方名称' }), { target: { value: '自定义别名' } });
    fireEvent.click(screen.getByRole('button', { name: '保存修改' }));
    await waitFor(() => expect(puts(state)).toHaveLength(1));
    expect(puts(state)[0].body).toMatchObject({ provider_label: '自定义别名', key: { op: 'keep' } });
  });
});
