import { useMemo, useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { agent, agentConfigBackend, discovery, errorResponse } from '../test/agentConfigFixtures';
import { AgentDirectory } from './AgentDirectory';
import { AgentManagementView } from './AgentManagementView';
import { AgentConfigApi, AgentConfigError } from './api';
import { INTEGRATION, currentPlatform, fileManagerLabel, incompatibility, isCustomAgent } from './labels';
import { resetDesktopBridgeForTests } from '../shell/desktopBridge';
import type { Detections } from './types';
import { launchChip } from '../chat/RuntimePicker';
import { runtimeOption } from '../test/chatFixtures';

function AgentDirectoryHarness({ backend }: { backend: ReturnType<typeof agentConfigBackend> }) {
  const api = useMemo(() => new AgentConfigApi('key'), []);
  const runtimeApi = useMemo(() => new ApiClient('key'), []);
  const [open, setOpen] = useState(false);
  const [detections, setDetections] = useState<Detections>(() => backend.state.detections);
  return (
    <>
      <button type="button" role="tab" aria-selected={open} onClick={() => setOpen(true)}>Agent 目录</button>
      {open && (
        <AgentDirectory
          api={api}
          runtimeApi={runtimeApi}
          catalog={backend.state.catalog}
          detections={detections}
          applied={backend.state.applied}
          connected
          onDetections={setDetections}
        />
      )}
    </>
  );
}

function setup(prepare?: (backend: ReturnType<typeof agentConfigBackend>) => void) {
  const backend = agentConfigBackend(); prepare?.(backend); vi.stubGlobal('fetch', backend.transport);
  render(<AgentDirectoryHarness backend={backend}/>); return backend;
}
// A complete result explicitly distinguishes absence from entries omitted by a partial scan.
function completeDiscovery() { return [discovery(), ...['codex', 'gemini', 'my-agent'].map(agent_id => discovery({ agent_id, status: 'not_found', executables: [] }))]; }
async function openAgents() { fireEvent.click(await screen.findByRole('tab', { name: 'Agent 目录' })); return screen.findByRole('heading', { name: 'Agent 目录' }); }
async function openDetails(name: string) {
  const label = `查看 ${name} 详情`;
  fireEvent.click(screen.getByRole('button', { name: label }));
  return screen.findByRole('dialog', { name });
}
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  resetDesktopBridgeForTests();
});

describe('local Agent directory', () => {
  it('keeps adaptation visible and explains that detection is not collaboration or native configuration', async () => {
    const { state } = setup(); await openAgents();
    const discoverable = screen.getByRole('list', { name: '目录可发现或尚未安装的 Agent' });
    expect(discoverable).toBeVisible();
    expect(within(within(discoverable).getByRole('article', { name: 'Claude Code' })).getByText('待核对')).toBeVisible();
    const filters = screen.getByRole('group', { name: '筛选未安装目录' });
    fireEvent.click(within(filters).getByRole('button', { name: '正式接入' }));
    expect(within(discoverable).getAllByRole('article')).toHaveLength(2);
    expect(within(discoverable).getByRole('article', { name: 'Claude Code' })).toBeVisible();
    fireEvent.click(within(filters).getByRole('button', { name: '待适配' }));
    expect(within(discoverable).getAllByRole('article')).toHaveLength(2);
    expect(within(discoverable).getByRole('article', { name: 'Gemini CLI' })).toBeVisible();
    expect(within(discoverable).getByRole('article', { name: '合成自定义 Agent' })).toBeVisible();
    fireEvent.click(within(filters).getByRole('button', { name: '全部' }));
    expect(within(discoverable).getAllByRole('article')).toHaveLength(4);
    expect(state.requests.every(request => request.method === 'GET')).toBe(true);
  });
  it('uses compact capability labels that separate declarations from tested support', async () => {
    setup(backend => {
      backend.state.catalog.agents[0].capabilities = {
        coordinator: { status: 'supported', verified: false, evidence: [{ kind: 'help', version: '1.0.0', date: '2026-10-21', ref: 'synthetic-help' }] },
        worker: { status: 'supported', verified: true, evidence: [{ kind: 'test', version: '1.0.0', date: '2026-10-21', ref: 'synthetic-test' }] },
        exact_resume: { status: 'unknown', verified: false, evidence: [] },
        disable_all_tools: { status: 'unsupported', verified: true, evidence: [{ kind: 'test', version: '1.0.0', date: '2026-10-21', ref: 'synthetic-test' }] },
      };
    });
    await openAgents();
    const claude = await openDetails('Claude Code');
    expect(within(claude).getByText('协作角色').nextElementSibling).toHaveTextContent('主控 · 执行者（未实测）');
    expect(within(claude).getByText('模式与恢复').nextElementSibling).toHaveTextContent('自动模式');
    expect(within(claude).getByText('项目助手')).not.toBeVisible();
    fireEvent.click(within(claude).getByText('版本与能力'));
    const capabilities = within(claude).getByRole('list', { name: 'Claude Code 的目录能力' });
    expect(within(capabilities).getByText('项目助手').closest('li')).toHaveTextContent('声明支持 · 未实测');
    expect(within(capabilities).getByText('项目助手').closest('li')).toHaveClass('declared');
    expect(within(capabilities).getByText('协作助手').parentElement).toHaveTextContent(/^协作助手支持$/);
    expect(within(capabilities).getByText('精确恢复').closest('li')).toHaveTextContent('未知');
    expect(within(capabilities).getByText('禁用全部工具').closest('li')).toHaveTextContent('不支持');
  });
  it('summarizes tested support or unknown records without calling either an untested declaration', async () => {
    setup(backend => {
      backend.state.catalog.agents[0].capabilities = { coordinator: { status: 'supported', verified: true, evidence: [{ kind: 'test', version: '1.0.0', date: '2026-10-21', ref: 'synthetic-test' }] } };
    });
    await openAgents();
    const claude = await openDetails('Claude Code');
    expect(within(claude).getByText('协作角色').nextElementSibling).toHaveTextContent(/^主控$/);
    fireEvent.click(within(claude).getByText('版本与能力'));
    expect(within(claude).getByRole('list', { name: 'Claude Code 的目录能力' })).toHaveTextContent('项目助手支持');
    expect(within(claude).queryByText('声明支持 · 未实测')).not.toBeInTheDocument();
    fireEvent.click(within(claude).getByRole('button', { name: '关闭对话框' }));
    const custom = await openDetails('合成自定义 Agent');
    expect(within(custom).getByText('协作角色').nextElementSibling).toHaveTextContent('暂不支持协作角色');
    fireEvent.click(within(custom).getByText('版本与能力'));
    expect(within(custom).getByText('暂无实测记录')).toBeVisible();
  });
  it('labels experimental integrations instead of leaving their directory badge empty', async () => {
    setup(backend => { backend.state.catalog.agents.push(agent({ id: 'pi', display_name: 'Pi', executable_names: ['pi'], config_writer: 'none', integration_status: 'experimental', automatic_only: true, install_guides: [] })); });
    await openAgents();
    const filters = screen.getByRole('group', { name: '筛选未安装目录' });
    fireEvent.click(within(filters).getByRole('button', { name: '实验性' }));
    const discoverable = screen.getByRole('list', { name: '目录可发现或尚未安装的 Agent' });
    expect(within(discoverable).getAllByRole('article')).toHaveLength(1);
    const pi = within(discoverable).getByRole('article', { name: 'Pi' });
    expect(within(pi).getByText('待核对')).toBeVisible();
    expect(within(pi).queryByText('已接入协作')).not.toBeInTheDocument();
    const details = await openDetails('Pi');
    expect(within(details).getByText('实验性')).toBeVisible();
    expect(within(details).getByText('协作角色').nextElementSibling).toHaveTextContent('主控 · 执行者（实验性 · 待实测）');
    expect(within(details).getByText('模式与恢复').nextElementSibling).toHaveTextContent('仅自动模式');
    expect(within(details).getByText('内置目录')).not.toBeVisible(); fireEvent.click(within(details).getByText('版本与能力'));
    expect(within(details).getByText('内置目录')).toBeVisible();
  });
  it('keeps detected tools first and searches the whole catalog without starting any operation', async () => {
    const { state } = setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }; });
    await openAgents();
    const found = screen.getByRole('list', { name: '本机已就绪的 Agent' });
    expect(within(found).getAllByRole('article')).toHaveLength(1);
    expect(within(found).getByText('2.1.296')).toBeVisible();
    expect(within(screen.getByRole('list', { name: '目录可发现或尚未安装的 Agent' })).getByRole('button', { name: '查看 Codex CLI 详情' })).toBeVisible();
    fireEvent.change(screen.getByRole('textbox', { name: '搜索 Agent 目录' }), { target: { value: 'CODEX' } });
    expect(screen.getByRole('button', { name: '查看 Codex CLI 详情' })).toBeVisible();
    expect(screen.queryByRole('button', { name: '查看 Claude Code 详情' })).not.toBeInTheDocument();
    // A group without matches is hidden while searching; the other shows its filtered count.
    expect(screen.queryByRole('region', { name: /本机已就绪/ })).not.toBeInTheDocument(); expect(screen.getByRole('region', { name: '未就绪 (1)' })).toBeVisible();
    fireEvent.change(screen.getByRole('textbox', { name: '搜索 Agent 目录' }), { target: { value: 'no-such-agent' } });
    expect(screen.getByText('没有匹配的 Agent')).toBeVisible(); expect(screen.queryByRole('region', { name: /目录可发现/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '清空搜索' }));
    expect(screen.getByRole('button', { name: '查看 Claude Code 详情' })).toBeVisible();
    expect(state.requests.every(request => request.method === 'GET')).toBe(true);
  });
  it('keeps paths and install choices in details and restores focus to the chosen tool', async () => {
    setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }; });
    await openAgents(); const opener = screen.getByRole('button', { name: '查看 Claude Code 详情' }); opener.focus();
    expect(screen.queryByText('可执行名')).not.toBeInTheDocument();
    expect(screen.queryByRole('combobox', { name: '安装指引平台' })).not.toBeInTheDocument();
    fireEvent.click(opener); const details = screen.getByRole('dialog', { name: 'Claude Code' });
    expect(within(details).getByRole('button', { name: '关闭对话框' })).toHaveFocus();
    expect(within(details).getByText('配置来源').nextElementSibling).toHaveTextContent('可在“Agent 配置”中选择工作台渠道或沿用原生登录');
    expect(within(details).getByText('2.1.296')).toBeVisible(); expect(within(details).getByText('已就绪')).toBeVisible();
    expect(within(details).getByRole('combobox', { name: '安装指引平台', hidden: true })).not.toBeVisible();
    fireEvent.click(within(details).getByText('版本与能力'));
    expect(within(details).getByText('包版本 2.1.296（元数据）')).toBeVisible();
    fireEvent.click(within(details).getByText('安装与升级'));
    expect(within(details).getByRole('combobox', { name: '安装指引平台' })).toBeVisible();
    const platform = within(details).getByRole('combobox', { name: '安装指引平台' }); platform.focus(); fireEvent.keyDown(platform, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(opener).toHaveFocus();
  });
  it('does not scan on its own, then scans on request and reads the recorded result', async () => {
    const { state } = setup(); await openAgents();
    expect(await screen.findByText('检测未完成')).toBeVisible(); expect(state.requests.some(request => request.path === '/detections/scan')).toBe(false);
    // Before a scan succeeds nothing is known to be installed or missing; all entries stay under the catalog group.
    expect(screen.queryByRole('region', { name: /本机已就绪/ })).not.toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Agent 目录 (4)' })).toBeVisible();
    expect(within(screen.getByRole('list', { name: '目录可发现或尚未安装的 Agent' })).getAllByRole('article')).toHaveLength(4);
    expect(screen.queryByRole('list', { name: '本机已就绪的 Agent' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重新检测' }));
    const found = await screen.findByRole('list', { name: '本机已就绪的 Agent' }, { timeout: 3000 });
    const claude = within(found).getByRole('article', { name: 'Claude Code' });
    expect(within(claude).getByRole('button', { name: '查看 Claude Code 详情' })).toBeVisible();
    expect(within(claude).getByText('2.1.296')).toBeVisible(); expect(within(claude).getByText('已就绪')).toBeVisible();
    expect(screen.queryByRole('combobox', { name: '安装指引平台' })).not.toBeInTheDocument();
    const details = await openDetails('Claude Code');
    const channel = within(details).getByText('配置来源').nextElementSibling as HTMLElement;
    fireEvent.click(within(channel).getByRole('button', { name: '查看完整路径' }));
    expect(within(details).getByText('C:\\qa\\home\\.claude\\settings.json')).toBeVisible();
    expect(within(details).getByText(/软件包 @anthropic-ai\/claude-code/)).not.toBeVisible();
    fireEvent.click(within(details).getByText('版本与能力'));
    const sources = within(details).getByRole('list', { name: '完整扫描记录的入口' });
    expect(within(sources).getByText('包版本 2.1.296（元数据）')).toBeVisible();
    expect(within(details).getByText(/软件包 @anthropic-ai\/claude-code/)).toBeVisible();
    fireEvent.click(within(sources).getByRole('button', { name: '查看完整路径' })); expect(within(details).getByText('C:\\qa\\bin\\claude.exe')).toBeVisible();
    fireEvent.click(within(details).getByRole('button', { name: '关闭对话框' }));
    expect(state.requests.find(request => request.path === '/detections/scan')!.body).toEqual({ command_id: expect.stringMatching(/^scan-/), probe_versions: false });
    expect(screen.getByText('本机已就绪 1 个')).toBeVisible();
    expect(screen.getByRole('list', { name: '本机已就绪的 Agent' })).toHaveTextContent('Claude Code');
    expect(screen.getByRole('region', { name: '本机已就绪 (1)' })).toBeVisible(); expect(screen.getByRole('region', { name: '未就绪 (3)' })).toHaveClass('is-missing');
    const missing = screen.getByRole('list', { name: '目录可发现或尚未安装的 Agent' }); expect(within(missing).getAllByRole('article')).toHaveLength(3);
    expect(within(within(missing).getByRole('article', { name: 'Gemini CLI' })).getByText('未安装')).toBeVisible();
    expect(within(within(missing).getByRole('article', { name: 'Codex CLI' })).getByText('未安装')).toBeVisible();
    expect(within(within(missing).getByRole('article', { name: '合成自定义 Agent' })).getByText('待核对')).toBeVisible();
    const geminiDetails = await openDetails('Gemini CLI'); expect(within(geminiDetails).getByText('未安装')).toBeVisible(); expect(within(geminiDetails).getByText('迁移说明（合成）。')).toBeVisible();
    expect(within(geminiDetails).getByText('配置来源').nextElementSibling).toHaveTextContent('沿用 Gemini CLI 原生登录与模型配置');
    fireEvent.click(within(geminiDetails).getByText('版本与能力'));
    expect(within(geminiDetails).getByText('未检测到可执行文件')).toBeVisible();
  });
  it('shows verified install commands with their shell, copies only on request and never installs', async () => {
    const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error('denied'));
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const { state } = setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'scan-old', probe_versions: false, state: 'succeeded', result: { items: [discovery({ status: 'not_found', executables: [] })] } }; });
    await openAgents(); const claude = await openDetails('Claude Code');
    fireEvent.change(screen.getByRole('combobox', { name: '安装指引平台' }), { target: { value: 'windows' } });
    expect(within(claude).getByText('Windows · 2 种安装方式')).toBeVisible();
    const commands = within(claude).getAllByRole('button', { name: '复制命令' }); expect(commands).toHaveLength(2);
    expect(within(claude).getByLabelText('PowerShell 安装命令')).toHaveTextContent('irm https://claude.ai/install.ps1 | iex'); expect(within(claude).getByLabelText('CMD 安装命令')).toHaveTextContent('install.cmd');
    expect(within(claude).getAllByText('会下载并执行远程脚本，运行前请先阅读官方说明。')).toHaveLength(2); expect(within(claude).getByText('是否需要管理员权限未知')).not.toBeVisible();
    fireEvent.click(within(claude).getAllByText('来源详情')[1]); expect(within(claude).getByText('是否需要管理员权限未知')).toBeVisible();
    expect(within(claude).getAllByRole('link', { name: /官方安装说明/ })[0]).toHaveAttribute('rel', 'noreferrer noopener');
    fireEvent.click(commands[0]); expect(await within(claude).findByText('已复制')).toBeVisible(); expect(writeText).toHaveBeenCalledWith('irm https://claude.ai/install.ps1 | iex');
    fireEvent.click(commands[1]); expect(await within(claude).findByText('无法访问剪贴板，请手动选择命令复制。')).toBeVisible();
    fireEvent.change(screen.getByRole('combobox', { name: '安装指引平台' }), { target: { value: 'macos' } }); expect(within(claude).getByRole('combobox', { name: '安装指引平台' })).toHaveValue('macos');
    expect(within(claude).getByText('此方式尚未核实，不提供命令；请参考官方说明。')).toBeVisible(); expect(within(claude).getByText('需要管理员权限')).toBeVisible();
    fireEvent.click(within(claude).getByRole('button', { name: '关闭对话框' })); const gemini = await openDetails('Gemini CLI'); expect(within(gemini).getByText('没有 macOS 的安装指引')).toBeVisible(); expect(within(gemini).getByText('目录中没有此平台经核实的安装方式。')).toBeVisible();
    expect(state.requests.every(request => request.method === 'GET')).toBe(true);
  });
  it('reads versions only after a separate confirmation', async () => {
    const { state } = setup(backend => { backend.state.scanResult = [discovery({ versions: [{ executable: 'C:\\qa\\bin\\claude.exe', version: '2.1.300' }] }), discovery({ agent_id: 'codex', executables: [{ discovered_path: 'C:\\qa\\bin\\codex.cmd', executable: 'C:\\qa\\bin\\codex.js', node_executable: 'C:\\qa\\node.exe', package_name: null, package_version: null }], versions: [{ executable: 'C:\\qa\\bin\\codex.js', code: 'version_probe_failed' }] }), discovery({ agent_id: 'gemini', status: 'unknown', executables: [], diagnostics: ['identity_unverified'] }), discovery({ agent_id: 'my-agent', executables: [{ discovered_path: 'C:\\qa\\a', executable: 'C:\\qa\\a', node_executable: null, package_name: null, package_version: null }], versions: [{ executable: 'C:\\qa\\a', version: null }] })]; });
    await openAgents(); fireEvent.click(screen.getByRole('button', { name: '读取版本…' }));
    const dialog = await screen.findByRole('dialog', { name: '读取 Agent 版本' }); expect(within(dialog).getByText(/不会安装、登录、启动会话或调用模型/)).toBeVisible();
    fireEvent.click(within(dialog).getByRole('button', { name: '取消' })); expect(state.requests.some(request => request.path === '/detections/scan')).toBe(false);
    fireEvent.click(screen.getByRole('button', { name: '读取版本…' })); fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: '读取版本' }));
    expect(await screen.findByText('2.1.300', {}, { timeout: 3000 })).toBeVisible();
    const claude = await openDetails('Claude Code'); fireEvent.click(within(claude).getByText('版本与能力'));
    expect(within(claude).getByText('2.1.300（命令读取）')).toBeVisible(); fireEvent.click(within(claude).getByRole('button', { name: '关闭对话框' }));
    const codex = await openDetails('Codex CLI'); fireEvent.click(within(codex).getByText('版本与能力'));
    expect(within(codex).getAllByText('版本读取失败')[0]).toBeVisible(); fireEvent.click(within(codex).getByRole('button', { name: '关闭对话框' }));
    const custom = await openDetails('合成自定义 Agent'); fireEvent.click(within(custom).getByText('版本与能力'));
    expect(within(custom).getAllByText('未能识别版本号')[0]).toBeVisible(); fireEvent.click(within(custom).getByRole('button', { name: '关闭对话框' }));
    const gemini = await openDetails('Gemini CLI'); fireEvent.click(within(gemini).getByText('版本与能力'));
    expect(within(gemini).getByText('同名程序的包身份未能核实。')).toBeVisible();
    expect(state.requests.find(request => request.path === '/detections/scan')!.body).toMatchObject({ probe_versions: true });
  });
  it('reports custom file diagnostics, an interrupted scan and an unknown submission', async () => {
    const { fail } = setup(backend => {
      backend.state.catalog.diagnostics = [{ file_name: 'broken.json', code: 'invalid_document' }];
      backend.state.detections = { operation_id: 'o', command_id: 'scan-old', probe_versions: false, state: 'outcome_unknown', result: null };
    });
    await openAgents(); expect(screen.getByText('部分自定义 Agent 文件未加载')).toBeVisible(); expect(screen.getByText(/文件不是有效的单条目录文档/)).toBeVisible();
    expect(await screen.findByText('上次检测结果未知')).toBeVisible();
    fail('POST /detections/scan', errorResponse('storage_unavailable', 503)); fireEvent.click(screen.getByRole('button', { name: '重新检测' }));
    expect(await screen.findByText('提交结果尚未确认')).toBeVisible(); expect(screen.queryByText('正在检测本机 Agent…')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试同一请求' }));
    await waitFor(() => expect(screen.getByText('本机已就绪 1 个')).toBeVisible(), { timeout: 3000 });
  });
  it('shows an in-progress scan from before and a read failure while waiting', async () => {
    const { state, fail } = setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'scan-running', probe_versions: false, state: 'sending', result: null }; });
    fail('GET /operations/scan-running', 'network');
    await openAgents(); expect(screen.getAllByText('正在检测本机 Agent…').length).toBeGreaterThan(0);
    // A running scan keeps both buttons focusable but inert: neither starts a scan nor opens the version confirmation.
    const rescan = screen.getByRole('button', { name: '重新检测' }); expect(rescan).toHaveAttribute('aria-disabled', 'true'); fireEvent.click(rescan);
    fireEvent.click(screen.getByRole('button', { name: '读取版本…' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(state.requests.some(request => request.path === '/detections/scan')).toBe(false);
    expect(await screen.findByText(/无法读取检测状态/, {}, { timeout: 3000 })).toBeVisible();
    state.operations.set('scan-running', { kind: 'check', receipt: {} as never }); expect(await screen.findByText(/此命令编号已用于其他操作/, {}, { timeout: 3000 })).toBeVisible();
  });
  it('replaces the primary button with a spinning refresh icon after a scan and keeps the groups while rescanning', async () => {
    const { state, transport } = setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }; });
    await openAgents();
    expect(await screen.findByText('本机已就绪 1 个')).toBeVisible();
    const rescan = screen.getByRole('button', { name: '重新检测' }); expect(rescan).toHaveClass('icon-button'); expect(rescan).toHaveTextContent('');
    expect(rescan.querySelector('svg')).not.toHaveClass('spin');
    let release!: () => void; const delayed = new Promise<void>(resolve => { release = resolve; }); const respond = transport.getMockImplementation()!;
    transport.mockImplementationOnce(async (...args) => { const response = await respond(...args); await delayed; return response; });
    fireEvent.click(rescan);
    await waitFor(() => {
      const running = screen.getByRole('button', { name: '重新检测' });
      expect(running.querySelector('svg')).toHaveClass('spin'); expect(running).toHaveAttribute('aria-disabled', 'true'); expect(screen.getAllByRole('status')[0]).toHaveTextContent('正在重新检测本机 Agent…');
    });
    // Before the POST receipt returns, show the pending request and keep the previous grouped result.
    expect(screen.queryByText('本机已就绪 1 个')).not.toBeInTheDocument();
    expect(screen.getByRole('list', { name: '本机已就绪的 Agent' })).toHaveTextContent('Claude Code');
    fireEvent.click(rescan); expect(state.requests.filter(request => request.path === '/detections/scan')).toHaveLength(1);
    release();
    await waitFor(() => expect(screen.getByText('本机已就绪 1 个')).toBeVisible(), { timeout: 3000 });
    expect(screen.getByRole('button', { name: '重新检测' }).querySelector('svg')).not.toHaveClass('spin');
    expect(screen.getByRole('region', { name: '未就绪 (3)' })).toBeVisible();
    expect(state.requests.filter(request => request.path === '/detections/scan').map(request => request.body)).toEqual([{ command_id: expect.stringMatching(/^scan-/), probe_versions: false }]);
  });
  it('shows an in-flight receipt check after an unknown submission without resubmitting the scan', async () => {
    const { fail, state, transport } = setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }; });
    await openAgents(); await screen.findByText('本机已就绪 1 个');
    fail('POST /detections/scan', (_body, forward) => { forward(); return 'network'; });
    fireEvent.click(screen.getByRole('button', { name: '重新检测' })); await screen.findByText('提交结果尚未确认');
    expect(screen.queryByText('正在重新检测本机 Agent…')).not.toBeInTheDocument();
    let release!: () => void; const delayed = new Promise<void>(resolve => { release = resolve; }); const respond = transport.getMockImplementation()!;
    transport.mockImplementationOnce(async (...args) => { const response = await respond(...args); await delayed; return response; });
    fireEvent.click(screen.getByRole('button', { name: '核对结果' })); expect(await screen.findByText('正在重新检测本机 Agent…')).toBeVisible();
    expect(screen.getByRole('list', { name: '本机已就绪的 Agent' })).toHaveTextContent('Claude Code');
    release(); await waitFor(() => expect(screen.queryByText('提交结果尚未确认')).not.toBeInTheDocument());
    expect(screen.getByText('本机已就绪 1 个')).toBeVisible(); expect(state.requests.filter(request => request.path === '/detections/scan')).toHaveLength(1);
  });
  it('opens details from the missing group with installation first and sources folded', async () => {
    setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: [discovery({ diagnostics: ['filesystem_unavailable'] }), discovery({ agent_id: 'gemini', status: 'traces_only', executables: [], traces: ['C:\\qa\\home\\.gemini'] })] } }; });
    await openAgents();
    const missing = screen.getByRole('region', { name: '未就绪 (3)' }); expect(missing).toHaveClass('is-missing');
    fireEvent.click(within(missing).getByRole('button', { name: '查看 Gemini CLI 详情' }));
    const gemini = await screen.findByRole('dialog', { name: 'Gemini CLI' });
    expect(within(gemini).getByText('未安装')).toBeVisible();
    const advanced = within(gemini).getByText('版本与能力').closest('details')!; const install = within(gemini).getByText('安装指引').closest('details')!;
    expect(advanced).not.toHaveAttribute('open'); expect(install).toHaveAttribute('open');
    expect(install.compareDocumentPosition(advanced) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(gemini).getByRole('combobox', { name: '安装指引平台' })).toBeVisible();
    expect(within(gemini).getByText('目录痕迹')).not.toBeVisible();
    fireEvent.click(within(gemini).getByText('版本与能力'));
    expect(advanced).toHaveAttribute('open'); expect(within(gemini).getByText('目录痕迹')).toBeVisible();
    expect(within(gemini).getByText('可执行名').nextElementSibling).toHaveTextContent('gemini');
    fireEvent.click(within(gemini).getByRole('button', { name: '关闭对话框' }));
    // A found Agent folds both: diagnostics and install steps are secondary once an entry exists.
    const claude = await openDetails('Claude Code'); const claudeAdvanced = within(claude).getByText('版本与能力').closest('details')!; const claudeInstall = within(claude).getByText('安装与升级').closest('details')!;
    expect(claudeAdvanced).not.toHaveAttribute('open'); expect(claudeInstall).not.toHaveAttribute('open');
    expect(within(claude).getByText('部分搜索位置不可访问。')).not.toBeVisible();
    fireEvent.click(within(claude).getByText('版本与能力')); expect(within(claude).getByText('部分搜索位置不可访问。')).toBeVisible();
    expect(within(claude).getByRole('link', { name: /官方说明/ })).toHaveAttribute('rel', 'noreferrer noopener');
  });
  it('puts installation first and keeps capability evidence reachable in the focus order', async () => {
    const user = userEvent.setup();
    const { state } = setup(backend => {
      backend.state.catalog.agents[0].capabilities = {
        coordinator: { status: 'supported', verified: true, evidence: [{ kind: 'test', version: '2.1.296', date: '2026-10-21', ref: 'synthetic/full-evidence.md#coordinator' }] },
        exact_resume: { status: 'unknown', verified: false, evidence: [] },
      };
    });
    await openAgents(); const details = await openDetails('Claude Code');
    expect(within(details).getByText('待核对')).toBeVisible(); expect(within(details).queryByText('未安装')).not.toBeInTheDocument();
    fireEvent.change(within(details).getByRole('combobox', { name: '安装指引平台' }), { target: { value: 'windows' } });
    expect(within(details).getByLabelText('PowerShell 安装命令')).toBeVisible();
    expect(within(details).getByText('精确恢复')).not.toBeVisible();
    const install = within(details).getByText('安装指引').closest('details')!; const evidenceSection = within(details).getByText('版本与能力').closest('details')!;
    expect(install.compareDocumentPosition(evidenceSection) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const summary = within(details).getByText('版本与能力').closest('summary')!;
    summary.focus(); expect(summary).toHaveFocus();
    // jsdom does not dispatch a summary's native Enter/Space activation; the production browser checks those keys.
    await user.click(summary);
    expect(summary.closest('details')).toHaveAttribute('open'); expect(within(details).getByText('精确恢复')).toBeVisible();
    expect(within(details).getByText('精确恢复').closest('li')).toHaveTextContent('未知');
    const evidence = within(details).getByLabelText('查看项目助手的依据'); expect(evidence).toHaveTextContent('2.1.296');
    expect(within(details).getByText('synthetic/full-evidence.md#coordinator')).not.toBeVisible();
    await user.tab(); expect(evidence).toHaveFocus(); await user.click(evidence);
    expect(within(details).getByText('synthetic/full-evidence.md#coordinator')).toBeVisible();
    expect(within(details).getByText('实测 · 2.1.296 · 2026-10-21')).toBeVisible();
    expect(state.requests.every(request => request.method === 'GET')).toBe(true);
  });
  it('rechecks inside details, keeps the selected platform and search, then restores focus after the tile moves groups', async () => {
    const { state } = setup(backend => { backend.state.detections = { operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: [discovery({ status: 'not_found', executables: [] })] } }; });
    await openAgents(); fireEvent.change(screen.getByRole('textbox', { name: '搜索 Agent 目录' }), { target: { value: 'CLAUDE' } });
    const opener = screen.getByRole('button', { name: '查看 Claude Code 详情' }); opener.focus(); const details = await openDetails('Claude Code');
    fireEvent.change(within(details).getByRole('combobox', { name: '安装指引平台' }), { target: { value: 'macos' } });
    const recheck = within(details).getByRole('button', { name: '重新检测' }); recheck.focus(); fireEvent.click(recheck);
    await waitFor(() => expect(recheck).toHaveAttribute('aria-disabled', 'true')); expect(recheck).toHaveFocus();
    fireEvent.click(recheck); await within(details).findByText('2.1.296', {}, { timeout: 3000 });
    expect(within(details).getByText('已就绪')).toBeVisible();
    const evidenceSection = within(details).getByText('版本与能力').closest('details')!;
    expect(evidenceSection.compareDocumentPosition(within(details).getByText('安装与升级')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(details).getByRole('combobox', { name: '安装指引平台', hidden: true })).not.toBeVisible();
    fireEvent.click(within(details).getByText('安装与升级')); expect(within(details).getByRole('combobox', { name: '安装指引平台' })).toHaveValue('macos');
    fireEvent.click(within(details).getByRole('button', { name: '关闭对话框' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '查看 Claude Code 详情' })).toHaveFocus());
    expect(screen.getByRole('textbox', { name: '搜索 Agent 目录' })).toHaveValue('CLAUDE');
    expect(state.requests.filter(request => request.path === '/detections/scan')).toHaveLength(1);
    expect(state.requests.find(request => request.path === '/detections/scan')!.body).toMatchObject({ probe_versions: false });
  });
  it('keeps an uncertain scan submission actionable inside details and retries the same command', async () => {
    const { fail, state } = setup(); await openAgents(); const details = await openDetails('Claude Code');
    fail('POST /detections/scan', errorResponse('storage_unavailable', 503));
    fireEvent.click(within(details).getByRole('button', { name: '重新检测' }));
    expect(await within(details).findByRole('alert')).toHaveTextContent('提交结果尚未确认');
    expect(within(details).getByRole('button', { name: '重新检测' })).toHaveAttribute('aria-disabled', 'true');
    fireEvent.click(within(details).getByRole('button', { name: '重试同一请求' }));
    await within(details).findByText('2.1.296', {}, { timeout: 3000 });
    const scans = state.requests.filter(request => request.path === '/detections/scan');
    expect(scans).toHaveLength(2); expect(scans[0].body).toEqual(scans[1].body); expect(within(details).queryByRole('alert')).not.toBeInTheDocument();
  });
  it('offers per-agent version verification beside a found entry only when explicitly requested', async () => {
    const backend = agentConfigBackend();
    vi.stubGlobal('fetch', backend.transport);
    const runtimeApi = new ApiClient('key');
    const claudeRuntime = runtimeOption({
      runtime: 'claude',
      display_name: 'Claude Code',
      driver: 'claude_stream_json',
      integration_status: 'integrated',
      detection: {
        status: 'found',
        count: 1,
        version: '2.1.296',
        version_source: 'package_metadata',
        code: null,
        reason: null,
        path: 'C:\\qa\\bin\\claude.exe',
        method: 'npm_global',
      } as ReturnType<typeof runtimeOption>['detection'],
    });
    vi.spyOn(runtimeApi, 'agentRuntimes').mockResolvedValue({ items: [claudeRuntime], diagnostics: [] });
    vi.spyOn(runtimeApi, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    const checkVersion = vi.spyOn(runtimeApi, 'checkAgentRuntimeVersion').mockResolvedValue({
      runtime: 'claude',
      status: 'verified',
      path: 'C:\\qa\\bin\\claude.exe',
      version: '2.1.300',
      version_source: 'version_probe',
    });
    render(
      <AgentDirectory
        api={new AgentConfigApi('key')}
        runtimeApi={runtimeApi}
        catalog={backend.state.catalog}
        detections={{ operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }}
        applied={backend.state.applied}
        connected
        onDetections={vi.fn()}
      />,
    );
    fireEvent.click(await screen.findByRole('button', { name: '查看 Claude Code 详情' }));
    const details = await screen.findByRole('dialog', { name: 'Claude Code' });
    const verify = await within(details).findByRole('button', { name: '验证版本' });
    expect(checkVersion).not.toHaveBeenCalled();
    fireEvent.click(verify);
    await waitFor(() => expect(checkVersion).toHaveBeenCalledWith('claude'));
    expect(checkVersion).toHaveBeenCalledTimes(1);
    const result = await within(details).findByText(/已运行 --version/);
    expect(result).toHaveTextContent('2.1.300');
    expect(screen.getByRole('dialog', { name: 'Claude Code' })).toBeVisible();
  });
  it('closes the found entry before handing configuration to its existing owner', async () => {
    const backend = agentConfigBackend(); const onConfigure = vi.fn();
    render(<AgentDirectory api={new AgentConfigApi('key')} catalog={backend.state.catalog} detections={{ operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }} applied={backend.state.applied} connected onDetections={vi.fn()} onConfigure={onConfigure}/>);
    const details = await openDetails('Claude Code');
    expect(within(details).getByText('配置来源')).toBeVisible(); fireEvent.click(within(details).getByRole('button', { name: '前往 Agent 配置' }));
    expect(onConfigure).toHaveBeenCalledOnce(); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
  it('keeps installation available offline while detection and configuration wait for the service', async () => {
    const backend = agentConfigBackend(); const onConfigure = vi.fn();
    render(<AgentDirectory api={new AgentConfigApi('key')} catalog={backend.state.catalog} detections={backend.state.detections} applied={backend.state.applied} connected={false} onDetections={vi.fn()} onConfigure={onConfigure}/>);
    const details = await openDetails('Claude Code');
    expect(within(details).getByRole('button', { name: '重新检测' })).toBeDisabled();
    expect(within(details).getByText('本地服务未连接，恢复连接后可重新检测。')).toBeVisible();
    expect(within(details).getByRole('combobox', { name: '安装指引平台' })).toBeEnabled();
    expect(within(details).getByRole('button', { name: '前往 Agent 配置' })).toBeDisabled();
    expect(onConfigure).not.toHaveBeenCalled();
  });

  it('shows experimental roles instead of unsupported even when capabilities are unknown', async () => {
    const backend = agentConfigBackend();
    const pi = agent({
      id: 'pi',
      display_name: 'Pi',
      executable_names: ['pi'],
      config_writer: 'none',
      integration_status: 'experimental',
      automatic_only: true,
      capabilities: {
        coordinator: { status: 'unknown', verified: false, evidence: [] },
        worker: { status: 'unknown', verified: false, evidence: [] },
      },
      install_guides: [],
    });
    backend.state.catalog.agents.push(pi);
    render(
      <AgentDirectory
        api={new AgentConfigApi('key')}
        catalog={backend.state.catalog}
        detections={backend.state.detections}
        applied={backend.state.applied}
        connected
        onDetections={vi.fn()}
      />,
    );
    const details = await openDetails('Pi');
    expect(within(details).getByText('协作角色').nextElementSibling).toHaveTextContent('主控 · 执行者（实验性 · 待实测）');
  });

  it('auto-checks updates quietly on mount when uncached and supports one-click in-app update', async () => {
    const backend = agentConfigBackend();
    vi.stubGlobal('fetch', backend.transport);
    const api = new AgentConfigApi('key');
    vi.spyOn(api, 'agentUpdates').mockResolvedValue({ checked_at: null, items: [] });
    const checkUpdates = vi.spyOn(api, 'checkAgentUpdates').mockResolvedValue({
      checked_at: '2026-12-04T08:00:00Z',
      items: [{
        agent_id: 'claude',
        installed_version: '2.1.296',
        latest_version: '2.2.0',
        update_available: true,
        install_method: 'npm',
        update_command: 'npm install -g @anthropic-ai/claude-code@latest',
        checked_at: '2026-12-04T08:00:00Z',
      }],
    });
    const runUpdate = vi.spyOn(api, 'runAgentUpdate').mockResolvedValue({
      agent_id: 'claude',
      ok: true,
      exit_code: 0,
      command: 'npm install -g @anthropic-ai/claude-code@latest',
      output: 'added 1 package, updated to 2.2.0',
      installed_version: '2.2.0',
      latest_version: '2.2.0',
      update_available: false,
      error: null,
    });
    render(
      <AgentDirectory
        api={api}
        catalog={backend.state.catalog}
        detections={{ operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }}
        applied={backend.state.applied}
        connected
        onDetections={vi.fn()}
      />,
    );
    await waitFor(() => expect(checkUpdates).toHaveBeenCalledWith(false));
    const updatePill = await screen.findByRole('button', { name: /更新到 2\.2\.0/ });
    fireEvent.click(updatePill);
    const modal = await screen.findByRole('dialog', { name: '更新 Claude Code' });
    expect(within(modal).getByRole('button', { name: '复制命令' })).toBeVisible();
    fireEvent.click(within(modal).getByRole('button', { name: '立即更新' }));
    await waitFor(() => expect(runUpdate).toHaveBeenCalledWith('claude'));
    expect(await within(modal).findByText('已更新到 v2.2.0')).toBeVisible();
    expect(within(modal).getByText('added 1 package, updated to 2.2.0')).toBeVisible();
  });

  it('switches to another detected entry in one click and fills manual path via native executable picker', async () => {
    const backend = agentConfigBackend();
    vi.stubGlobal('fetch', backend.transport);
    const api = new AgentConfigApi('key');
    const runtimeApi = new ApiClient('key');
    const claudeRuntime = runtimeOption({
      runtime: 'claude',
      display_name: 'Claude Code',
      driver: 'claude_stream_json',
      integration_status: 'integrated',
      detection: {
        status: 'found',
        count: 2,
        version: '2.1.296',
        version_source: 'package_metadata',
        code: null,
        reason: null,
        path: 'C:\\qa\\bin\\claude.exe',
        method: 'npm_global',
        executables: [
          { path: 'C:\\qa\\bin\\claude.exe', executable: 'C:\\qa\\bin\\claude.exe', method: 'npm_global', version: '2.1.296', version_source: 'package_metadata' },
          { path: 'C:\\alt\\bin\\claude.exe', executable: 'C:\\alt\\bin\\claude.exe', method: 'path', version: '2.2.1', version_source: 'package_metadata' },
        ],
      } as ReturnType<typeof runtimeOption>['detection'],
    });
    vi.spyOn(runtimeApi, 'agentRuntimes').mockResolvedValue({ items: [claudeRuntime], diagnostics: [] });
    vi.spyOn(runtimeApi, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    const setPath = vi.spyOn(runtimeApi, 'setAgentRuntimeExecutablePath').mockResolvedValue({ runtime: 'claude', path: 'C:\\alt\\bin\\claude.exe', method: 'manual', status: 'saved' });
    const startPicker = vi.spyOn(api, 'startExecutablePicker').mockImplementation(async ({ request_id }) => ({
      request_id,
      state: 'selected',
      path: 'C:\\picked\\claude.exe',
      message: null,
    }));
    render(
      <AgentDirectory
        api={api}
        runtimeApi={runtimeApi}
        catalog={backend.state.catalog}
        detections={{ operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }}
        applied={backend.state.applied}
        connected
        onDetections={vi.fn()}
      />,
    );
    fireEvent.click(await screen.findByRole('button', { name: '查看 Claude Code 详情' }));
    const details = await screen.findByRole('dialog', { name: 'Claude Code' });
    fireEvent.click(await within(details).findByRole('button', { name: '使用此入口' }));
    await waitFor(() => expect(setPath).toHaveBeenCalledWith('claude', 'C:\\alt\\bin\\claude.exe'));
    expect(await within(details).findByText('已切换可执行文件入口。')).toBeVisible();

    fireEvent.click(within(details).getByRole('button', { name: '改用其他可执行文件…' }));
    fireEvent.click(within(details).getByRole('button', { name: '浏览文件…' }));
    await waitFor(() => expect(startPicker).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(within(details).getByRole('textbox', { name: '可执行文件的绝对路径' })).toHaveValue('C:\\picked\\claude.exe'));
  });

  it('hides the executable picker button when backend GET reports unsupported, on HTTP 409 unsupported, or on Tauri desktop without pickers', async () => {
    const backend = agentConfigBackend();
    backend.state.executablePickerSupported = false;
    vi.stubGlobal('fetch', backend.transport);
    const api = new AgentConfigApi('key');
    const { unmount } = render(
      <AgentDirectory
        api={api}
        catalog={backend.state.catalog}
        detections={{ operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }}
        applied={backend.state.applied}
        connected
        onDetections={vi.fn()}
      />,
    );
    const details = await openDetails('Claude Code');
    fireEvent.click(within(details).getByRole('button', { name: '手动指定路径…' }));
    await waitFor(() => expect(within(details).queryByRole('button', { name: '浏览文件…' })).not.toBeInTheDocument());
    unmount();

    // When GET says supported but POST returns 409 busy vs 409 executable_picker_unsupported
    const fallbackBackend = agentConfigBackend();
    vi.stubGlobal('fetch', fallbackBackend.transport);
    const fallbackApi = new AgentConfigApi('key');
    const startPicker = vi.spyOn(fallbackApi, 'startExecutablePicker')
      .mockRejectedValueOnce(new AgentConfigError('executable_picker_busy', '已有一个文件选择窗口，请先完成或取消该选择。', 409))
      .mockRejectedValueOnce(new AgentConfigError('executable_picker_unsupported', '此平台暂不支持系统文件选择，请输入可执行文件路径。', 409));
    const runtimeApi = new ApiClient('key');
    vi.spyOn(runtimeApi, 'agentRuntimes').mockResolvedValue({ items: [], diagnostics: [] });
    vi.spyOn(runtimeApi, 'agentRuntimeLogin').mockResolvedValue({ items: [] });

    const { unmount: unmountMgmt } = render(
      <AgentManagementView
        token="key"
        api={fallbackApi}
        runtimeApi={runtimeApi}
        catalog={fallbackBackend.state.catalog}
        detections={{ operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }}
        applied={fallbackBackend.state.applied}
        channels={fallbackBackend.state.channels}
        presets={fallbackBackend.state.presets}
        connected
        selectedAgentId="claude"
        onSelectAgent={vi.fn()}
        liveRefreshNonce={0}
        onDetections={vi.fn()}
        onCreateChannel={vi.fn()}
        onEditChannel={vi.fn()}
        onChannelSaved={vi.fn()}
        onRefreshWriters={vi.fn()}
      />,
    );

    fireEvent.click(await screen.findByRole('button', { name: '手动指定路径…' }));
    const browseBtn = await screen.findByRole('button', { name: '浏览文件…' });
    fireEvent.click(browseBtn);
    await waitFor(() => expect(startPicker).toHaveBeenCalledTimes(1));
    expect(await screen.findByRole('alert')).toHaveTextContent('路径没有更新');
    expect(screen.getByRole('button', { name: '浏览文件…' })).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '浏览文件…' }));
    await waitFor(() => expect(startPicker).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.queryByRole('button', { name: '浏览文件…' })).not.toBeInTheDocument());
    unmountMgmt();

    // Tauri desktop with capabilities.pickers === false (e.g. Linux desktop) hides the picker button immediately.
    (window as { __TAURI_INTERNALS__?: { invoke: () => Promise<unknown> } }).__TAURI_INTERNALS__ = {
      invoke: vi.fn().mockResolvedValue(null),
    };
    const desktopBackend = agentConfigBackend();
    vi.stubGlobal('fetch', desktopBackend.transport);
    render(
      <AgentDirectory
        api={new AgentConfigApi('key')}
        catalog={desktopBackend.state.catalog}
        detections={{ operation_id: 'o', command_id: 'saved', probe_versions: false, state: 'succeeded', result: { items: completeDiscovery() } }}
        applied={desktopBackend.state.applied}
        connected
        onDetections={vi.fn()}
      />,
    );
    const desktopDetails = await openDetails('Claude Code');
    fireEvent.click(within(desktopDetails).getByRole('button', { name: '手动指定路径…' }));
    expect(within(desktopDetails).queryByRole('button', { name: '浏览文件…' })).not.toBeInTheDocument();
  });
});

describe('labels', () => {
  it('names every catalog integration state and uses the instance picker wording for experimental Agents', () => {
    expect(INTEGRATION).toEqual({ integrated: '已接入协作', experimental: '实验性 · 未实测', driver_pending: '驱动待合入', not_integrated: '尚未接入协作' });
    expect(INTEGRATION.experimental).toBe(launchChip(runtimeOption({ runtime: 'pi', display_name: 'Pi' })).label);
  });
  it('detects the browser platform and custom catalog entries', () => {
    vi.spyOn(navigator, 'platform', 'get').mockReturnValue('');
    const platform = vi.spyOn(navigator, 'userAgent', 'get');
    platform.mockReturnValue('Mozilla/5.0 (Windows NT 10.0)'); expect(currentPlatform()).toBe('windows'); expect(fileManagerLabel()).toBe('资源管理器');
    platform.mockReturnValue('Mozilla/5.0 (Macintosh)'); expect(currentPlatform()).toBe('macos'); expect(fileManagerLabel()).toBe('访达');
    platform.mockReturnValue('Mozilla/5.0 (X11; Linux)'); expect(currentPlatform()).toBe('linux'); expect(fileManagerLabel()).toBe('文件管理器');
    expect(isCustomAgent(agent({ config_writer: 'none', integration_status: 'not_integrated', automatic_only: true }))).toBe(false);
    expect(isCustomAgent(agent({ capabilities: {}, config_writer: 'none', integration_status: 'not_integrated', automatic_only: true }))).toBe(false);
  });
  it('explains every native compatibility rule', () => {
    const base = { protocol: 'anthropic-messages' as const, auth: 'x-api-key' as const, default_model: 'm', key_mask: 'x' };
    expect(incompatibility('claude', base)).toBeNull(); expect(incompatibility('claude', { ...base, auth: 'none' })).toMatch('认证');
    expect(incompatibility('codex', { ...base, protocol: 'openai-responses' })).toMatch('Bearer'); expect(incompatibility('codex', { ...base, protocol: 'openai-responses', auth: 'none', key_mask: null })).toBeNull();
    expect(incompatibility('claude', { ...base, default_model: null })).toMatch('默认模型'); expect(incompatibility('claude', { ...base, key_mask: null })).toMatch('密钥');
  });
});
