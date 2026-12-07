import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { catalogLaunchView, instances, runtimeCatalog, runtimeOption } from '../test/chatFixtures';
import CatalogLaunchDialog from './CatalogLaunchDialog';
import InstanceSourceDialog, { sourceActionLabel } from './InstanceSourceDialog';
import type { AgentInstance, CatalogLaunchView } from './types';
import { agent } from '../test/agentConfigFixtures';

const opencode = runtimeCatalog.items.find(item => item.runtime === 'opencode')!;
const lead: AgentInstance = { ...instances[0], instance_id: 'lead', label: '方法主控', runtime: 'opencode', runtime_label: 'OpenCode', version: '3' };
async function openDetails() { fireEvent.click(await screen.findByText('技术详情')); }

function setup(view: CatalogLaunchView, instance = lead) {
  const api = new ApiClient('key');
  const read = vi.spyOn(api, 'instanceLaunch').mockResolvedValue(view);
  const save = vi.spyOn(api, 'saveInstanceLaunch').mockImplementation(async (_project, _id, body) => ({ ...instance, version: String(Number(body.expected_version) + 1), availability: 'available' }));
  const props = { api, projectId: 'project', instance, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined) };
  return { ...render(<CatalogLaunchDialog {...props}/>), props, read, save };
}

describe('catalog Agent executable confirmation', () => {
  it('shows missing executable status even when the adapter has verified launch support', async () => {
    const view = catalogLaunchView(lead, opencode, false); view.launch = { ...view.launch, verified: true }; view.executables = [];
    setup(view); expect(await screen.findByText('未找到启动程序')).toBeVisible(); expect(screen.queryByText('已就绪')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '确认启动程序' })).toBeDisabled();
  });
  it('shows the Amp bridge, mode and startup checks without presenting a DSH patch', async () => {
    const option = runtimeOption({ runtime: 'amp', display_name: 'Amp', model_selection: 'session_config', exact_resume: false });
    const view = catalogLaunchView({ ...lead, runtime: 'amp', model: 'high' }, option, false);
    view.command = ['{exe}']; view.auto_bypass = { args: [], args_at: null, env: [], adapter: 'amp_session' };
    view.resume = 'none'; view.model_selection = 'session_config'; setup(view);
    expect(await screen.findByText('实例运行档位')).toBeVisible();
    await openDetails();
    expect(screen.getByText('启动时在原生会话中确认此运行档位后再处理消息。')).toBeVisible();
    expect(screen.getByText(/只新建原生会话，不续用最近线程/)).toBeVisible();
    expect(screen.queryByText(/私有 --patch/)).not.toBeInTheDocument();
    expect(screen.getByText(/不能精确恢复；中断或重启需你确认新建会话/)).toBeVisible();
  });
  it('lets keyboard users inspect the full launch scope without hiding the primary confirmation', async () => {
    const user = userEvent.setup(); const view = catalogLaunchView({ ...lead, model: 'chosen-model' }, { ...opencode, model_arguments: true }, false);
    view.auto_bypass = { args: [], args_at: null, env: [{ name: 'TEST_LAUNCH_OPTION', value: 'literal-value' }] };
    setup(view); const summary = await screen.findByText('技术详情'); expect(screen.getByText('chosen-model', { selector: 'dd' })).toBeVisible();
    expect(screen.getByText('TEST_LAUNCH_OPTION=literal-value')).not.toBeVisible(); summary.focus(); expect(summary).toHaveFocus(); await user.click(summary);
    expect(screen.getByText('TEST_LAUNCH_OPTION=literal-value')).toBeVisible(); await user.tab(); expect(screen.getByRole('button', { name: '返回' })).toHaveFocus();
    await user.tab(); expect(screen.getByRole('button', { name: '确认启动程序' })).toHaveFocus();
  });
  it('opens installation help from a missing entry, then rechecks and returns to executable confirmation', async () => {
    const missing = catalogLaunchView(lead, opencode, false); missing.executables = []; missing.detection = { code: 'catalog_executable_missing', reason: '未找到可执行文件。' };
    const { props, read, save } = setup(missing);
    vi.spyOn(props.api, 'agentCatalog').mockResolvedValue({ schema_version: 1, diagnostics: [], agents: [agent({ id: 'opencode', display_name: 'OpenCode', config_writer: 'none', install_guides: [], integration_status: 'experimental' })] });
    fireEvent.click(await screen.findByRole('button', { name: '查看安装指引' })); const guide = screen.getByRole('dialog', { name: 'OpenCode · 安装指引' });
    await within(guide).findByText('实验性 · 未实测'); expect(save).not.toHaveBeenCalled();
    read.mockResolvedValue(catalogLaunchView(lead, opencode, false)); fireEvent.click(within(guide).getByRole('button', { name: '重新检测' }));
    fireEvent.click(await within(guide).findByRole('button', { name: '继续配置' })); await waitFor(() => expect(screen.getByRole('radio')).toHaveFocus());
    expect(screen.getByRole('radio')).toBeChecked(); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '确认启动程序' })); await waitFor(() => expect(save).toHaveBeenCalledOnce());
  });
  it('confirms one discovered entry with the recipe it will start, without starting anything', async () => {
    const view = catalogLaunchView(lead, opencode, false);
    view.executables.push({ executable: 'C:\\Users\\me\\AppData\\Roaming\\npm\\node_modules\\opencode\\bin\\cli.js', node_executable: 'C:\\Program Files\\nodejs\\node.exe', discovered_path: 'C:\\Users\\me\\AppData\\Roaming\\npm\\opencode.cmd', package_version: '1.20.0', authorized: false });
    const { save, props } = setup(view);
    expect(await screen.findByRole('dialog', { name: '方法主控 · 启动确认' })).toBeVisible();
    expect(await screen.findByText('实验性')).toBeVisible(); expect(screen.getByText(opencode.launch.reason)).not.toBeVisible();
    expect(screen.getByText('自动模式：授权范围内自主执行，可随时暂停或停止。')).toBeVisible();
    expect(screen.getByText('C:\\Agents\\opencode.exe acp')).not.toBeVisible(); await openDetails(); expect(screen.getByText(opencode.launch.reason)).toBeVisible();
    const entries = screen.getAllByRole('radio'); expect(entries).toHaveLength(2); expect(entries[0]).toBeChecked();
    expect(screen.getByText('C:\\Agents\\opencode.exe acp')).toBeVisible(); expect(screen.getByText('通过 ACP 会话注入 prismlab 桥')).toBeVisible();
    expect(screen.getByText('session/load 精确恢复已登记会话')).toBeVisible(); expect(screen.getByText('仅自动模式')).toBeVisible();
    expect(screen.getByText(/不经 shell 启动，也不运行 \.cmd\/\.ps1 垫片/)).toBeVisible();
    // The npm entry runs through Node; its shim is only where it was found.
    fireEvent.click(entries[1]); const npm = entries[1].closest('label')!;
    expect(within(npm).getByText('C:\\Users\\me\\AppData\\Roaming\\npm\\node_modules\\opencode\\bin\\cli.js')).toBeVisible();
    expect(within(npm).getByText('v1.20.0')).toBeVisible();
    expect(screen.getByText('Node：C:\\Program Files\\nodejs\\node.exe · 解析自：C:\\Users\\me\\AppData\\Roaming\\npm\\opencode.cmd')).toBeVisible();
    expect(screen.getByText('"C:\\Program Files\\nodejs\\node.exe" C:\\Users\\me\\AppData\\Roaming\\npm\\node_modules\\opencode\\bin\\cli.js acp')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledWith(expect.objectContaining({ availability: 'available', version: '4' })));
    expect(save.mock.calls[0][2]).toMatchObject({ expected_version: '3', executable: view.executables[1].executable }); expect(save.mock.calls[0][2].command_id).toMatch(/^command/);
  });
  it('shows an existing confirmation as current and re-reads discovery on request', async () => {
    const { read } = setup(catalogLaunchView(lead, opencode, true));
    expect(await screen.findByRole('button', { name: '已确认启动程序' })).toBeDisabled(); expect(screen.getByText(/· 已确认/)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新检测' })); await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
    expect(screen.getByRole('radio')).toBeChecked();
  });
  it('asks again when the recorded confirmation no longer matches, and refuses a model the recipe cannot pass', async () => {
    const stale = catalogLaunchView({ ...lead, model: 'big-model' }, opencode, true); stale.authorization!.current = false;
    setup(stale);
    expect(await screen.findByText(/原确认记录已失效，需要重新确认后启动/)).toBeVisible();
    expect(screen.getByText(/当前接入尚不能下发实例模型/)).toBeVisible(); await openDetails(); expect(screen.getByText('C:\\Agents\\opencode.exe acp')).toBeVisible();
    // A stale confirmation can be renewed for the same entry.
    expect(screen.getByRole('button', { name: '确认启动程序' })).toBeEnabled();
  });
  it('passes a chosen model through the recipe and explains an executor-only, non-resumable entry', async () => {
    const option = runtimeOption({ runtime: 'tools-less', display_name: 'Tools-less ACP', custom: true, roles: ['executor'], exact_resume: false, model_arguments: true });
    const view = catalogLaunchView({ ...lead, runtime: 'tools-less', model: 'small' }, option, false);
    setup(view, { ...lead, runtime: 'tools-less', model: 'small' });
    await openDetails();
    expect(await screen.findByText('C:\\Agents\\tools-less.exe acp --model small')).toBeVisible(); expect(screen.getByText('自定义条目')).toBeVisible();
    expect(screen.getByText('不注入（只能担任执行者）')).toBeVisible(); expect(screen.getByText('不能精确恢复；中断或重启需你确认新建会话')).toBeVisible();
    expect(screen.getByRole('button', { name: '确认启动程序' })).toBeEnabled();
  });
  it('shows an advertised session model as a pending startup choice without inventing command-line arguments', async () => {
    const view = { ...catalogLaunchView({ ...lead, model: 'provider/research-model' }, opencode, false), model_selection: 'session_config' as const };
    setup(view); expect(await screen.findByText('provider/research-model', { selector: 'dd' })).toBeVisible();
    expect(screen.getByText('C:\\Agents\\opencode.exe acp')).not.toBeVisible(); await openDetails();
    expect(screen.getByText('启动时在原生会话中确认此模型后再处理消息。')).toBeVisible();
    expect(screen.getByText('C:\\Agents\\opencode.exe acp')).toBeVisible();
    expect(screen.queryByText(/当前接入尚不能下发实例模型/)).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '确认启动程序' })).toBeEnabled();
  });
  it('previews a Pi launch with the Lab session UUID, the private extension and the chosen model', async () => {
    const pi = runtimeCatalog.items.find(item => item.runtime === 'pi')!;
    const instance: AgentInstance = { ...lead, runtime: 'pi', runtime_label: 'Pi', model: 'provider/model-1' };
    const view = catalogLaunchView(instance, pi, false);
    view.notes.push('每次启动前检查 Pi 会读取的用户级 mcp.json（PI_CODING_AGENT_DIR 或 ~/.pi/agent）与项目 .pi/mcp.json。');
    const { save, props } = setup(view, instance);
    await openDetails();
    expect(await screen.findByText('C:\\Agents\\pi.exe --mode rpc --session-id <原生会话 UUID> -e <Lab 私有扩展> --model provider/model-1')).toBeVisible();
    expect(screen.getByText('每次启动新建私有 Pi 扩展注册 prismlab 桥，关闭后删除')).toBeVisible();
    expect(screen.getByText('同一 --session-id 精确恢复，并核对登记的会话记录')).toBeVisible(); expect(screen.getByText('仅自动模式')).toBeVisible();
    expect(screen.getByText(/Pi RPC 没有普通的执行前审批入口/)).toBeVisible(); expect(screen.getByText(/项目 \.pi\/mcp\.json/)).toBeVisible();
    expect(screen.queryByText(/当前接入尚不能下发实例模型/)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalled()); expect(save.mock.calls[0][2]).toMatchObject({ executable: 'C:\\Agents\\pi.exe' });
  });
  it('keeps the DSH private permission patch and no-replay recovery inside launch details', async () => {
    const instance: AgentInstance = { ...lead, runtime: 'dsh', runtime_label: 'DeepSeek Harness', model: 'research-model' };
    const dsh = runtimeOption({ runtime: 'dsh', display_name: 'DeepSeek Harness', model_selection: 'session_config' });
    const view = catalogLaunchView(instance, dsh, false);
    view.command = ['{exe}', '--profile', 'acp']; view.resume = 'acp_resume'; view.model_selection = 'session_config';
    view.auto_bypass = { args: [], args_at: null, env: [], adapter: 'dsh_permission' };
    const note = '本次启动使用 Lab 私有权限配置，不修改原生全局配置。'; view.notes.push(note);
    const { save, props } = setup(view, instance);
    const preview = await screen.findByText('C:\\Agents\\dsh.exe --profile acp --patch <Lab 私有配置>');
    expect(preview).not.toBeVisible(); expect(screen.getByText(note)).not.toBeVisible();
    expect(screen.getByText('恢复同一登记会话，不回放历史消息')).not.toBeVisible();
    expect(screen.getByText('research-model', { selector: 'dd' })).toBeVisible();
    expect(screen.getByText('自动模式：授权范围内自主执行，可随时暂停或停止。')).toBeVisible();
    await openDetails(); expect(preview).toBeVisible(); expect(screen.getByText(note)).toBeVisible();
    expect(screen.getByText('启动时在原生会话中确认此模型后再处理消息。')).toBeVisible();
    expect(screen.getByText('恢复同一登记会话，不回放历史消息')).toBeVisible(); expect(save).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '确认启动程序' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce());
    expect(save.mock.calls[0][2]).toMatchObject({ expected_version: '3', executable: 'C:\\Agents\\dsh.exe' });
  });
  it.each([undefined, null])('does not invent a private patch when the permission adapter is %s', async (adapter) => {
    const view = catalogLaunchView(lead, opencode, false); view.auto_bypass = { args: [], args_at: null, env: [], adapter };
    setup(view); await openDetails();
    expect(screen.getByText('C:\\Agents\\opencode.exe acp')).toBeVisible();
    expect(screen.queryByText(/--patch/)).not.toBeInTheDocument();
    expect(screen.getByText('session/load 精确恢复已登记会话')).toBeVisible();
  });
  it('names strategies it has no label for without claiming another one', async () => {
    const view = catalogLaunchView(lead, opencode, false); view.resume = 'future_strategy'; view.lab_tools = 'future_tools';
    setup(view);
    await openDetails();
    expect(await screen.findByText('精确恢复已登记会话')).toBeVisible(); expect(screen.getByText('future_tools')).toBeVisible();
  });
  it('explains a blocked or undiscovered Agent and offers nothing to confirm', async () => {
    const step = runtimeCatalog.items.find(item => item.runtime === 'stepcode')!;
    const { unmount } = setup(catalogLaunchView({ ...lead, runtime: 'stepcode' }, step, false));
    expect(await screen.findByText(/Step Code 目前只有 CLI 帮助/)).toBeVisible(); expect(screen.getByText('不可启动')).toBeVisible();
    expect(screen.queryByRole('radio')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '确认启动程序' })).toBeDisabled(); unmount();
    const missing = runtimeCatalog.items.find(item => item.runtime === 'tools-less')!;
    setup(catalogLaunchView({ ...lead, runtime: 'tools-less' }, missing, false));
    expect(await screen.findByText('未找到可启动的程序')).toBeVisible(); expect(screen.getByText(/未在 PATH 与目录声明的位置找到/)).toBeVisible();
    await openDetails();
    expect(screen.getByText('可执行文件 acp')).toBeVisible(); expect(screen.getByRole('button', { name: '确认启动程序' })).toBeDisabled();
  });
  it('places Automatic-mode bypass arguments where the recipe records them and lists the catalog variables', async () => {
    // Grok-style: the flag belongs to `agent`, before `stdio` (args_at counts the program).
    const grok = catalogLaunchView(lead, opencode, false);
    grok.command = ['{exe}', '--no-auto-update', 'agent', '--no-leader', 'stdio'];
    grok.auto_bypass = { args: ['--always-approve'], args_at: 4, env: [] };
    grok.automatic_approval = { state: 'native_bypass', label: '自动模式 · 原生免审批' };
    const { unmount } = setup(grok);
    await openDetails();
    expect(await screen.findByText('C:\\Agents\\opencode.exe --no-auto-update agent --no-leader --always-approve stdio')).toBeVisible();
    expect(screen.getByText('仅自动模式 · 原生免审批')).toBeVisible(); expect(screen.queryByText(/应用以下环境变量/)).not.toBeInTheDocument(); unmount();
    // Default position: after the whole command and before the model; variables are shown literally.
    const env = catalogLaunchView({ ...lead, model: 'm1' }, { ...opencode, model_arguments: true }, false);
    env.auto_bypass = { args: ['--approval-mode', 'yolo'], args_at: null, env: [{ name: 'OPENCODE_CONFIG_CONTENT', value: '{"permission":{"*":"allow"}}' }] };
    env.automatic_approval = { state: 'native_bypass', label: '自动模式 · 原生免审批' };
    setup(env, { ...lead, model: 'm1' });
    expect(await screen.findByText('OPENCODE_CONFIG_CONTENT={"permission":{"*":"allow"}}')).not.toBeVisible(); await openDetails();
    expect(await screen.findByText('C:\\Agents\\opencode.exe acp --approval-mode yolo --model m1')).toBeVisible();
    expect(screen.getByText(/自动模式为本次 Agent 进程应用以下环境变量，不改写配置文件/)).toBeVisible();
    expect(screen.getByText(/OpenCode 仅覆盖权限字段，保留已有模型、提供方和工具配置/)).toBeVisible();
    expect(screen.getByText('OPENCODE_CONFIG_CONTENT={"permission":{"*":"allow"}}')).toBeVisible();
  });
  it('names the Lab once-approval fallback when the catalog records no native bypass', async () => {
    const view = catalogLaunchView(lead, opencode, false);
    view.auto_bypass = { args: [], args_at: null, env: [] };
    view.automatic_approval = { state: 'lab_approves_requests', label: '自动模式 · 无原生免审批参数，Lab 自动批准原生请求' };
    setup(view);
    await openDetails();
    expect(await screen.findByText('自动模式 · 无原生免审批参数，Lab 自动批准原生请求')).toBeVisible();
    expect(screen.getByText('C:\\Agents\\opencode.exe acp')).toBeVisible(); expect(screen.queryByText(/应用以下环境变量/)).not.toBeInTheDocument();
  });
  it('reports a read failure without offering a confirmation', async () => {
    const api = new ApiClient('key'); const failure = new ApiError('network_error', '发现结果暂不可读'); vi.spyOn(api, 'instanceLaunch').mockRejectedValue(failure);
    const onFailure = vi.fn(); const onClose = vi.fn();
    render(<CatalogLaunchDialog api={api} projectId="project" instance={lead} connected onClose={onClose} onSaved={vi.fn()} onFailure={onFailure} onRefresh={vi.fn().mockResolvedValue(undefined)}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('发现结果暂不可读'); expect(onFailure).toHaveBeenCalledWith(failure);
    expect(screen.getByRole('button', { name: '确认启动程序' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(onClose).toHaveBeenCalled();
  });
});

describe('instance source routing', () => {
  it('opens the native profile source for Claude/Codex and the executable confirmation for a catalog Agent', async () => {
    expect(sourceActionLabel('codex')).toBe('查看配置来源'); expect(sourceActionLabel('opencode')).toBe('确认启动程序');
    const api = new ApiClient('key');
    vi.spyOn(api, 'nativeProfile').mockResolvedValue({ configured: false, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: { source_root: 'D:\\native', global_config_file: null }, capabilities: { automatic: true, fine: false, summary_only: false, reason: null } });
    const launch = vi.spyOn(api, 'instanceLaunch').mockResolvedValue(catalogLaunchView(lead, opencode, false));
    vi.spyOn(api, 'saveInstanceLaunch').mockResolvedValue({ ...lead, version: '4', availability: 'available' });
    const props = { api, projectId: 'project', connected: true, onClose: vi.fn(), onSaved: vi.fn(), onFailure: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined) };
    vi.spyOn(api, 'previewNativeProfile').mockResolvedValue({ runtime: 'codex', source_root: 'D:\\native', private_native_root: 'D:\\private', files: [], notes: [], capabilities: { automatic: true, fine: false, summary_only: false, reason: null } });
    const { unmount } = render(<InstanceSourceDialog {...props} instance={instances[0]}/>);
    await waitFor(() => expect(screen.getByRole('button', { name: '使用本机配置' })).toBeEnabled()); expect(launch).not.toHaveBeenCalled(); unmount();
    render(<InstanceSourceDialog {...props} instance={lead}/>);
    const confirm = await screen.findByRole('button', { name: '确认启动程序' }); await waitFor(() => expect(confirm).toBeEnabled()); fireEvent.click(confirm);
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledOnce()); expect(props.onSaved.mock.calls[0]).toEqual([{ ...lead, version: '4', availability: 'available' }]);
  });
});
