import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RuntimeOption } from '../chat/types';
import { agent, agentConfigBackend, discovery } from '../test/agentConfigFixtures';
import { runtimeOption } from '../test/chatFixtures';
import { json } from '../test/fixtures';
import ChannelSettings from './ChannelSettings';

afterEach(() => vi.unstubAllGlobals());

type LiveDetection = Omit<RuntimeOption['detection'], 'version_source'> & {
  path?: string | null;
  method?: string | null;
  version_source?: string | null;
  executables?: { path: string; executable: string; method: string; version: string | null; version_source: string | null }[];
};

function liveRuntime(
  overrides: Omit<Partial<RuntimeOption>, 'detection'> & Pick<RuntimeOption, 'runtime' | 'display_name'> & { detection: LiveDetection },
): RuntimeOption {
  const { detection, ...rest } = overrides;
  return runtimeOption({ ...rest, detection: detection as unknown as RuntimeOption['detection'] });
}

function stubWithRuntimes(backend: ReturnType<typeof agentConfigBackend>, runtimes: RuntimeOption[]) {
  vi.stubGlobal('fetch', vi.fn<typeof fetch>(async (input, init) => {
    const url = String(input);
    if (url.startsWith('/api/v1/agent-runtimes/login-status')) return json({ items: [] });
    if (url.startsWith('/api/v1/agent-runtimes')) return json({ items: runtimes, diagnostics: [] });
    return backend.transport(input, init);
  }));
}

describe('Agent discovery evidence boundaries', () => {
  it('does not turn unknown or omitted scan results into a not-found claim', async () => {
    const backend = agentConfigBackend();
    backend.state.detections = { operation_id: 'scan-op', command_id: 'partial-scan', probe_versions: false, state: 'succeeded', result: { items: [
      discovery(),
      discovery({ agent_id: 'codex', status: 'unknown', executables: [], diagnostics: ['filesystem_unavailable'] }),
      discovery({ agent_id: 'gemini', status: 'traces_only', executables: [], traces: ['C:\\qa\\gemini'] }),
    ] } };
    vi.stubGlobal('fetch', backend.transport);
    render(<ChannelSettings token="key" connected/>);
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    const nav = await screen.findByRole('navigation', { name: '选择要配置的 Agent' });
    expect(within(nav).getByRole('button', { name: /^Claude Code(?:\s|$)/ })).toHaveTextContent('v2.1.296');
    expect(within(nav).getByRole('button', { name: /^Codex CLI(?:\s|$)/ })).toHaveTextContent('未检测到');
    expect(within(nav).getByRole('button', { name: /^合成自定义 Agent(?:\s|$)/ })).toHaveTextContent('暂不支持');
    expect(within(nav).getByRole('button', { name: /^Gemini CLI(?:\s|$)/ })).toHaveTextContent('未检测到');
    fireEvent.click(within(nav).getByRole('button', { name: /^Codex CLI(?:\s|$)/ }));
    const codex = await screen.findByRole('region', { name: 'Codex CLI 状态与安装' });
    expect(within(codex).getByText('未检测到')).toBeVisible();
    expect(within(codex).queryByText('未安装')).not.toBeInTheDocument();
    fireEvent.click(within(codex).getByText('路径与诊断详情'));
    expect(within(codex).queryByText('未检测到可执行文件')).not.toBeInTheDocument();
    expect(within(codex).getByText('部分搜索位置不可访问。')).toBeVisible();
    expect(within(codex).getByRole('button', { name: '重新检测' })).toBeVisible();
    fireEvent.click(within(nav).getByRole('button', { name: /^Gemini CLI(?:\s|$)/ }));
    const gemini = await screen.findByRole('region', { name: 'Gemini CLI 状态与安装' });
    expect(within(gemini).getByText('未检测到')).toBeVisible();
    expect(within(gemini).queryByText('未安装')).not.toBeInTheDocument();
    expect(within(gemini).getByText('此 Agent 尚未接入协作，安装后仍不能在 Lab 中运行。')).toBeVisible();
    fireEvent.click(within(gemini).getByText('路径与诊断详情'));
    expect(within(gemini).getByText('目录痕迹')).toBeVisible();
    fireEvent.click(within(nav).getByRole('button', { name: /^合成自定义 Agent(?:\s|$)/ }));
    const omitted = await screen.findByRole('region', { name: '合成自定义 Agent 状态与安装' });
    expect(within(omitted).getByText('暂不支持')).toBeVisible();
    expect(within(omitted).queryByText('未安装')).not.toBeInTheDocument();
    expect(within(omitted).getByRole('tab', { name: '配置' })).toBeDisabled();
    expect(within(omitted).getByText(/该 Agent 当前暂不支持接入 PrismLab 协作运行/)).toBeVisible();
    fireEvent.click(within(omitted).getByText('路径与诊断详情'));
    expect(within(omitted).getByText('自定义（agents.d）')).toBeVisible();
    expect(within(omitted).queryByText('未检测到可执行文件')).not.toBeInTheDocument();
    expect(backend.state.requests.filter(request => request.path !== '/api/v1/agent-runtimes/login-status').every(request => request.method === 'GET')).toBe(true);
  });

  it('ignores stale checks.json executables and versions once live agent-runtimes hydrates', async () => {
    const staleAgyPath = 'C:\\Users\\alice\\.t3\\tools\\antigravity-acp\\node_modules\\agy\\agy.exe';
    const liveAgyPath = 'C:\\Users\\alice\\AppData\\Local\\agy\\bin\\agy.exe';
    const staleClaudePath = 'C:\\Users\\alice\\.t3\\tools\\claude\\claude.exe';
    const liveClaudePath = 'C:\\Users\\alice\\AppData\\Local\\Programs\\Claude\\claude.exe';
    const staleCodexPath = 'C:\\Users\\alice\\.t3\\tools\\codex\\codex.exe';

    const backend = agentConfigBackend();
    backend.state.catalog.agents.push(agent({
      id: 'antigravity',
      display_name: 'Antigravity',
      executable_names: ['agy'],
      config_writer: 'none',
      integration_status: 'integrated',
    }));
    backend.state.detections = {
      operation_id: 'scan-stale',
      command_id: 'stale-checks-json',
      probe_versions: true,
      state: 'succeeded',
      result: {
        items: [
          discovery({
            agent_id: 'antigravity',
            status: 'executable_found',
            executables: [{ discovered_path: staleAgyPath, executable: staleAgyPath, node_executable: null, package_name: '@google/antigravity', package_version: '1.5.16' }],
            versions: [{ executable: staleAgyPath, version: '1.5.16' }],
          }),
          discovery({
            agent_id: 'claude',
            status: 'executable_found',
            executables: [{ discovered_path: staleClaudePath, executable: staleClaudePath, node_executable: null, package_name: '@anthropic-ai/claude-code', package_version: '1.5.16' }],
            versions: [{ executable: staleClaudePath, version: '1.5.16' }],
          }),
          discovery({
            agent_id: 'codex',
            status: 'executable_found',
            executables: [{ discovered_path: staleCodexPath, executable: staleCodexPath, node_executable: null, package_name: '@openai/codex', package_version: '0.9.1' }],
            versions: [{ executable: staleCodexPath, version: '0.9.1' }],
          }),
        ],
      },
    };
    stubWithRuntimes(backend, [
      liveRuntime({
        runtime: 'antigravity',
        display_name: 'Antigravity',
        integration_status: 'integrated',
        detection: {
          status: 'found',
          count: 1,
          version: null,
          version_source: 'unknown',
          code: null,
          reason: null,
          path: liveAgyPath,
          method: 'official_installer',
          executables: [{ path: liveAgyPath, executable: liveAgyPath, method: 'official_installer', version: null, version_source: 'unknown' }],
        },
      }),
      liveRuntime({
        runtime: 'claude',
        display_name: 'Claude Code',
        integration_status: 'integrated',
        detection: {
          status: 'found',
          count: 1,
          version: '1.5.23',
          version_source: 'pe_resource',
          code: null,
          reason: null,
          path: liveClaudePath,
          method: 'official_installer',
          executables: [{ path: liveClaudePath, executable: liveClaudePath, method: 'official_installer', version: '1.5.23', version_source: 'pe_resource' }],
        },
      }),
      liveRuntime({
        runtime: 'codex',
        display_name: 'Codex CLI',
        integration_status: 'integrated',
        detection: {
          status: 'missing',
          count: 0,
          version: null,
          version_source: null,
          code: 'catalog_executable_missing',
          reason: '未找到可执行文件。',
          path: null,
          method: null,
          executables: [],
        },
      }),
    ]);

    render(<ChannelSettings token="key" connected/>);
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    const nav = await screen.findByRole('navigation', { name: '选择要配置的 Agent' });

    await waitFor(() => {
      expect(within(nav).getByRole('button', { name: /^Claude Code(?:\s|$)/ })).toHaveTextContent('v1.5.23');
      expect(within(nav).getByRole('button', { name: /^Antigravity(?:\s|$)/ })).toHaveTextContent('已就绪');
      expect(within(nav).getByRole('button', { name: /^Codex CLI(?:\s|$)/ })).toHaveTextContent('未检测到');
    });
    expect(within(nav).getByRole('button', { name: /^Antigravity(?:\s|$)/ })).not.toHaveTextContent('1.5.16');
    expect(within(nav).getByRole('button', { name: /^Claude Code(?:\s|$)/ })).not.toHaveTextContent('1.5.16');

    fireEvent.click(within(nav).getByRole('button', { name: /^Antigravity(?:\s|$)/ }));
    const antigravity = await screen.findByRole('region', { name: 'Antigravity 状态与安装' });
    fireEvent.click(within(antigravity).getByText('路径与诊断详情'));
    const agySources = within(antigravity).getByRole('list', { name: '完整扫描记录的入口' });
    expect(agySources).toHaveTextContent('版本未读取');
    expect(agySources).toHaveTextContent(liveAgyPath);
    expect(antigravity).not.toHaveTextContent('.t3');
    expect(antigravity).not.toHaveTextContent('1.5.16');

    fireEvent.click(within(nav).getByRole('button', { name: /^Claude Code(?:\s|$)/ }));
    const claude = await screen.findByRole('region', { name: 'Claude Code 状态与安装' });
    expect(claude).toHaveTextContent('v1.5.23');
    fireEvent.click(within(claude).getByText('路径与诊断详情'));
    const claudeSources = within(claude).getByRole('list', { name: '完整扫描记录的入口' });
    expect(claudeSources).toHaveTextContent('版本 1.5.23（程序文件版本信息）');
    expect(claudeSources).toHaveTextContent(liveClaudePath);
    expect(claude).not.toHaveTextContent('.t3');
    expect(claude).not.toHaveTextContent('1.5.16');

    fireEvent.click(within(nav).getByRole('button', { name: /^Codex CLI(?:\s|$)/ }));
    const codex = await screen.findByRole('region', { name: 'Codex CLI 状态与安装' });
    fireEvent.click(within(codex).getByText('路径与诊断详情'));
    expect(within(codex).queryByRole('list', { name: '完整扫描记录的入口' })).not.toBeInTheDocument();
    expect(codex).not.toHaveTextContent('.t3');
    expect(codex).not.toHaveTextContent('0.9.1');
  });

  it('preserves matching --version probes across Windows path normalization and labels managed_tool cleanly', async () => {
    const staleAgyPath = 'C:\\Users\\alice\\.t3\\tools\\antigravity-acp\\agy.exe';
    const liveAgyPath = 'C:\\Users\\alice\\AppData\\Local\\PrismLab\\tools\\antigravity-acp\\agy.exe';
    const probedLiveAgyPath = '\\\\?\\c:/Users/Alice/AppData/Local/PrismLab/tools/antigravity-acp/agy.exe';

    const backend = agentConfigBackend();
    backend.state.catalog.agents.push(agent({
      id: 'antigravity',
      display_name: 'Antigravity',
      executable_names: ['agy'],
      config_writer: 'none',
      integration_status: 'integrated',
    }));
    backend.state.detections = {
      operation_id: 'scan-mixed',
      command_id: 'mixed-probes',
      probe_versions: true,
      state: 'succeeded',
      result: {
        items: [
          discovery({
            agent_id: 'antigravity',
            status: 'executable_found',
            executables: [{ discovered_path: staleAgyPath, executable: staleAgyPath, node_executable: null, package_name: '@google/antigravity', package_version: '1.5.16' }],
            versions: [
              { executable: staleAgyPath, version: '1.5.16' },
              { executable: probedLiveAgyPath, version: '1.5.23' },
            ],
          }),
        ],
      },
    };
    stubWithRuntimes(backend, [
      liveRuntime({
        runtime: 'antigravity',
        display_name: 'Antigravity',
        integration_status: 'integrated',
        detection: {
          status: 'found',
          count: 1,
          version: null,
          version_source: 'unknown',
          code: null,
          reason: null,
          path: liveAgyPath,
          method: 'managed_tool',
          executables: [{ path: liveAgyPath, executable: liveAgyPath, method: 'managed_tool', version: null, version_source: 'unknown' }],
        },
      }),
    ]);

    render(<ChannelSettings token="key" connected/>);
    fireEvent.click(await screen.findByRole('tab', { name: 'Agent 管理' }));
    const nav = await screen.findByRole('navigation', { name: '选择要配置的 Agent' });

    await waitFor(() => {
      expect(within(nav).getByRole('button', { name: /^Antigravity(?:\s|$)/ })).toHaveTextContent('v1.5.23');
    });

    fireEvent.click(within(nav).getByRole('button', { name: /^Antigravity(?:\s|$)/ }));
    const antigravity = await screen.findByRole('region', { name: 'Antigravity 状态与安装' });
    expect(within(antigravity).getByText('PrismLab 内置目录')).toBeVisible();
    expect(antigravity).toHaveTextContent('v1.5.23');
    fireEvent.click(within(antigravity).getByText('路径与诊断详情'));
    const sources = within(antigravity).getByRole('list', { name: '完整扫描记录的入口' });
    expect(sources).toHaveTextContent('命令读取版本 1.5.23');
    expect(sources).toHaveTextContent(liveAgyPath);
    expect(antigravity).not.toHaveTextContent('.t3');
    expect(antigravity).not.toHaveTextContent('1.5.16');
  });
});
