import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { agent, catalog } from '../test/agentConfigFixtures';
import { json } from '../test/fixtures';
import AgentInstallDialog from './AgentInstallDialog';

function props(api = new ApiClient('key')) { return { api, runtime: 'claude', name: 'Claude Code', connected: true, found: false, reason: '未找到 Agent 入口。', onRecheck: vi.fn(), onClose: vi.fn() }; }

describe('installation guidance within Agent setup', () => {
  it('identifies community bridge instructions separately from vendor instructions', async () => {
    const state = props(); const original = agent().install_guides[0];
    vi.spyOn(state.api, 'agentCatalog').mockResolvedValue({ ...catalog(), agents: [agent({ install_guides: [{ ...original, source_kind: 'community', method: 'Amp 与开源 ACP 桥', command: null, status: 'unverified', source_url: 'https://github.com/tao12345666333/amp-acp#installation', prerequisites: ['先安装并登录 Amp CLI，再安装 amp-acp。'] }] })] });
    render(<AgentInstallDialog {...state}/>); fireEvent.change(await screen.findByLabelText('安装指引平台'), { target: { value: 'windows' } });
    expect(screen.getByRole('link', { name: '开源桥接项目说明' })).toHaveAttribute('href', 'https://github.com/tao12345666333/amp-acp#installation');
    expect(screen.queryByRole('link', { name: '官方安装说明' })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '复制命令' })).not.toBeInTheDocument();
    expect(screen.getByText('先安装并登录 Amp CLI，再安装 amp-acp。')).toBeVisible();
  });
  it('keeps requirements and command actions visible while uncertainty and verification facts expand on demand', async () => {
    const user = userEvent.setup(); const state = props(); const original = agent().install_guides[0];
    const guide = { ...original, method: 'npm 全局包（PowerShell）', command: 'npm.cmd install -g synthetic-agent', executes_remote_script: false, administrator: 'unknown' as const, prerequisites: ['Node.js、npm（官方未写最低版本）', 'Windows 11；PowerShell 6+', 'CLI 其它前置条件官方未写明'] };
    vi.spyOn(state.api, 'agentCatalog').mockResolvedValue({ ...catalog(), agents: [agent({ install_guides: [guide] })] }); render(<AgentInstallDialog {...state}/>);
    fireEvent.change(await screen.findByLabelText('安装指引平台'), { target: { value: 'windows' } });
    expect(screen.getByText('Node.js、npm')).toBeVisible(); expect(screen.getByText('Windows 11')).toBeVisible(); expect(screen.getByText('PowerShell 6+')).toBeVisible();
    expect(screen.getByLabelText('PowerShell 安装命令')).toHaveTextContent(guide.command); expect(screen.getByRole('button', { name: '复制命令' })).toBeVisible();
    expect(screen.queryByText('PowerShell', { exact: true })).not.toBeInTheDocument(); expect(screen.queryByText(/仅在 PowerShell 中运行/)).not.toBeInTheDocument();
    expect(screen.getByText('是否需要管理员权限未知')).not.toBeVisible(); expect(screen.getByText('Node.js、npm（官方未写最低版本）')).not.toBeVisible(); expect(screen.getByText(`已核实 · ${guide.checked_at}`)).not.toBeVisible();
    const source = screen.getByText('来源详情'); source.focus(); expect(source).toHaveFocus(); await user.click(source);
    expect(screen.getByText('是否需要管理员权限未知')).toBeVisible(); expect(screen.getByText('CLI 其它前置条件官方未写明')).toBeVisible(); expect(screen.getByText(`已核实 · ${guide.checked_at}`)).toBeVisible();
    expect(screen.getByRole('link', { name: '官方安装说明' })).toHaveAttribute('href', original.source_url);
  });
  it('reuses platform, dependency and official source guidance and copies only the chosen command', async () => {
    const user = userEvent.setup(); const transport = vi.fn<typeof fetch>().mockResolvedValue(json(catalog()));
    const state = props(new ApiClient('key', transport)); render(<AgentInstallDialog {...state}/>);
    fireEvent.change(await screen.findByLabelText('安装指引平台'), { target: { value: 'windows' } });
    expect(screen.getByText('Windows 10 1809+')).toBeVisible(); expect(screen.getAllByRole('link', { name: '官方安装说明' })[0]).toHaveAttribute('href', 'https://code.claude.com/docs/en/setup');
    await user.click(screen.getAllByRole('button', { name: '复制命令' })[0]);
    expect(await navigator.clipboard.readText()).toBe(agent().install_guides[0].command); expect(screen.getByText('已复制')).toBeVisible();
    expect(transport.mock.calls.map(([path, init]) => [path, init?.method])).toEqual([['/api/v1/agent-config/catalog', 'GET']]);
    fireEvent.change(screen.getByLabelText('安装指引平台'), { target: { value: 'macos' } });
    expect(screen.queryByRole('button', { name: '复制命令' })).not.toBeInTheDocument(); expect(screen.getByText(/此方式尚未核实，不提供命令/)).toBeVisible();
    await user.click(screen.getByRole('button', { name: '返回配置' })); expect(state.onClose).toHaveBeenCalledOnce(); expect(state.onRecheck).not.toHaveBeenCalled();
  });
  it('recovers a failed metadata read without turning it into an empty guide', async () => {
    const state = props(); const read = vi.spyOn(state.api, 'agentCatalog').mockRejectedValueOnce(new ApiError('unavailable', '指引读取失败', 503)).mockResolvedValue(catalog());
    render(<AgentInstallDialog {...state}/>); expect(await screen.findByRole('alert')).toHaveTextContent('指引读取失败');
    expect(screen.queryByText(/没有 .* 的安装指引/)).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button', { name: '重新读取指引' }));
    await screen.findByLabelText('安装指引平台'); expect(read).toHaveBeenCalledTimes(2); expect(screen.queryByText('指引读取失败')).not.toBeInTheDocument();
  });
  it('keeps absent catalog metadata and a platform without guides explicit', async () => {
    const state = props(); const read = vi.spyOn(state.api, 'agentCatalog').mockResolvedValueOnce({ ...catalog(), agents: [] }).mockResolvedValueOnce({ ...catalog(), agents: [agent({ install_guides: [] })] });
    render(<AgentInstallDialog {...state}/>); expect(await screen.findByRole('alert')).toHaveTextContent('目录中没有此 Agent 的安装指引');
    fireEvent.click(screen.getByRole('button', { name: '重新读取指引' })); await screen.findByLabelText('安装指引平台');
    expect(screen.getByText('目录中没有此平台经核实的安装方式。')).toBeVisible(); expect(screen.queryByRole('button', { name: '复制命令' })).not.toBeInTheDocument(); expect(read).toHaveBeenCalledTimes(2);
  });
  it('distinguishes a detected entry, blocked integration, failed recheck and disconnection', async () => {
    const state = props(); vi.spyOn(state.api, 'agentCatalog').mockResolvedValue({ ...catalog(), agents: [agent({ integration_status: 'not_integrated' })] });
    const view = render(<AgentInstallDialog {...state} found blocked reason="尚未接入此 Agent。"/>); await screen.findByText('尚未接入协作');
    expect(screen.getByText('已检测到入口')).toBeVisible(); expect(screen.queryByRole('button', { name: '继续配置' })).not.toBeInTheDocument();
    view.rerender(<AgentInstallDialog {...state} found detectionError="重新检测失败"/>); expect(screen.getByRole('alert')).toHaveTextContent('重新检测失败'); expect(screen.queryByText('已检测到入口')).not.toBeInTheDocument();
    view.rerender(<AgentInstallDialog {...state} connected={false}/>); expect(screen.getByRole('button', { name: '重新检测' })).toBeDisabled();
    expect(screen.getByText(/本地服务未连接/)).toBeVisible(); fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' }); expect(state.onClose).toHaveBeenCalledOnce();
    view.rerender(<AgentInstallDialog {...state} found/>); await waitFor(() => expect(screen.getByRole('button', { name: '继续配置' })).toBeEnabled());
  });
});
