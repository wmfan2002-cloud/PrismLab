import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { CHANNEL_SETTINGS } from '../shell/Navigation';
import { instances } from '../test/chatFixtures';
import { agent, catalog } from '../test/agentConfigFixtures';
import NativeProfileDialog from './NativeProfileDialog';
import type { NativeProfilePreview, NativeProfileState } from './types';

const state: NativeProfileState = { configured: false, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: { source_root: 'D:\\native', global_config_file: null }, capabilities: { automatic: true, fine: false, summary_only: false, reason: '精细阻断能力尚未提供' } };
const preview: NativeProfilePreview = { runtime: 'codex', source_root: 'D:\\native', private_native_root: 'D:\\private\\instance', files: [{ source_path: 'D:\\native\\config.toml', relative_path: 'config.toml', category: 'configuration' }], notes: ['文件内容在获准启动时才读取。'], capabilities: state.capabilities };
function setup(initial: NativeProfileState | Promise<NativeProfileState> = state) {
  const api = new ApiClient('k'); const read = vi.spyOn(api, 'nativeProfile').mockImplementation(() => Promise.resolve(initial)); const inspect = vi.spyOn(api, 'previewNativeProfile').mockResolvedValue(preview); const save = vi.spyOn(api, 'saveNativeProfile').mockResolvedValue(instances[0]);
  const props = { api, projectId: 'p', instance: instances[0], connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined) };
  return { ...render(<NativeProfileDialog {...props}/>), props, read, inspect, save };
}
// The Direct option is the default; the isolated sources, including copying, are chosen explicitly.
async function chooseCopy() { await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '其他配置来源' })); fireEvent.click(screen.getByRole('radio', { name: /复制本机配置/ })); }
// Stands in for the shell, which accepts the request once the dialog's own navigation lock is gone.
const navigations: string[] = []; const listener = (event: Event) => { navigations.push(String((event as CustomEvent).detail)); event.preventDefault(); };
afterEach(() => { window.removeEventListener('prismlab:navigate', listener); navigations.length = 0; });

describe('the default direct local source', () => {
  it('checks the default source automatically so confirmation needs no hidden preview click', async () => {
    const { inspect, save, props } = setup();
    await waitFor(() => expect(inspect).toHaveBeenCalledWith('p', instances[0].instance_id, { runtime: instances[0].runtime, source: { kind: 'direct_local' } }));
    const confirm = screen.getByRole('button', { name: '使用本机配置' });
    await waitFor(() => expect(confirm).toBeEnabled());
    expect(screen.queryByRole('button', { name: '预览来源与文件' })).not.toBeInTheDocument();
    expect(save).not.toHaveBeenCalled();
    fireEvent.click(confirm);
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(save.mock.calls[0][2]).toMatchObject({ expected_version: instances[0].version, selection: { source: { kind: 'direct_local' } }, consent: { copy_configuration: false, copy_file_credentials: false } });
  });
  it('preselects reading the native configuration in place and saves it without copy consent', async () => {
    const { inspect, save, props } = setup();
    inspect.mockResolvedValue({ ...preview, source_root: 'D:\\home\\.codex', private_native_root: '\\\\?\\D:\\private\\support', files: [], notes: ['此会话也在终端历史中；若已在终端打开，请先退出该会话再由 Lab 恢复。'], capabilities: { automatic: true, fine: false, summary_only: false, reason: '直接沿用本机配置当前只开放自动模式。' } });
    expect(await screen.findByText('沿用本机配置')).toBeVisible();
    expect(screen.getByRole('radio', { name: /沿用本机配置（推荐）/ })).toBeChecked(); expect(screen.getByText(/直接使用本机已有登录与模型，不修改原配置/)).toBeVisible();
    expect(screen.queryByLabelText('本机原生目录')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '其他配置来源' })).toHaveAttribute('aria-expanded', 'false');
    expect(inspect.mock.calls[0][2]).toEqual({ runtime: instances[0].runtime, source: { kind: 'direct_local' } });
    expect(screen.getByText('Lab 辅助位置')).not.toBeVisible(); fireEvent.click(screen.getByText('技术详情'));
    expect(screen.getByText('本机配置目录')).toBeVisible(); expect(screen.getAllByText('D:\\home\\.codex')).toHaveLength(2); expect(screen.getByText('Lab 辅助位置')).toBeVisible();
    // A verbatim Windows path is shown in its ordinary spelling.
    expect(screen.getByText('D:\\private\\support')).toBeVisible();
    expect(screen.getByText(/不复制、不改写本机配置/)).toBeVisible(); expect(screen.getByText(/若已在终端打开，请先退出该会话再由 Lab 恢复/)).toBeVisible();
    expect(screen.getByText(/精细模式：不可用；只汇总模式：不可用/)).toBeVisible(); expect(screen.queryByRole('checkbox', { name: /允许首次启动时复制/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '使用本机配置' })); await waitFor(() => expect(props.onSaved).toHaveBeenCalled());
    expect(save.mock.calls[0][2]).toMatchObject({ selection: { source: { kind: 'direct_local' } }, consent: { copy_configuration: false, copy_file_credentials: false } });
  });
  it('keeps an already confirmed isolated source instead of migrating it', async () => {
    setup({ ...state, configured: true, selection: { runtime: 'codex', source: { kind: 'environment_only' } } });
    await waitFor(() => expect(screen.getByRole('radio', { name: /仅用进程环境/ })).toBeChecked()); expect(screen.getByRole('radio', { name: /沿用本机配置（推荐）/ })).not.toBeChecked();
    expect(screen.getByText(/当前来源：仅用进程环境/)).toBeVisible();
  });
  it('names a confirmed direct source and opens the channel settings page from the dialog', async () => {
    window.addEventListener('prismlab:navigate', listener);
    const { props } = setup({ ...state, configured: true, selection: { runtime: 'codex', source: { kind: 'direct_local' } } });
    expect(await screen.findByText(/当前来源：沿用本机配置（推荐）/)).toBeVisible(); await waitFor(() => expect(screen.getByRole('button', { name: '管理渠道' })).toBeEnabled());
    // The dialog closes first: while it is open it holds the navigation lock itself.
    fireEvent.click(screen.getByRole('button', { name: '管理渠道' })); expect(props.onClose).toHaveBeenCalled(); expect(navigations).toEqual([]);
    await waitFor(() => expect(navigations).toEqual([CHANNEL_SETTINGS]));
  });
});

describe('native installation recovery in the source step', () => {
  const missing: NativeProfileState = { ...state, executable: { availability: 'missing', detail: '未找到 Agent，请按官方指引安装。' } };
  const found: NativeProfileState = { ...state, executable: { availability: 'available', detail: null } };
  function guide(api: ApiClient) {
    return vi.spyOn(api, 'agentCatalog').mockResolvedValue({ ...catalog(), agents: [agent({ id: 'codex', display_name: 'Codex CLI' })] });
  }
  it('rechecks a missing program within installation help and only previews after returning', async () => {
    const { props, read, inspect, save } = setup(missing); guide(props.api);
    expect(await screen.findByText('未检测到 Codex')).toBeVisible(); expect(inspect).not.toHaveBeenCalled();
    expect(screen.getByRole('button', { name: '使用本机配置' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '查看安装指引' }));
    await screen.findByRole('dialog', { name: 'Codex · 安装指引' }); await screen.findByLabelText('安装指引平台');
    await waitFor(() => expect(screen.getByRole('button', { name: '重新检测' })).toBeEnabled());
    let finish!: (value: NativeProfileState) => void; read.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    fireEvent.click(screen.getByRole('button', { name: '重新检测' }));
    expect(screen.getByText('正在检测…')).toBeVisible(); expect(screen.getByRole('button', { name: '重新检测' })).toBeDisabled();
    await act(async () => finish(found));
    expect(await screen.findByText('已检测到入口')).toBeVisible(); expect(inspect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '继续配置' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(inspect).toHaveBeenCalledOnce(); expect(save).not.toHaveBeenCalled();
    expect(screen.getByRole('radio', { name: /沿用本机配置（推荐）/ })).toHaveFocus();
  });
  it('preserves a copying draft through installation and still requires its file preview and consents', async () => {
    const { props, read, inspect, save } = setup(missing); guide(props.api);
    await screen.findByText('未检测到 Codex'); fireEvent.click(screen.getByRole('button', { name: '其他配置来源' }));
    fireEvent.click(screen.getByRole('radio', { name: /复制本机配置/ }));
    fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\retained-before-install' } });
    fireEvent.click(screen.getByRole('checkbox', { name: /预览中包含 MCP/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /预览中包含本机凭据/ }));
    expect(screen.getByRole('button', { name: '预览要复制的文件' })).toBeDisabled();
    read.mockResolvedValue(found); fireEvent.click(screen.getByRole('button', { name: '查看安装指引' }));
    fireEvent.click(await screen.findByRole('button', { name: '继续配置' }));
    expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\retained-before-install');
    expect(screen.getByRole('checkbox', { name: /预览中包含 MCP/ })).toBeChecked();
    expect(screen.getByRole('checkbox', { name: /预览中包含本机凭据/ })).toBeChecked();
    expect(inspect).not.toHaveBeenCalled(); expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); await screen.findByText('计划使用的文件');
    expect(screen.getByRole('checkbox', { name: /允许首次启动时复制上述配置/ })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: /额外允许复制/ })).not.toBeChecked(); expect(save).not.toHaveBeenCalled();
  });
  it.each([
    ['unsupported', '需要安装 Node.js', 'Agent 启动入口需要调整'],
    ['needs_check', '无法读取安装目录', '暂时无法确认 Agent 入口'],
  ] as const)('keeps %s distinct from an absent program and recovers with a read-only recheck', async (availability, detail, title) => {
    const { read, inspect, save } = setup({ ...state, executable: { availability, detail } });
    expect(await screen.findByText(title)).toBeVisible(); expect(screen.getByText(detail)).toBeVisible();
    expect(screen.queryByText('未检测到 Codex')).not.toBeInTheDocument(); expect(inspect).not.toHaveBeenCalled();
    read.mockResolvedValue(found); fireEvent.click(screen.getByRole('button', { name: '重新检测' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(screen.queryByText(title)).not.toBeInTheDocument(); expect(save).not.toHaveBeenCalled();
  });
  it('does not reuse old detection after a failed recheck or while disconnected', async () => {
    const { props, read, inspect, rerender } = setup(found); guide(props.api);
    inspect.mockRejectedValueOnce(new ApiError('unsupported_capability', '入口检查失败', 409));
    await screen.findByText(/配置来源检查失败/);
    read.mockRejectedValueOnce(new ApiError('busy', '重新检测暂不可用', 503));
    fireEvent.click(screen.getByRole('button', { name: '查看安装指引' }));
    await screen.findByLabelText('安装指引平台'); await screen.findByText('入口检测没有完成，请重新检测。');
    fireEvent.click(screen.getByText('详情')); expect(screen.getByText(/重新检测暂不可用/)).toBeVisible();
    expect(screen.queryByText('已检测到入口')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '继续配置' })).not.toBeInTheDocument();
    rerender(<NativeProfileDialog {...props} connected={false}/>);
    expect(screen.getByRole('button', { name: '重新检测' })).toBeDisabled();
    rerender(<NativeProfileDialog {...props}/>); read.mockResolvedValue(found);
    fireEvent.click(screen.getByRole('button', { name: '重新检测' }));
    fireEvent.click(await screen.findByRole('button', { name: '继续配置' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
  });
});

describe('independent native configuration consent', () => {
  it('returns keyboard focus to the original opener after a settings round trip', async () => {
    const opener = document.createElement('button'); document.body.append(opener); opener.focus();
    const settings = document.createElement('button'); document.body.append(settings);
    const { props, rerender, unmount } = setup();
    try {
      await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
      rerender(<NativeProfileDialog {...props} active={false}/>); settings.focus();
      rerender(<NativeProfileDialog {...props} active/>);
      await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
      unmount(); expect(opener).toHaveFocus();
    } finally { opener.remove(); settings.remove(); }
  });
  it('retains the copying draft across settings but rechecks metadata and requires a fresh preview and consent', async () => {
    const { props, rerender, read, inspect, save } = setup(); await chooseCopy();
    fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\chosen-native' } });
    fireEvent.click(screen.getByRole('checkbox', { name: /预览中包含本机凭据/ }));
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); await screen.findByText('计划使用的文件');
    fireEvent.click(screen.getByRole('checkbox', { name: /允许首次启动时复制上述配置/ }));
    fireEvent.click(screen.getByRole('checkbox', { name: /额外允许复制/ })); expect(screen.getByRole('button', { name: '确认复制授权' })).toBeEnabled();
    rerender(<NativeProfileDialog {...props} active={false}/>); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    const checks = inspect.mock.calls.length; const reads = read.mock.calls.length;
    rerender(<NativeProfileDialog {...props} active={false} connected={false}/>); await act(async () => undefined);
    expect(inspect).toHaveBeenCalledTimes(checks); expect(read).toHaveBeenCalledTimes(reads);
    let finish!: (value: NativeProfileState) => void; read.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    rerender(<NativeProfileDialog {...props} active/>);
    expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\chosen-native');
    expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled(); expect(screen.queryByText('计划使用的文件')).not.toBeInTheDocument();
    expect(inspect).toHaveBeenCalledTimes(checks);
    await act(async () => finish(state));
    expect(screen.getByRole('checkbox', { name: /预览中包含本机凭据/ })).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); await screen.findByText('计划使用的文件');
    expect(screen.getByRole('checkbox', { name: /允许首次启动时复制上述配置/ })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: /额外允许复制/ })).not.toBeChecked(); expect(save).not.toHaveBeenCalled();
  });
  it('does not preview a direct source on return until its new metadata read finishes', async () => {
    const { props, rerender, read, inspect, save } = setup(); await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    rerender(<NativeProfileDialog {...props} active={false}/>); const checks = inspect.mock.calls.length;
    let finish!: (value: NativeProfileState) => void; read.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    rerender(<NativeProfileDialog {...props} active instance={{ ...props.instance, version: '99' }}/>);
    expect(screen.getByRole('button', { name: '使用本机配置' })).toBeDisabled(); expect(inspect).toHaveBeenCalledTimes(checks);
    await act(async () => finish(state)); await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(inspect).toHaveBeenCalledTimes(checks + 1); fireEvent.click(screen.getByRole('button', { name: '使用本机配置' }));
    await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].expected_version).toBe(props.instance.version);
  });
  it('requires a preview and explicit configuration consent before saving any copy plan', async () => {
    const { inspect, save, props } = setup(); await chooseCopy(); await waitFor(() => expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\native'));
    expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled(); expect(screen.getByRole('checkbox', { name: /预览中包含本机凭据/ })).not.toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); expect(await screen.findByText('计划使用的文件')).toBeVisible();
    expect(inspect.mock.calls.at(-1)![2]).toMatchObject({ source: { copy_file_credentials: false, include_tools: false } }); expect(save).not.toHaveBeenCalled();
    const consent = screen.getByRole('checkbox', { name: /允许首次启动时复制上述配置/ }); expect(consent).not.toBeChecked(); fireEvent.click(consent); fireEvent.click(screen.getByRole('button', { name: '确认复制授权' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled()); expect(save.mock.calls[0][2].consent).toEqual({ copy_configuration: true, copy_file_credentials: false });
  });
  it('separates file-credential consent and invalidates the preview when the selected source changes', async () => {
    const { inspect, save } = setup(); await chooseCopy(); await waitFor(() => expect(screen.getByLabelText('本机原生目录')).toBeEnabled());
    fireEvent.click(screen.getByRole('checkbox', { name: /预览中包含本机凭据/ })); fireEvent.click(screen.getByRole('checkbox', { name: /预览中包含 MCP/ })); fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' }));
    expect(await screen.findByText('计划使用的文件')).toBeVisible(); expect(inspect.mock.calls.at(-1)![2]).toMatchObject({ source: { copy_file_credentials: true, include_tools: true } });
    fireEvent.click(screen.getByRole('checkbox', { name: /允许首次启动时复制上述配置/ })); expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled();
    const credentials = screen.getByRole('checkbox', { name: /额外允许复制上述本机文件凭据/ }); expect(credentials).not.toBeChecked(); fireEvent.click(credentials);
    expect(screen.getByRole('button', { name: '确认复制授权' })).toBeEnabled(); fireEvent.change(screen.getByLabelText(/^全局配置文件/), { target: { value: 'D:\\native-global.json' } }); expect(screen.queryByText('计划使用的文件')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); await screen.findByText('计划使用的文件'); expect(screen.getByRole('checkbox', { name: /额外允许复制/ })).not.toBeChecked();
    fireEvent.click(screen.getByRole('checkbox', { name: /允许首次启动时复制/ })); fireEvent.click(screen.getByRole('checkbox', { name: /额外允许复制/ })); fireEvent.click(screen.getByRole('button', { name: '确认复制授权' }));
    await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].consent).toEqual({ copy_configuration: true, copy_file_credentials: true });
  });
  it.each(['独立环境登录', '仅用进程环境'])('does not attach copy consent to %s', async label => {
    const { inspect, save } = setup(); await chooseCopy(); await waitFor(() => expect(screen.getByLabelText('本机原生目录')).toBeEnabled());
    inspect.mockResolvedValue({ ...preview, source_root: '', files: [] }); fireEvent.click(screen.getByRole('radio', { name: new RegExp(label) }));
    expect(await screen.findByText('使用独立环境')).toBeVisible(); fireEvent.click(screen.getByText('技术详情'));
    expect(screen.getByText('此来源没有需要复制的本机文件。')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '使用此配置' })); await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls[0][2].consent).toEqual({ copy_configuration: false, copy_file_credentials: false });
  });
  it('preserves paths when metadata preview fails and allows a corrected retry', async () => {
    const { inspect, props } = setup(); await chooseCopy(); await waitFor(() => expect(screen.getByLabelText('本机原生目录')).toBeEnabled());
    inspect.mockRejectedValueOnce(new ApiError('invalid_request', '来源目录不存在', 400)); fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\missing' } }); fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('来源目录不存在'); expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\missing');
    fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\native' } }); fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); expect(await screen.findByText('计划使用的文件')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(props.onClose).toHaveBeenCalled();
  });
  it('keeps the source selection when an existing native session locks profile changes', async () => {
    const { save, props } = setup(); const select = vi.spyOn(props.api, 'selectCoordinator'); await chooseCopy(); await waitFor(() => expect(screen.getByLabelText('本机原生目录')).toBeEnabled());
    save.mockRejectedValueOnce(new ApiError('invalid_transition', '原生会话仍在使用配置', 409)); fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); fireEvent.click(await screen.findByRole('checkbox', { name: /允许首次启动时复制上述配置/ })); fireEvent.click(screen.getByRole('button', { name: '确认复制授权' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('原生会话仍在使用配置'); expect(screen.getByText(/若原生会话仍在使用此配置，请先关闭它再修改来源/)).toBeVisible(); expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\native'); expect(screen.getByRole('checkbox', { name: /允许首次启动时复制上述配置/ })).toBeChecked(); expect(select).not.toHaveBeenCalled();
  });
});

describe('source inspection and save recovery', () => {
  it('does not replace an unread saved source with the default when the initial read fails', async () => {
    const { read, inspect, save } = setup(Promise.reject(new ApiError('network_error', '当前来源读取失败')));
    expect(await screen.findByRole('alert')).toHaveTextContent('当前来源读取失败');
    expect(screen.getByRole('button', { name: '使用本机配置' })).toBeDisabled();
    expect(screen.getByRole('radio', { name: /沿用本机配置（推荐）/ })).toBeDisabled();
    expect(inspect).not.toHaveBeenCalled(); expect(save).not.toHaveBeenCalled();
    read.mockResolvedValue({ ...state, configured: true, selection: { runtime: 'codex', source: { kind: 'private_login' } } });
    fireEvent.click(screen.getByRole('button', { name: '重新读取配置来源' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用此配置' })).toBeEnabled());
    expect(screen.getByRole('radio', { name: /独立环境登录/ })).toBeChecked();
    expect(inspect.mock.calls[0][2]).toMatchObject({ source: { kind: 'private_login' } });
  });
  it('retries a failed automatic check in place without changing the source or saving', async () => {
    const { inspect, save } = setup(); inspect.mockRejectedValueOnce(new ApiError('invalid_request', '未找到配置目录', 400));
    expect(await screen.findByRole('alert')).toHaveTextContent('未找到配置目录');
    expect(screen.getByRole('button', { name: '使用本机配置' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重新检查' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(inspect).toHaveBeenCalledTimes(2); expect(inspect.mock.calls[1]).toEqual(inspect.mock.calls[0]); expect(save).not.toHaveBeenCalled();
  });
  it('ignores a late automatic preview after choosing another source', async () => {
    const { inspect, save } = setup(); let finish: (value: NativeProfilePreview) => void = () => undefined;
    inspect.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    await waitFor(() => expect(inspect).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByRole('button', { name: '其他配置来源' }));
    fireEvent.click(screen.getByRole('radio', { name: /仅用进程环境/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用此配置' })).toBeEnabled());
    await act(async () => { finish({ ...preview, source_root: 'D:\\stale-source' }); });
    expect(screen.queryByText('D:\\stale-source')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '使用此配置' }));
    await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2].selection.source.kind).toBe('environment_only');
  });
  it('invalidates an in-flight copy preview when a path is edited', async () => {
    const { inspect, save } = setup(); await chooseCopy();
    let finish: (value: NativeProfilePreview) => void = () => undefined;
    inspect.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' }));
    fireEvent.change(screen.getByLabelText('本机原生目录'), { target: { value: 'D:\\new-source' } });
    await act(async () => { finish(preview); });
    expect(screen.queryByText('计划使用的文件')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); await screen.findByText('计划使用的文件');
    expect(inspect.mock.calls.at(-1)![2]).toMatchObject({ source: { source_root: 'D:\\new-source' } });
    expect(screen.getByRole('checkbox', { name: /允许首次启动时复制/ })).not.toBeChecked(); expect(save).not.toHaveBeenCalled();
  });
  it.each(['disconnect', 'authentication'])('releases an interrupted copy check after %s without losing its inputs', async interruption => {
    const { inspect, props, rerender } = setup(); await chooseCopy();
    let finish: (value: NativeProfilePreview) => void = () => undefined;
    inspect.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' }));
    expect(screen.getByRole('button', { name: '预览要复制的文件' })).toBeDisabled();
    let currentApi = props.api;
    if (interruption === 'disconnect') {
      rerender(<NativeProfileDialog {...props} connected={false}/>);
      rerender(<NativeProfileDialog {...props}/>);
    } else {
      currentApi = new ApiClient('fresh-copy'); vi.spyOn(currentApi, 'nativeProfile').mockResolvedValue(state);
      vi.spyOn(currentApi, 'previewNativeProfile').mockResolvedValue(preview);
      rerender(<NativeProfileDialog {...props} api={currentApi}/>);
    }
    await waitFor(() => expect(screen.getByRole('button', { name: '预览要复制的文件' })).toBeEnabled());
    await act(async () => { finish(preview); });
    expect(screen.getByLabelText('本机原生目录')).toHaveValue('D:\\native');
    expect(screen.queryByText('计划使用的文件')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '确认复制授权' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '预览要复制的文件' })); await screen.findByText('计划使用的文件');
    expect(screen.getByRole('checkbox', { name: /允许首次启动时复制/ })).not.toBeChecked();
    expect(currentApi.previewNativeProfile).toHaveBeenLastCalledWith('p', instances[0].instance_id, expect.objectContaining({ source: expect.objectContaining({ kind: 'copy_local', source_root: 'D:\\native' }) }));
  });
  it.each(['1', '2'])('keeps the opening revision across polling and rechecks after reviewing revision %s', async version => {
    const { props, save, read, rerender } = setup();
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    const latest = { ...instances[0], version }; rerender(<NativeProfileDialog {...props} instance={latest}/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    save.mockRejectedValueOnce(new ApiError('version_conflict', '实例已更新', 409)); fireEvent.click(screen.getByRole('button', { name: '使用本机配置' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('实例已更新'); expect(save.mock.calls[0][2].expected_version).toBe(instances[0].version);
    vi.spyOn(props.api, 'instances').mockResolvedValue({ items: [latest] });
    read.mockResolvedValue({ ...state, configured: true, selection: { runtime: 'codex', source: { kind: 'environment_only' } } });
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    expect(screen.getByText(/当前来源：仅用进程环境/)).toBeVisible(); expect(screen.getByRole('radio', { name: /沿用本机配置（推荐）/ })).toBeChecked();
    fireEvent.click(screen.getByRole('button', { name: '使用本机配置' })); await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
    expect(save.mock.calls[1][2].expected_version).toBe(version);
  });
  it('freezes an uncertain save and retries the identical request after authentication is renewed', async () => {
    const { props, save, rerender } = setup(); save.mockRejectedValueOnce(new ApiError('network_error', '保存结果未知'));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '使用本机配置' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('保存结果未知');
    expect(screen.getByRole('button', { name: '返回' })).toBeDisabled(); expect(screen.getByRole('radio', { name: /沿用本机配置（推荐）/ })).toBeDisabled();
    const fresh = new ApiClient('fresh'); vi.spyOn(fresh, 'nativeProfile').mockResolvedValue(state); vi.spyOn(fresh, 'previewNativeProfile').mockResolvedValue(preview);
    const retry = vi.spyOn(fresh, 'saveNativeProfile').mockResolvedValue({ ...instances[0], version: '2' });
    rerender(<NativeProfileDialog {...props} api={fresh}/>); fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled()); expect(retry.mock.calls[0]).toEqual(save.mock.calls[0]);
  });
  it('blocks saving while disconnected and checks again on reconnect', async () => {
    const { props, inspect, save, rerender } = setup();
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled());
    rerender(<NativeProfileDialog {...props} connected={false}/>);
    expect(screen.getByRole('button', { name: '使用本机配置' })).toBeDisabled(); expect(screen.getByText('连接恢复后可确认')).toBeVisible();
    rerender(<NativeProfileDialog {...props}/>); await waitFor(() => expect(inspect).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled()); expect(save).not.toHaveBeenCalled();
  });
});
