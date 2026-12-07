import { useState } from 'react';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { PI_MODES, runtimeCatalog, runtimeOption, STEP_BLOCKED } from '../test/chatFixtures';
import { catalog as installationCatalog } from '../test/agentConfigFixtures';
import RuntimePicker, { blockedGroups, launchChip, RuntimeFacts, selectable, useRuntimeOptions } from './RuntimePicker';
import type { RuntimeOption } from './types';

function option(runtime: string) { return runtimeCatalog.items.find(item => item.runtime === runtime)!; }

function Harness({ api, role, onFailure = vi.fn(), initial = 'codex' }: { api: ApiClient; role?: 'coordinator'; onFailure?: (error: ApiError) => void; initial?: string }) {
  const runtimes = useRuntimeOptions(api, onFailure); const [value, setValue] = useState(initial);
  return <RuntimePicker options={runtimes.options} value={value} onChange={setValue} role={role} error={runtimes.error} loading={runtimes.loading} onReload={() => void runtimes.reload()}/>;
}

describe('runtime choice from the Agent catalog', () => {
  it('offers detection again before a runtime is selected and keeps the empty state distinct from a failed read', () => {
    const reload = vi.fn();
    const missing = runtimeCatalog.items.map(item => ({ ...item, detection: { ...item.detection, status: 'missing' as const, count: 0 } }));
    const { rerender } = render(<RuntimePicker options={missing} value="" onChange={vi.fn()} onReload={reload}/>);
    expect(screen.getByText('未检测到已就绪的 Agent。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '重新检测' })); expect(reload).toHaveBeenCalledTimes(1);
    rerender(<RuntimePicker options={missing} value="" onChange={vi.fn()} onReload={reload} loading/>);
    expect(screen.getByRole('button', { name: '重新检测' })).toBeDisabled();
    rerender(<RuntimePicker options={missing} value="" onChange={vi.fn()} onReload={reload} error="服务暂不可读"/>);
    expect(screen.queryByText('未检测到已就绪的 Agent。')).not.toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent('读取 Agent 目录失败');
  });
  it('shows a loading state until the catalog is listed, then asks for a runtime instead of preselecting one', async () => {
    const api = new ApiClient('key'); let list: (value: typeof runtimeCatalog) => void = () => undefined;
    const read = vi.spyOn(api, 'agentRuntimes').mockReturnValueOnce(new Promise(resolve => { list = resolve; }));
    render(<Harness api={api} initial="" onFailure={vi.fn()}/>);
    // No partial list (such as only the dedicated runtimes) while loading, and nothing can be chosen.
    expect(screen.getByRole('button', { name: '重新检测' })).toBeDisabled();
    expect(screen.queryByRole('radiogroup')).not.toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('正在读取 Agent 目录与检测结果…');
    list(runtimeCatalog);
    const group = await screen.findByRole('radiogroup', { name: '本机已就绪' });
    expect(within(group).getAllByRole('radio').every(radio => radio.getAttribute('aria-checked') === 'false')).toBe(true);
    expect(screen.queryByRole('status')).not.toBeInTheDocument(); expect(screen.queryByRole('region')).not.toBeInTheDocument();
    fireEvent.click(within(group).getByRole('radio', { name: /^Pi/ }));
    expect(within(group).getByRole('radio', { name: /^Pi/ })).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByRole('region', { name: 'Pi 的能力与检测结果' })).toBeVisible();
    // A reload keeps the listed entries and the choice instead of emptying the list again.
    read.mockReturnValueOnce(new Promise(resolve => { list = resolve; }));
    fireEvent.click(screen.getAllByRole('button', { name: '重新检测' })[0]);
    expect(screen.getByRole('radiogroup', { name: '本机已就绪' })).toBeVisible();
    expect(screen.getByRole('radio', { name: /^Pi/ })).toHaveAttribute('aria-checked', 'true');
    list(runtimeCatalog); await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
  });
  it('puts usable detected Agents first, folds others, and disables what cannot be chosen for the role', async () => {
    const api = new ApiClient('key'); vi.spyOn(api, 'agentRuntimes').mockResolvedValue(runtimeCatalog);
    render(<Harness api={api} role="coordinator"/>);
    const readyGroup = await screen.findByRole('radiogroup', { name: '本机已就绪' });
    expect(within(readyGroup).getAllByRole('radio').map(item => item.querySelector('strong')?.textContent)).toEqual(['Claude Code', 'Codex CLI', 'OpenCode', 'Pi']);
    expect(within(readyGroup).queryByRole('radio', { name: /Step Code/ })).not.toBeInTheDocument();
    expect(within(readyGroup).getByRole('radio', { name: /^OpenCode/ })).toBeEnabled();
    expect(within(readyGroup).getByRole('radio', { name: /^Pi/ })).toBeEnabled();
    // Unrelated / unready entries sit inside a counted disclosure instead of occupying the ready selection path.
    expect(screen.getByText('未就绪 / 未安装 (2)')).toBeVisible();
    expect(screen.getByRole('list', { name: '未就绪或未安装的 Agent' })).not.toBeVisible();
    fireEvent.click(screen.getByText('未就绪 / 未安装 (2)'));
    const unreadyList = screen.getByRole('list', { name: '未就绪或未安装的 Agent' });
    expect(within(unreadyList).getByRole('button', { name: /Tools-less ACP.*仅执行者/ })).toBeDisabled();
    expect(within(unreadyList).getByRole('button', { name: /Step Code.*暂不可用/ })).toBeDisabled();
    fireEvent.click(within(readyGroup).getByRole('radio', { name: /^OpenCode/ }));
    const facts = screen.getByRole('region', { name: 'OpenCode 的能力与检测结果' });
    expect(within(facts).getByText('实验性 · 未实测')).not.toBeVisible(); expect(within(facts).getByText(/1\.20\.0（包元数据）/)).not.toBeVisible();
    expect(within(facts).getByText('自动模式')).not.toBeVisible(); fireEvent.click(within(facts).getByText('兼容性与版本'));
    expect(within(facts).getByText('实验性 · 未实测')).toBeVisible();
    expect(within(facts).getByText(/1\.20\.0（包元数据）/)).toBeVisible();
    expect(within(facts).getByText('自动模式')).toBeVisible(); expect(within(facts).getByText('主控或执行者')).toBeVisible(); expect(within(facts).getByText('精确恢复已登记会话')).toBeVisible();
    // Recorded capability evidence for another version is flagged, never claimed for this one.
    const resume = within(facts).getByText('精确恢复').closest('li')!; expect(resume).toHaveClass('supported'); expect(resume).toHaveTextContent('支持 · 未在此版本验证'); expect(resume).toHaveAttribute('title', '实测证据版本：1.19.3');
    expect(within(facts).getByText('执行前审批').closest('li')).toHaveTextContent('未知'); expect(within(facts).getByText(/精细模式阻断，不降级为自动执行/)).toBeVisible();
    // Pi (pi-rpc) is choosable as coordinator in Automatic mode, marked experimental, with its own mode reasons.
    fireEvent.click(within(readyGroup).getByRole('radio', { name: /^Pi/ }));
    const pi = screen.getByRole('region', { name: 'Pi 的能力与检测结果' });
    expect(within(pi).getByText('实验性 · 未实测')).not.toBeVisible(); expect(within(pi).getByText(/1\.3\.0（包元数据）/)).not.toBeVisible();
    expect(within(pi).getByText('自动模式')).not.toBeVisible(); fireEvent.click(within(pi).getByText('兼容性与版本'));
    expect(within(pi).getByText('实验性 · 未实测')).toBeVisible();
    expect(within(pi).getByText(/1\.3\.0（包元数据）/)).toBeVisible();
    expect(within(pi).getByText('自动模式')).toBeVisible(); expect(within(pi).getByText('主控或执行者')).toBeVisible(); expect(within(pi).getByText('精确恢复已登记会话')).toBeVisible();
    expect(within(pi).getByText(PI_MODES)).toBeVisible();
  });
  it('explains executor-only, non-resumable and missing entries and keeps an unknown stored value visible', () => {
    const { rerender } = render(<RuntimePicker options={runtimeCatalog.items} value="tools-less" onChange={vi.fn()}/>);
    fireEvent.click(screen.getByText('未就绪 / 未安装 (2)'));
    const unreadyList = screen.getByRole('list', { name: '未就绪或未安装的 Agent' });
    expect(within(unreadyList).getByRole('button', { name: /Tools-less ACP.*未安装/ })).toBeEnabled();
    expect(screen.getByText('自定义条目')).not.toBeVisible();
    expect(within(screen.getByRole('region')).getByText(/未在 PATH 与目录声明的位置找到/)).toBeVisible(); fireEvent.click(screen.getByText('兼容性与版本'));
    expect(screen.getByText('自定义条目')).toBeVisible();
    expect(screen.getByText('仅执行者（无 Lab 工具注入）')).toBeVisible(); expect(screen.getByText(/不能精确恢复：中断或重启需你确认新建会话/)).toBeVisible();
    expect(within(screen.getByRole('region')).getByText(/未在 PATH 与目录声明的位置找到/)).toBeVisible();
    rerender(<RuntimePicker options={runtimeCatalog.items} value="retired-agent" onChange={vi.fn()}/>);
    expect(screen.getAllByRole('radio').every(radio => radio.getAttribute('aria-checked') === 'false')).toBe(true);
    expect(screen.queryByRole('region')).not.toBeInTheDocument();
    rerender(<RuntimePicker options={runtimeCatalog.items} value="stepcode" onChange={vi.fn()}/>);
    expect(within(screen.getByRole('region')).getByText(STEP_BLOCKED)).toBeVisible(); fireEvent.click(screen.getByText('兼容性与版本'));
    expect(within(screen.getByRole('region')).getByText('暂不可用')).toBeVisible(); expect(screen.getByText('无')).toBeVisible();
  });
  it('keeps the dedicated runtimes choosable when the catalog cannot be read, and reloads on request', async () => {
    const api = new ApiClient('key'); const failure = new ApiError('network_error', '目录暂不可读'); const onFailure = vi.fn();
    const read = vi.spyOn(api, 'agentRuntimes').mockRejectedValueOnce(failure).mockResolvedValueOnce(runtimeCatalog);
    render(<Harness api={api} onFailure={onFailure}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('读取 Agent 目录失败，请重试。'); expect(onFailure).toHaveBeenCalledWith(failure);
    const unreadyList = screen.getByRole('list', { name: '未就绪或未安装的 Agent' });
    expect(unreadyList).toBeVisible();
    expect(within(unreadyList).getAllByRole('listitem').map(item => item.querySelector('strong')?.textContent)).toEqual(['Codex', 'Claude Code']);
    expect(within(unreadyList).getByRole('button', { name: /Codex/ })).toBeEnabled();
    expect(within(unreadyList).getByRole('button', { name: /Claude Code/ })).toBeEnabled();
    expect(screen.getAllByText('Agent 目录暂不可读，检测结果未知。').length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument()); expect(read).toHaveBeenCalledTimes(2);
    expect(screen.getByRole('radiogroup', { name: '本机已就绪' })).toBeVisible();
    fireEvent.click(screen.getAllByRole('button', { name: '重新检测' })[0]); await waitFor(() => expect(read).toHaveBeenCalledTimes(3));
  });
  it('groups blocked entries that share a reason and lists nothing when every entry can launch', () => {
    const blocked = (runtime: string, display_name: string, reason: string) => runtimeOption({ runtime, display_name, launch: { state: 'blocked', verified: false, code: 'catalog_pi_extension_unverified', reason } });
    const unverified = '没有扩展接口的源码证据。';
    expect(blockedGroups([blocked('stepcode', 'Step Code', unverified), option('opencode'), blocked('custom-pi', 'Custom Pi', unverified), blocked('agy', 'Antigravity CLI', '尚无控制协议。')]))
      .toEqual([[unverified, ['Step Code', 'Custom Pi']], ['尚无控制协议。', ['Antigravity CLI']]]);
    render(<RuntimePicker options={[option('codex'), option('opencode')]} value="codex" onChange={vi.fn()}/>);
    expect(screen.queryByRole('list', { name: '未就绪或未安装的 Agent' })).not.toBeInTheDocument();
  });
  it('offers detected, role-eligible choices in the ready radiogroup and folds ineligible entries below', () => {
    const onChange = vi.fn();
    const custom = runtimeOption({ runtime: 'research-local', display_name: 'Research Local Agent', custom: true });
    const options = [...runtimeCatalog.items, custom];
    const { rerender } = render(<RuntimePicker options={options} value="" onChange={onChange} role="coordinator"/>);
    const readyGroup = screen.getByRole('radiogroup', { name: '本机已就绪' });
    expect(within(readyGroup).getAllByRole('radio')).toHaveLength(5);
    expect(within(readyGroup).getByRole('radio', { name: /Codex CLI.*已就绪/ })).toBeEnabled();
    expect(within(readyGroup).queryByRole('radio', { name: /Step Code|Tools-less/ })).not.toBeInTheDocument();
    const experimentalChoice = within(readyGroup).getByRole('radio', { name: /Research Local Agent.*已就绪.*实验性/ });
    fireEvent.click(experimentalChoice);
    expect(onChange).toHaveBeenCalledWith('research-local');
    fireEvent.click(screen.getByText('未就绪 / 未安装 (2)'));
    expect(within(screen.getByRole('list', { name: '未就绪或未安装的 Agent' })).getByRole('button', { name: /Tools-less ACP.*仅执行者/ })).toBeDisabled();
    rerender(<RuntimePicker options={options} value="research-local" onChange={onChange} role="coordinator"/>);
    expect(within(readyGroup).getByRole('radio', { name: /Research Local Agent/ })).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(within(readyGroup).getByRole('radio', { name: /^Pi/ })); expect(onChange).toHaveBeenLastCalledWith('pi');
    rerender(<RuntimePicker options={[custom]} value="" onChange={onChange} disabled/>);
    expect(screen.getByRole('radio', { name: /Research Local Agent/ })).toBeDisabled();
    rerender(<RuntimePicker options={[custom]} value="research-local" onChange={onChange} disabled/>);
    expect(screen.getByRole('radio', { name: /Research Local Agent/ })).toBeDisabled();
  });
  it('keeps every detected runtime directly selectable in a large local installation', () => {
    const onChange = vi.fn();
    const options = Array.from({ length: 15 }, (_, index) => runtimeOption({ runtime: `local-${index}`, display_name: `Local ${index}` }));
    render(<RuntimePicker options={options} value="" onChange={onChange}/>);
    const readyGroup = screen.getByRole('radiogroup', { name: '本机已就绪' });
    expect(within(readyGroup).getAllByRole('radio')).toHaveLength(15);
    fireEvent.click(within(readyGroup).getByRole('radio', { name: /^Local 14/ }));
    expect(onChange).toHaveBeenCalledWith('local-14');
  });
  it('counts unavailable Agents in the disclosure and keeps the selected blocker immediately visible', () => {
    const second = { ...option('stepcode'), runtime: 'second-blocked', display_name: 'Second Agent' };
    const third = runtimeOption({ runtime: 'third-blocked', display_name: 'Third Agent', launch: { state: 'blocked', verified: false, code: null, reason: '没有控制协议。' } });
    const options = [option('codex'), option('stepcode'), second, third];
    const { rerender } = render(<RuntimePicker options={options} value="codex" onChange={vi.fn()}/>);
    expect(screen.getByText('未就绪 / 未安装 (3)')).toBeVisible();
    expect(screen.getByRole('list', { name: '未就绪或未安装的 Agent' })).not.toBeVisible();
    fireEvent.click(screen.getByText('未就绪 / 未安装 (3)'));
    expect(within(screen.getByRole('list', { name: '未就绪或未安装的 Agent' })).getAllByRole('listitem')).toHaveLength(3);
    fireEvent.click(screen.getByText('未就绪 / 未安装 (3)'));
    rerender(<RuntimePicker options={options} value="stepcode" onChange={vi.fn()}/>);
    expect(screen.getByText('未就绪 / 未安装 (3)')).toBeVisible();
    expect(within(screen.getByRole('region', { name: 'Step Code 的能力与检测结果' })).getByText(STEP_BLOCKED)).toBeVisible();
    expect(screen.getByRole('list', { name: '未就绪或未安装的 Agent' })).not.toBeVisible();
  });
  it('names launch states and reports a multi-entry detection without a probed version', () => {
    expect(launchChip(option('claude'))).toEqual({ label: '专用适配器', tone: 'green' }); expect(launchChip(option('stepcode'))).toEqual({ label: '不可启动', tone: 'muted' });
    expect(launchChip(option('pi'))).toEqual({ label: '实验性 · 未实测', tone: 'amber' });
    expect(launchChip(runtimeOption({ runtime: 'verified', display_name: 'V', launch: { state: 'launchable', verified: true, code: null, reason: '' } }))).toEqual({ label: '可启动', tone: 'teal' });
    expect(selectable(option('stepcode'))).toBe(false); expect(selectable(option('pi'), 'coordinator')).toBe(true); expect(selectable(option('tools-less'))).toBe(true); expect(selectable(option('tools-less'), 'coordinator')).toBe(false);
    const several: RuntimeOption = runtimeOption({ runtime: 'kimi', display_name: 'Kimi Code', detection: { status: 'found', count: 2, version: null, version_source: null, code: null, reason: null } });
    render(<RuntimeFacts option={several}/>);
    expect(screen.getByText('首个入口版本未读取')).not.toBeVisible();
    fireEvent.click(screen.getByText('兼容性与版本'));
    expect(screen.getByText('首个入口版本未读取')).toBeVisible(); expect(screen.getByText('精确恢复').closest('li')).toHaveTextContent('支持 · 未在此版本验证');
    const unverifiedEntry = runtimeOption({ runtime: 'droid', display_name: 'Droid', detection: { status: 'unusable', count: 0, version: null, version_source: null, code: 'catalog_powershell_shim_only', reason: '只找到 PowerShell 垫片（.ps1）。' } });
    const { container } = render(<RuntimePicker options={[unverifiedEntry]} value="droid" onChange={vi.fn()}/>);
    expect(within(container).getByRole('button', { name: /Droid.*入口不可用/ })).toBeEnabled();
    expect(within(container).getAllByText('只找到 PowerShell 垫片（.ps1）。').length).toBeGreaterThan(0);
  });
  it('shows a found entry with an unknown version as unprobed rather than verified', () => {
    const unknown = runtimeOption({ runtime: 'hermes', display_name: 'Hermes Agent', capabilities: [{ key: 'structured_events', label: '结构化事件', status: 'supported', verified: true, versions: ['0.15.1'], version_verified: null }] });
    render(<RuntimeFacts option={unknown}/>);
    expect(screen.getByText('结构化事件').closest('li')).toHaveTextContent('支持 · 版本未探测');
  });
  it('distinguishes a supported declaration from real verification without changing selectable modes', () => {
    const declared = runtimeOption({ runtime: 'pi', display_name: 'Pi', capabilities: [
      { key: 'coordinator', label: '主控', status: 'supported', verified: false, versions: [], version_verified: false },
      { key: 'worker', label: '执行者', status: 'unsupported', verified: true, versions: ['1.0.0'], version_verified: true },
      { key: 'structured_events', label: '结构化事件', status: 'unknown', verified: false, versions: [], version_verified: false },
    ] });
    render(<RuntimePicker options={[declared]} value="pi" onChange={vi.fn()}/>);
    const coordinator = screen.getByText('主控').closest('li')!;
    expect(coordinator).toHaveTextContent('声明支持 · 未实测'); expect(coordinator).toHaveClass('declared'); expect(coordinator).not.toHaveClass('supported');
    expect(coordinator).not.toHaveTextContent('未在此版本验证'); expect(coordinator).toHaveAttribute('title', '暂无真实运行验证记录');
    expect(screen.getByText('执行者').closest('li')).toHaveTextContent('不支持');
    expect(screen.getByText('结构化事件').closest('li')).toHaveTextContent('未知');
    expect(screen.getByRole('radio', { name: /^Pi/ })).toBeEnabled(); expect(selectable(declared, 'coordinator')).toBe(true);
  });
  it('states how Automatic mode avoids per-call prompts and omits it for an entry that cannot start', () => {
    const cases: [RuntimeOption['automatic_approval'], string | null][] = [
      [{ state: 'native_bypass', label: '自动模式 · 原生免审批' }, '自动模式 · 原生免审批'],
      [{ state: 'lab_approves_requests', label: '自动模式 · 无原生免审批参数，Lab 自动批准原生请求' }, '自动模式 · 无原生免审批参数，Lab 自动批准原生请求'],
      [{ state: 'no_approval_requests', label: '自动模式 · 协议无审批请求' }, '自动模式 · 协议无审批请求'],
      [{ state: 'unavailable', label: '不可启动' }, null],
      [undefined, null],
    ];
    for (const [automatic_approval, shown] of cases) {
      const view = render(<RuntimeFacts option={{ ...option('opencode'), automatic_approval }}/>);
      const facts = screen.getByRole('region', { name: 'OpenCode 的能力与检测结果' });
      if (shown) expect(within(facts).getByText('自动模式审批').nextElementSibling).toHaveTextContent(shown);
      else expect(within(facts).queryByText('自动模式审批')).not.toBeInTheDocument();
      view.unmount();
    }
  });
  it('derives the live install dialog option across rechecks and closes cleanly when removed', async () => {
    const api = new ApiClient('key');
    vi.spyOn(api, 'agentCatalog').mockResolvedValue(installationCatalog());
    vi.spyOn(api, 'agentRuntimeLogin').mockResolvedValue({ items: [] });
    const missing = runtimeCatalog.items.map(item => item.runtime === 'codex'
      ? { ...item, detection: { ...item.detection, status: 'missing' as const, count: 0, reason: '未找到 Codex CLI。' } }
      : item);
    const { rerender } = render(<RuntimePicker api={api} options={missing} value="codex" onChange={vi.fn()} onReload={vi.fn()}/>);
    const facts = screen.getByRole('region', { name: 'Codex CLI 的能力与检测结果' });
    fireEvent.click(within(facts).getByRole('button', { name: '安装命令' }));
    const dialog = await screen.findByRole('dialog', { name: 'Codex CLI · 安装指引' });
    await within(dialog).findByLabelText('安装指引平台');
    expect(within(dialog).getByText('尚未确认可用入口')).toBeVisible();
    expect(within(dialog).getByRole('button', { name: '返回配置' })).toBeVisible();

    rerender(<RuntimePicker api={api} options={runtimeCatalog.items} value="codex" onChange={vi.fn()} onReload={vi.fn()}/>);
    expect(within(dialog).getByText('已检测到入口')).toBeVisible();
    expect(within(dialog).getByRole('button', { name: '继续配置' })).toBeVisible();

    const withoutCodex = runtimeCatalog.items.filter(item => item.runtime !== 'codex');
    rerender(<RuntimePicker api={api} options={withoutCodex} value="codex" onChange={vi.fn()} onReload={vi.fn()}/>);
    expect(screen.queryByRole('dialog', { name: 'Codex CLI · 安装指引' })).not.toBeInTheDocument();

    rerender(<RuntimePicker api={api} options={runtimeCatalog.items} value="codex" onChange={vi.fn()} onReload={vi.fn()}/>);
    expect(screen.queryByRole('dialog', { name: 'Codex CLI · 安装指引' })).not.toBeInTheDocument();
  });
});
