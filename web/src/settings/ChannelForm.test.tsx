import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { agentConfigBackend, applied, channel, errorResponse, MASK, SECRET } from '../test/agentConfigFixtures';
import type { ChannelWrite } from './types';
import ChannelSettings from './ChannelSettings';
import { endpointProblem } from './ChannelForm';

function setup(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void) {
  const backend = agentConfigBackend(); prepare?.(backend); vi.stubGlobal('fetch', backend.transport);
  render(<ChannelSettings token="key" connected/>); return backend;
}
async function openChannels() {
  fireEvent.click(await screen.findByRole('tab', { name: '模型与服务商' }));
  fireEvent.click(await screen.findByRole('tab', { name: 'API 渠道' }));
}
const puts = (state: ReturnType<typeof agentConfigBackend>['state']) => state.requests.filter(request => request.method === 'PUT').map(request => request.body as ChannelWrite);
const keyInput = (dialog: HTMLElement) => within(dialog).getByLabelText(/API 密钥/) as HTMLInputElement;
afterEach(() => { vi.unstubAllGlobals(); });

describe('channel form', () => {
  it('saves a typed model without requiring an extra Add click and keeps an intentionally unset default otherwise', async () => {
    const { state } = setup(next => { next.state.channels = [channel({ default_model: null })]; });
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' })); fireEvent.click(screen.getByRole('button', { name: '保存修改' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(puts(state)[0].default_model).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '编辑 合成 Anthropic' })); fireEvent.change(screen.getByRole('textbox', { name: '模型 ID' }), { target: { value: 'typed-only-model' } });
    fireEvent.click(screen.getByRole('button', { name: '保存修改' })); await waitFor(() => expect(puts(state)).toHaveLength(2));
    expect(puts(state)[1].models.map(model => model.id)).toEqual(['synthetic-model', 'typed-only-model']); expect(puts(state)[1].default_model).toBe('typed-only-model');
  });
  it('replays a lost save after reconnect with the new token and identical channel body', async () => {
    const backend = agentConfigBackend(); backend.fail('PUT /channels/', 'network'); const headers: string[] = [];
    vi.stubGlobal('fetch', (input: RequestInfo | URL, init?: RequestInit) => { if (init?.method === 'PUT') headers.push(new Headers(init.headers).get('Authorization')!); return backend.transport(input, init); });
    const { rerender } = render(<ChannelSettings token="old" connected/>); await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' }));
    fireEvent.change(screen.getByRole('textbox', { name: '渠道名称' }), { target: { value: '重连后保留' } }); fireEvent.click(screen.getByRole('button', { name: '保存修改' }));
    await screen.findByText('提交结果尚未确认'); rerender(<ChannelSettings token="new" connected/>);
    fireEvent.click(screen.getByRole('button', { name: '重试同一请求' })); await screen.findByRole('article', { name: '渠道 重连后保留' });
    expect(headers).toEqual(['Bearer old', 'Bearer new']); expect(puts(backend.state)[1]).toEqual(puts(backend.state)[0]);
  });
  it('creates a channel from a preset with a write-only key that is only ever shown as a mask', async () => {
    const { state } = setup(backend => { backend.state.channels = []; });
    await openChannels();
    expect(await screen.findByText('还没有渠道')).toBeVisible();
    fireEvent.click(screen.getAllByRole('button', { name: '新建渠道' })[0]); const dialog = await screen.findByRole('dialog', { name: '新建渠道' });
    fireEvent.click(within(within(dialog).getByRole('group', { name: '提供方预设' })).getByRole('button', { name: 'OpenAI Responses' }));
    expect(within(dialog).getByRole('textbox', { name: 'API 地址' })).toHaveValue('https://api.openai.com/v1'); expect(within(dialog).getByRole('textbox', { name: '渠道名称' })).toHaveValue('OpenAI Responses');
    const input = keyInput(dialog); expect(input).toHaveAttribute('type', 'password'); expect(input).toHaveAttribute('autocomplete', 'new-password');
    fireEvent.change(input, { target: { value: SECRET } });
    fireEvent.change(within(dialog).getByRole('textbox', { name: '模型 ID' }), { target: { value: 'synthetic-responses' } }); fireEvent.keyDown(within(dialog).getByRole('textbox', { name: '模型 ID' }), { key: 'Enter' });
    expect(within(dialog).getByRole('radio', { name: '设为默认模型 synthetic-responses' })).toBeChecked();
    fireEvent.click(within(dialog).getByRole('button', { name: '创建渠道' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(await screen.findByText('已保存“OpenAI Responses”。')).toBeVisible();
    expect(state.requests.some(request => request.path.endsWith('/apply'))).toBe(false);
    const [body] = puts(state); expect(body).toMatchObject({ expected_version: '0', preset_id: 'openai-responses', protocol: 'openai-responses', auth: 'bearer', key: { op: 'set', value: SECRET }, default_model: 'synthetic-responses', allow_loopback_http: false });
    expect(state.requests.find(request => request.method === 'PUT')!.path).not.toContain(SECRET);
    const detail = screen.getByRole('region', { name: '渠道详情 OpenAI Responses' }); expect(detail).toHaveTextContent('Bearer 令牌'); expect(detail).toHaveTextContent(`密钥已保存 ${MASK}`);
    expect(document.body.textContent).not.toContain(SECRET); expect(JSON.stringify(window.localStorage)).not.toContain(SECRET); expect(window.location.href).not.toContain(SECRET);
  });
  it('keeps the saved key when the field is left empty and clears it only for an unauthenticated channel', async () => {
    const { state } = setup();
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: '编辑渠道 · 合成 Anthropic' });
    expect(keyInput(dialog)).toHaveValue(''); expect(keyInput(dialog)).toHaveAttribute('placeholder', '留空保留现有密钥'); expect(within(dialog).getByText(`已保存 ${MASK}`)).toBeVisible();
    fireEvent.change(within(dialog).getByRole('textbox', { name: '渠道名称' }), { target: { value: '改名后的渠道' } }); fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' }));
    await waitFor(() => expect(puts(state)).toHaveLength(1)); expect(puts(state)[0]).toMatchObject({ expected_version: '1', name: '改名后的渠道', key: { op: 'keep' } });
    fireEvent.click(await screen.findByRole('button', { name: '编辑 改名后的渠道' })); const next = await screen.findByRole('dialog', { name: '编辑渠道 · 改名后的渠道' });
    fireEvent.click(within(next).getByText('更多设置')); fireEvent.change(within(next).getByRole('combobox', { name: /^认证方式/ }), { target: { value: 'none' } }); expect(within(next).getByText(/保存后会清除此渠道已保存的密钥/)).toBeVisible(); expect(within(next).queryByLabelText(/API 密钥/)).not.toBeInTheDocument();
    fireEvent.click(within(next).getByRole('button', { name: '保存修改' })); await waitFor(() => expect(puts(state)).toHaveLength(2)); expect(puts(state)[1]).toMatchObject({ expected_version: '2', auth: 'none', key: { op: 'clear' } });
    expect(await screen.findByText('无认证')).toBeVisible();
  });
  it('explains endpoint, key and loopback rules before sending anything', async () => {
    const { state } = setup(backend => { backend.state.channels = []; });
    await openChannels();
    fireEvent.click((await screen.findAllByRole('button', { name: '新建渠道' }))[0]); const dialog = await screen.findByRole('dialog', { name: '新建渠道' });
    const save = () => fireEvent.click(within(dialog).getByRole('button', { name: '创建渠道' }));
    save(); expect(within(dialog).getByRole('alert')).toHaveTextContent('请填写渠道名称'); expect(within(dialog).getByRole('textbox', { name: '渠道名称' })).toHaveFocus();
    fireEvent.change(within(dialog).getByRole('textbox', { name: '渠道名称' }), { target: { value: '本机' } }); fireEvent.click(within(dialog).getByText('更多设置')); fireEvent.change(within(dialog).getByRole('textbox', { name: '提供方名称' }), { target: { value: '本机服务' } });
    const url = within(dialog).getByRole('textbox', { name: 'API 地址' });
    fireEvent.change(url, { target: { value: 'http://remote.example/v1' } }); save(); expect(within(dialog).getByRole('alert')).toHaveTextContent('HTTP 只允许本机回环地址');
    fireEvent.change(url, { target: { value: 'http://127.0.0.1:8080/v1' } }); save(); expect(within(dialog).getByRole('alert')).toHaveTextContent('请勾选确认');
    fireEvent.click(within(dialog).getByRole('checkbox', { name: '使用本机 HTTP 连接（不加密）' })); save(); expect(within(dialog).getByRole('alert')).toHaveTextContent('此认证方式需要密钥');
    fireEvent.change(keyInput(dialog), { target: { value: ' padded ' } }); save(); expect(within(dialog).getByRole('alert')).toHaveTextContent('密钥首尾不能有空格');
    fireEvent.change(keyInput(dialog), { target: { value: '8080' } }); save(); expect(within(dialog).getByRole('alert')).toHaveTextContent('密钥不能出现在端点、代理或模型编号中');
    expect(puts(state)).toHaveLength(0);
    fireEvent.change(keyInput(dialog), { target: { value: SECRET } }); save(); await waitFor(() => expect(puts(state)).toHaveLength(1)); expect(puts(state)[0]).toMatchObject({ base_url: 'http://127.0.0.1:8080/v1', allow_loopback_http: true });
  });
  it('edits the model list and refuses duplicates', async () => {
    const { state } = setup();
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: /编辑渠道/ });
    const add = within(dialog).getByRole('textbox', { name: '模型 ID' });
    fireEvent.change(add, { target: { value: 'synthetic-model' } }); fireEvent.click(within(dialog).getByRole('button', { name: '添加' })); expect(within(dialog).getByRole('alert')).toHaveTextContent('已在列表中');
    fireEvent.change(add, { target: { value: 'second-model' } }); fireEvent.click(within(dialog).getByRole('button', { name: '添加' }));
    fireEvent.click(within(dialog).getByRole('radio', { name: '设为默认模型 second-model' })); fireEvent.click(within(dialog).getByRole('button', { name: '移除模型 synthetic-model' }));
    fireEvent.click(within(dialog).getByRole('button', { name: '移除模型 second-model' })); expect(within(dialog).queryByRole('list', { name: '渠道模型列表' })).not.toBeInTheDocument();
    fireEvent.change(add, { target: { value: 'third-model' } }); fireEvent.click(within(dialog).getByRole('button', { name: '添加' }));
    fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' })); await waitFor(() => expect(puts(state)).toHaveLength(1));
    expect(puts(state)[0]).toMatchObject({ models: [{ id: 'third-model', label: null, origin: 'manual', observed_at: null }], default_model: 'third-model' });
  });
  it('keeps the draft on a version conflict and saves against the reviewed latest version', async () => {
    const { state, fail } = setup(); fail('PUT /channels/', errorResponse('version_conflict', 409));
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: /编辑渠道/ });
    fireEvent.change(within(dialog).getByRole('textbox', { name: '渠道名称' }), { target: { value: '我的草稿' } }); fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' }));
    expect(await within(dialog).findByText('渠道已在别处修改或删除，你的填写内容仍保留。')).toBeVisible();
    await waitFor(() => expect(document.activeElement).toContainElement(within(dialog).getByRole('alert')));
    state.channels = [channel({ version: '2', base_url: 'https://other.example/anthropic', key_mask: null })];
    fireEvent.click(within(dialog).getByRole('button', { name: '载入最新版本' })); expect(await within(dialog).findByText('最新保存版本 v2')).toBeVisible();
    expect(within(dialog).getByRole('heading', { name: '最新保存版本 v2' })).toHaveFocus();
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument(); expect(within(dialog).queryByRole('button', { name: '载入最新版本' })).not.toBeInTheDocument();
    expect(within(dialog).getByText('https://other.example/anthropic')).toBeVisible(); expect(within(dialog).getByRole('button', { name: '保存修改' })).toBeDisabled();
    expect(within(dialog).getByRole('textbox', { name: '渠道名称' })).toHaveValue('我的草稿');
    fireEvent.click(within(dialog).getByRole('button', { name: '保留当前编辑' }));
    expect(within(dialog).queryByText(/已保存 /)).not.toBeInTheDocument(); expect(keyInput(dialog)).toHaveAttribute('placeholder', '粘贴 API 密钥');
    expect(document.activeElement).toContainElement(within(dialog).getByText('已核对最新版本，下一次保存将使用当前表单。'));
    fireEvent.change(keyInput(dialog), { target: { value: SECRET } }); fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' }));
    await waitFor(() => expect(puts(state)).toHaveLength(2)); expect(puts(state)[1]).toMatchObject({ expected_version: '2', name: '我的草稿', key: { op: 'set', value: SECRET } });
  });
  it('replaces the draft only after explicitly choosing the latest saved content', async () => {
    const { state, fail } = setup(); fail('PUT /channels/', errorResponse('version_conflict', 409));
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: /编辑渠道/ });
    fireEvent.change(within(dialog).getByRole('textbox', { name: '渠道名称' }), { target: { value: '未保存的名称' } });
    fireEvent.change(within(dialog).getByRole('textbox', { name: '模型 ID' }), { target: { value: 'unsaved-model' } });
    fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' })); await within(dialog).findByText('渠道已在别处修改或删除，你的填写内容仍保留。');
    state.channels = [channel({ version: '2', name: '另一窗口的名称', base_url: 'https://latest.example/v1' })];
    fireEvent.click(within(dialog).getByRole('button', { name: '载入最新版本' })); await within(dialog).findByRole('heading', { name: '最新保存版本 v2' });
    fireEvent.click(within(dialog).getByRole('button', { name: '改用最新内容' }));
    expect(within(dialog).getByRole('textbox', { name: '渠道名称' })).toHaveValue('另一窗口的名称'); expect(within(dialog).getByRole('textbox', { name: '模型 ID' })).toHaveValue('');
    expect(document.activeElement).toContainElement(within(dialog).getByText('已载入最新内容，可继续编辑。'));
    fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' })); await waitFor(() => expect(puts(state)).toHaveLength(2));
    expect(puts(state)[1]).toMatchObject({ expected_version: '2', name: '另一窗口的名称', base_url: 'https://latest.example/v1' });
    expect(puts(state)[1].models.map(model => model.id)).toEqual(['synthetic-model']);
  });
  it('reports a channel deleted elsewhere and an unreadable latest version', async () => {
    const { state, fail } = setup(); fail('PUT /channels/', errorResponse('version_conflict', 409), errorResponse('version_conflict', 409));
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: /编辑渠道/ });
    fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' })); fail('GET /channels', 'network');
    fireEvent.click(await within(dialog).findByRole('button', { name: '载入最新版本' })); expect(await within(dialog).findByText('暂时无法读取最新版本，请稍后再试。')).toBeVisible();
    state.channels = []; fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' }));
    fireEvent.click(await within(dialog).findByRole('button', { name: '载入最新版本' })); expect(await within(dialog).findByText(/此渠道已不存在/)).toBeVisible();
  });
  it('returns to search when a reviewed external rename filters the edited channel out before cancellation', async () => {
    const { state, fail } = setup(); fail('PUT /channels/', errorResponse('version_conflict', 409));
    await openChannels();
    const search = await screen.findByRole('textbox', { name: '搜索渠道' }); fireEvent.change(search, { target: { value: '合成 Anthropic' } });
    const edit = screen.getByRole('button', { name: '编辑 合成 Anthropic' }); edit.focus(); fireEvent.click(edit);
    fireEvent.click(screen.getByRole('button', { name: '保存修改' })); await screen.findByText('渠道已在别处修改或删除，你的填写内容仍保留。');
    state.channels = [channel({ version: '2', name: '另一窗口的名称' })]; fireEvent.click(screen.getByRole('button', { name: '载入最新版本' }));
    await screen.findByRole('heading', { name: '最新保存版本 v2' }); fireEvent.click(screen.getByRole('button', { name: '取消' }));
    expect(search).toHaveFocus(); expect(search).toHaveValue('合成 Anthropic'); expect(screen.getByText('没有匹配的渠道，请调整关键词或协议筛选。')).toBeVisible();
    expect(puts(state)).toHaveLength(1);
  });
  it('returns to the same Agent selection if reviewing a completed channel removes its edit shortcut', async () => {
    const { state, fail } = setup(backend => { backend.state.channels = [channel({ models: [], default_model: null })]; }); fail('PUT /channels/', errorResponse('version_conflict', 409));
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '用于 Agent 合成 Anthropic' }));
    const writer = screen.getByRole('article', { name: 'Claude Code 渠道' }); const edit = within(writer).getByRole('button', { name: '编辑所选渠道' }); edit.focus(); fireEvent.click(edit);
    fireEvent.click(screen.getByRole('button', { name: '保存并继续' })); await screen.findByText('渠道已在别处修改或删除，你的填写内容仍保留。');
    state.channels = [channel({ version: '2' })]; fireEvent.click(screen.getByRole('button', { name: '载入最新版本' }));
    await screen.findByRole('heading', { name: '最新保存版本 v2' }); expect(within(writer).queryByRole('button', { name: '编辑所选渠道' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '取消' })); expect(within(writer).getByRole('combobox', { name: '选择渠道' })).toHaveFocus();
    expect(within(writer).getByRole('button', { name: '预览应用' })).toBeEnabled(); expect(puts(state)).toHaveLength(1);
  });
  it('retries an unknown save with the identical request and explains an invalid one', async () => {
    const { state, fail } = setup(); fail('PUT /channels/', 'network', errorResponse('invalid_config', 400));
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '编辑 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: /编辑渠道/ });
    fireEvent.change(keyInput(dialog), { target: { value: SECRET } }); fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' }));
    expect(await within(dialog).findByText('提交结果尚未确认')).toBeVisible(); expect(within(dialog).getByRole('button', { name: '保存修改' })).toBeDisabled();
    fireEvent.click(within(dialog).getByRole('button', { name: '重试同一请求' })); expect(await within(dialog).findByText(/请核对名称、端点/)).toBeVisible();
    const [first, second] = state.requests.filter(request => request.method === 'PUT'); expect(second.body).toEqual(first.body);
    fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' })); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });
  it('notes that a channel in use is not re-applied by saving', async () => {
    setup(backend => { backend.state.applied.claude = applied('claude', { status: 'managed', version: '1', channel_id: 'channel-a', channel_version: '1' }); });
    await openChannels();
    expect(await screen.findByText('Claude Code 使用中')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '编辑 合成 Anthropic' }));
    const dialog = await screen.findByRole('dialog', { name: /编辑渠道/ }); expect(within(dialog).getByText(/Claude Code 正在使用此渠道，修改后重新应用即可生效/)).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '保存修改' })); expect(await screen.findByText(/Claude Code 重新应用后生效/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '关闭提示' })); expect(screen.queryByText(/Claude Code 重新应用后生效/)).not.toBeInTheDocument();
  });
  it('mirrors the endpoint rule', () => {
    expect(endpointProblem('', false)).toMatch('请填写'); expect(endpointProblem('https://', false)).toMatch('完整'); expect(endpointProblem('https://a.example/v1?x', false)).toMatch('查询');
    expect(endpointProblem('ftp://a', false)).toMatch('https://'); expect(endpointProblem('http://[::1]:9/v1', true)).toBeNull(); expect(endpointProblem('https://a.example', false)).toBeNull();
    expect(endpointProblem('https://:443/v1', false)).not.toBeNull(); expect(endpointProblem('http://127.999.0.1/v1', true)).not.toBeNull();
  });
});

describe('deleting a channel', () => {
  it('refuses a channel in use and deletes an unused one without touching native files', async () => {
    const { state } = setup(backend => {
      backend.state.channels = [channel(), channel({ id: 'channel-b', name: '备用渠道' })];
      backend.state.applied.claude = applied('claude', { status: 'managed', version: '1', channel_id: 'channel-a', channel_version: '1' });
    });
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '删除 合成 Anthropic' })); const blocked = await screen.findByRole('dialog', { name: '删除渠道 · 合成 Anthropic' });
    expect(within(blocked).getByText(/正被 Claude Code 使用，不能删除/)).toBeVisible(); expect(within(blocked).getByRole('button', { name: '删除渠道' })).toBeDisabled(); fireEvent.click(within(blocked).getByRole('button', { name: '取消' }));
    fireEvent.click(screen.getByRole('button', { name: '查看渠道 备用渠道' })); fireEvent.click(screen.getByRole('button', { name: '删除 备用渠道' })); const dialog = await screen.findByRole('dialog', { name: '删除渠道 · 备用渠道' });
    expect(within(dialog).getByText(/Agent 本机配置和原值备份会保留/)).toBeVisible(); fireEvent.click(within(dialog).getByRole('button', { name: '删除渠道' }));
    expect(await screen.findByText('渠道“备用渠道”已删除；本机 Agent 配置未改变。')).toBeVisible(); expect(screen.queryByRole('article', { name: '渠道 备用渠道' })).not.toBeInTheDocument();
    expect(state.requests.find(request => request.path === '/channels/channel-b/delete')!.body).toEqual({ command_id: expect.any(String), expected_version: '1' });
    expect(state.requests.some(request => request.path.startsWith('/agents/') && request.method === 'POST')).toBe(false);
  });
  it('explains a server-side active channel and a concurrent change', async () => {
    const { fail } = setup(); fail('POST /channels/channel-a/delete', errorResponse('active_channel', 409), errorResponse('version_conflict', 409));
    await openChannels();
    fireEvent.click(await screen.findByRole('button', { name: '删除 合成 Anthropic' })); const dialog = await screen.findByRole('dialog', { name: /删除渠道/ });
    fireEvent.click(within(dialog).getByRole('button', { name: '删除渠道' })); expect(await within(dialog).findByText('渠道仍在使用，请先切换、恢复或停止管理。')).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '删除渠道' })); expect(await within(dialog).findByText('渠道已在别处修改，请关闭后刷新再删除。')).toBeVisible();
  });
});
