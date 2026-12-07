import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import type { Run } from '../api';
import { configuredRun } from '../test/customizationFixtures';
import { endedRun, selection } from './testSupport';
import RunToolEvidence from './RunToolEvidence';
import type { NativeSkillsReport, ToolEvidenceAttempt } from './toolEvidenceTypes';

function attempt(overrides: Partial<ToolEvidenceAttempt> = {}): ToolEvidenceAttempt {
  return {
    attempt_id: 'opaque-attempt-one', session_id: 'opaque-session-one', runtime: 'codex', runtime_version: '0.104.0', resumed: false,
    projection: { source: 'lab_launch', lab_bridge: 'configured', external_mcp: 'inherited', skills: 'inherited', observed_at_ms: 1793606400000 },
    mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [{ name: 'research-mcp', status: 'ready', observed_at_ms: 1793606400001 }] },
    skills: null, lab_bridge_first_call: null, ...overrides,
  };
}

function openRecord() {
  const summary = screen.getByText('本次工具记录').closest('summary')!;
  fireEvent.click(summary); return summary.closest('details')!;
}

function skillsReport(overrides: Partial<Extract<NativeSkillsReport, { status: 'reported' }>> = {}): NativeSkillsReport {
  return { source: 'pi_get_commands', coverage: 'command_catalog', observed_at_ms: 1793606400002, status: 'reported', entries: [{ name: 'evidence-review', scope: 'project', origin: 'top-level' }], truncated: false, ...overrides };
}

describe('passive per-attempt tool evidence', () => {
  it('shows failed pinned discovery before expansion and distinguishes projection, input writing and unknown full loading', () => {
    const pinned: NonNullable<ToolEvidenceAttempt['pinned']> = { frozen: { snapshot_id: 'snapshot', capture_id: 'capture', scope: { project_id: 'research', conversation_id: 'team' }, resources: [{ reference: { resource_id: 'review', version: '1', kind: 'skill' }, name: '证据复核', source: 'private_user_library', requirements: ['load_instructions'], data_flow: ['package_text_to_native_and_model'] }] }, observed_at_ms: 1, report: { capture_id: 'capture', skill_catalog: 'partial', discovered_skills: [], input_written_turns: [], mcp_servers: [], full_skill_content_loaded: null } };
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ pinned, mcp: null, projection: { source: 'lab_launch', lab_bridge: 'configured', external_mcp: 'inherited', skills: 'inherited_plus_pinned', observed_at_ms: 1 } })] } })}/>);
    expect(screen.getByText('1 次启动未确认手选 Skill')).toBeVisible(); openRecord();
    const facts = screen.getByRole('region', { name: '手选资源实际接线' });
    expect(facts).toHaveTextContent('证据复核 · skill v1'); expect(facts).toHaveTextContent('目录不完整或选择缺失，已阻止输入'); expect(facts).toHaveTextContent('0 轮'); expect(facts).toHaveTextContent('完整正文加载与模型采用：未知');
    expect(screen.getByRole('region', { name: '本次投影' })).toHaveTextContent('沿用原生配置＋附加已批准资源');
  });
  it('marks bounded typed-input observations as partial without claiming a total count', () => {
    const frozen: NonNullable<ToolEvidenceAttempt['pinned']>['frozen'] = { snapshot_id: 'snapshot', capture_id: 'capture', scope: { project_id: 'research', conversation_id: 'team' }, resources: [{ reference: { resource_id: 'review', version: '1', kind: 'skill' }, name: '证据复核', source: 'private_user_library', requirements: ['load_instructions'], data_flow: ['package_text_to_native_and_model'] }] };
    const pinned: NonNullable<ToolEvidenceAttempt['pinned']> = { frozen, observed_at_ms: 1, report: { capture_id: 'capture', skill_catalog: 'discovered', discovered_skills: ['review'], input_written_turns: Array.from({ length: 256 }, (_, index) => `turn-${index}`), input_written_turns_truncated: true, mcp_servers: [], full_skill_content_loaded: null } };
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ pinned })] } })}/>); openRecord();
    expect(screen.getByRole('region', { name: '手选资源实际接线' })).toHaveTextContent('256 轮（记录已截断，仅显示前 256 轮）');
  });
  it.each([undefined, null, { attempts: [] }])('keeps legacy/empty evidence usable with no extra network request (%j)', tool_evidence => {
    const network = vi.spyOn(globalThis, 'fetch');
    render(<RunToolEvidence run={endedRun({ tool_evidence })}/>);
    expect(screen.getByText('启动记录未留存')).toBeVisible();
    expect(screen.getByText('未留存所选配置。')).not.toBeVisible();
    openRecord();
    expect(screen.getByRole('region', { name: '所选配置' })).toHaveTextContent('未留存所选配置。');
    expect(screen.getByRole('region', { name: '本次投影' })).toHaveTextContent('本次启动的投影未记录。');
    expect(screen.getByRole('region', { name: '原生报告' })).toHaveTextContent('原生 MCP：尚无报告。');
    expect(screen.getByText('原生 Skills：尚无报告。')).toBeVisible();
    expect(network).not.toHaveBeenCalled();
  });

  it('separates frozen choice, launch projection and native reports even when their values differ', () => {
    const run = configuredRun({ tool_evidence: { attempts: [attempt({ projection: { source: 'lab_launch', lab_bridge: 'configured', external_mcp: 'disabled', skills: 'disabled', observed_at_ms: null } })] } });
    render(<RunToolEvidence run={run}/>); openRecord();
    const selected = within(screen.getByRole('region', { name: '所选配置' }));
    expect(selected.getByText('来自本运行的执行快照')).toBeVisible();
    expect(selected.getAllByText('沿用原生，名称未记录')).toHaveLength(3);
    expect(selected.queryByText('research-mcp')).not.toBeInTheDocument();
    const projected = within(screen.getByRole('region', { name: '本次投影' }));
    expect(projected.getByText('Lab 启动记录')).toBeVisible(); expect(projected.getByText('Lab 工具桥')).toBeVisible(); expect(projected.getByText('已配置')).toBeVisible(); expect(projected.getAllByText('启动时不加载')).toHaveLength(2);
    const reported = within(screen.getByRole('region', { name: '原生报告' }));
    expect(reported.getByText('research-mcp')).toBeVisible(); expect(reported.getByText('就绪')).toBeVisible();
    expect(reported.getByText('仅含已报告条目，不代表完整库存；就绪不等于已调用。')).toBeVisible();
    expect(reported.getByText('尚无调用记录。')).toBeVisible();
    expect(reported.getByText('原生 Skills：尚无报告。')).toBeVisible();
    expect(reported.queryByText('启动时不加载')).not.toBeInTheDocument();
    expect(reported.queryByText('已禁用')).not.toBeInTheDocument();
  });

  it('uses a dispatch snapshot for an ordinary governed Run and never invents selected skill names', () => {
    render(<RunToolEvidence run={endedRun({ dispatch_selection: selection(), tool_evidence: { attempts: [attempt({ runtime: 'claude', mcp: null })] } })}/>); openRecord();
    const selected = within(screen.getByRole('region', { name: '所选配置' }));
    expect(selected.getByText('来自本运行的派发快照')).toBeVisible(); expect(selected.getByText('Read、Edit')).toBeVisible(); expect(selected.getAllByText('启动时不加载')).toHaveLength(2);
    expect(screen.getByText('原生 MCP：尚无报告。')).toBeVisible(); expect(screen.getByText('原生 Skills：尚无报告。')).toBeVisible();
  });

  it('keeps the execution snapshot authoritative if both frozen records are present', () => {
    render(<RunToolEvidence run={configuredRun({ dispatch_selection: selection() })}/>); openRecord();
    const selected = screen.getByRole('region', { name: '所选配置' });
    expect(selected).toHaveTextContent('来自本运行的执行快照'); expect(selected).not.toHaveTextContent('Read、Edit');
  });

  it('shows failure while collapsed, then keeps recovery observations separate from the original attempt', () => {
    const failed = attempt({ mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [{ name: 'failed-native-server', status: 'failed', observed_at_ms: null }] }, lab_bridge_first_call: { tool: 'lab_list_tasks', turn_id: 'opaque-turn-old', observed_at_ms: null } });
    const resumed = attempt({ attempt_id: 'opaque-attempt-two', session_id: 'opaque-session-two', resumed: true, projection: null, mcp: null });
    render(<RunToolEvidence run={configuredRun({ tool_evidence: { attempts: [failed, resumed] } })}/>);
    expect(screen.getByText('2 次启动 · 1 次启动报告原生 MCP 失败')).toBeVisible();
    openRecord(); expect(screen.getByRole('combobox', { name: '查看启动记录' })).toHaveValue(resumed.attempt_id);
    expect(screen.getByRole('option', { name: '第 2 次启动 · 恢复会话 · Codex' })).toBeInTheDocument();
    expect(screen.getByText('原生 MCP：尚无报告。')).toBeVisible(); expect(screen.getByText('本次启动的投影未记录。')).toBeVisible(); expect(screen.queryByText('failed-native-server')).not.toBeInTheDocument(); expect(screen.queryByText('lab_list_tasks')).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('查看启动记录'), { target: { value: failed.attempt_id } });
    expect(screen.getByText('failed-native-server')).toBeVisible(); expect(screen.getByText('失败')).toBeVisible(); expect(screen.getByText('lab_list_tasks')).toBeVisible();
    fireEvent.change(screen.getByLabelText('查看启动记录'), { target: { value: resumed.attempt_id } });
    expect(screen.queryByText('failed-native-server')).not.toBeInTheDocument(); expect(screen.queryByText('lab_list_tasks')).not.toBeInTheDocument(); expect(screen.getByText('尚无调用记录。')).toBeVisible();
  });

  it('keeps technical identities behind their disclosure and a first bridge call separate from readiness', () => {
    render(<RunToolEvidence run={configuredRun({ tool_evidence: { attempts: [attempt({ lab_bridge_first_call: { tool: 'lab_report_result', turn_id: 'opaque-turn-first', observed_at_ms: 1793606400005 } })] } })}/>);
    const details = openRecord();
    expect(screen.getByText('Lab 工具首次调用')).toBeVisible(); expect(screen.getByText('lab_report_result')).toBeVisible(); expect(screen.getByText('就绪')).toBeVisible();
    for (const id of ['opaque-attempt-one', 'opaque-session-one', 'opaque-turn-first']) expect(screen.getByText(id)).not.toBeVisible();
    expect(details.querySelector('summary')?.textContent).not.toContain('opaque-');
    fireEvent.click(screen.getByText('工具诊断详情'));
    for (const id of ['opaque-attempt-one', 'opaque-session-one', 'opaque-turn-first', 'lab_launch', 'codex_startup_status', 'reported_only']) expect(screen.getByText(id)).toBeVisible();
  });

  it('does not treat an empty native report or unknown projection values as disabled tools', () => {
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ projection: { source: 'lab_launch', lab_bridge: null, external_mcp: null, skills: null, observed_at_ms: null }, mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [] } })] } })}/>);
    expect(screen.getByText('尚未报告原生 MCP 条目')).toBeVisible(); openRecord();
    expect(within(screen.getByRole('region', { name: '本次投影' })).getAllByText('未记录')).toHaveLength(3);
    expect(screen.getByText('尚未报告原生 MCP 条目。')).toBeVisible(); expect(screen.queryByText('启动时不加载')).not.toBeInTheDocument(); expect(screen.queryByText('已禁用')).not.toBeInTheDocument();
  });

  it('reports starting and cancelled separately, and follows a new attempt only until the user selects history', () => {
    const first = attempt({ mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [{ name: 'starting-server', status: 'starting', observed_at_ms: null }, { name: 'cancelled-server', status: 'cancelled', observed_at_ms: null }] } });
    let run: Run = configuredRun({ tool_evidence: { attempts: [first] } }); const view = render(<RunToolEvidence run={run}/>); openRecord();
    expect(screen.getByText('1 启动中 · 1 已取消')).toBeVisible(); expect(screen.getByText('启动中')).toBeVisible(); expect(screen.getByText('已取消')).toBeVisible();
    const second = attempt({ attempt_id: 'attempt-two', resumed: true, mcp: null });
    run = { ...run, tool_evidence: { attempts: [first, second] } }; view.rerender(<RunToolEvidence run={run}/>);
    expect(screen.getByLabelText('查看启动记录')).toHaveValue('attempt-two');
    fireEvent.change(screen.getByLabelText('查看启动记录'), { target: { value: first.attempt_id } });
    view.rerender(<RunToolEvidence run={{ ...run, tool_evidence: { attempts: [first, second, attempt({ attempt_id: 'attempt-three', resumed: true })] } }}/>);
    expect(screen.getByLabelText('查看启动记录')).toHaveValue(first.attempt_id);
    view.rerender(<RunToolEvidence run={{ ...run, id: 'another-run' }}/>);
    expect(screen.getByLabelText('查看启动记录')).toHaveValue('attempt-two');
  });

  it('preserves explicit empty selections and does not suggest those tools were loaded', () => {
    const chosen = selection({ tools: { strategy: 'claude_fine_restricted', builtin_tools: [], external_mcp: 'disabled', skills: 'disabled', selection_supported: true } });
    render(<RunToolEvidence run={endedRun({ dispatch_selection: chosen })}/>); openRecord();
    expect(screen.getByRole('region', { name: '所选配置' })).toHaveTextContent('未启用');
    expect(screen.getByRole('region', { name: '原生报告' })).toHaveTextContent('原生 MCP：尚无报告。');
    expect(screen.getByRole('region', { name: '原生报告' })).toHaveTextContent('原生 Skills：尚无报告。');
    expect(screen.queryByText('就绪')).not.toBeInTheDocument();
  });

  it('names the Lab tool bridge consistently for Pi without inventing native MCP readiness', () => {
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ runtime: 'pi', runtime_version: 'test-version', projection: { source: 'lab_launch', lab_bridge: 'configured', external_mcp: null, skills: null, observed_at_ms: null }, mcp: null })] } })}/>); openRecord();
    const projection = screen.getByRole('region', { name: '本次投影' });
    expect(projection).toHaveTextContent('Lab 工具桥'); expect(projection).toHaveTextContent('已配置');
    expect(screen.getByText('原生 MCP：尚无报告。')).toBeVisible(); expect(screen.getByText('尚无调用记录。')).toBeVisible();
    expect(screen.queryByText('就绪')).not.toBeInTheDocument();
  });

  it('shows exact native Skill command names without changing frozen choices, projection or actual call evidence', () => {
    const network = vi.spyOn(globalThis, 'fetch');
    const skills = skillsReport({ entries: [{ name: 'evidence-review', scope: 'project', origin: 'top-level' }, { name: 'paper-reader', scope: 'user', origin: 'package' }, { name: 'session-note', scope: 'temporary', origin: null }, { name: '未知来源的名称', scope: null, origin: null }] });
    render(<RunToolEvidence run={endedRun({ dispatch_selection: selection(), tool_evidence: { attempts: [attempt({ runtime: 'pi', mcp: null, skills, projection: { source: 'lab_launch', lab_bridge: 'configured', external_mcp: null, skills: 'disabled', observed_at_ms: null } })] } })}/>);
    expect(screen.getByText('原生 Skills：列出 4 项')).toBeVisible(); openRecord();
    const native = within(screen.getByRole('group', { name: '原生列出的 Skill 命令' }));
    for (const name of ['evidence-review', 'paper-reader', 'session-note', '未知来源的名称']) expect(native.getByText(name)).toBeVisible();
    expect(native.getByText('项目 · 顶层')).toBeVisible(); expect(native.getByText('用户 · 包')).toBeVisible(); expect(native.getByText('临时')).toBeVisible();
    expect(native.getByText('Pi 原生命令目录；列出不代表已启用或本轮已读取正文、执行。')).toBeVisible();
    expect(screen.getByRole('region', { name: '所选配置' })).not.toHaveTextContent('evidence-review');
    expect(screen.getByRole('region', { name: '所选配置' })).toHaveTextContent('启动时不加载');
    expect(screen.getByRole('region', { name: '本次投影' })).toHaveTextContent('启动时不加载');
    expect(screen.getByText('尚无调用记录。')).toBeVisible(); expect(screen.queryByText('就绪')).not.toBeInTheDocument(); expect(network).not.toHaveBeenCalled();
    expect(screen.getByText('pi_get_commands')).not.toBeVisible(); expect(screen.getByText('command_catalog')).not.toBeVisible();
    fireEvent.click(screen.getByText('工具诊断详情')); expect(screen.getByText('pi_get_commands')).toBeVisible(); expect(screen.getByText('command_catalog')).toBeVisible();
  });

  it('distinguishes a successful empty catalog from no native report', () => {
    const run = endedRun({ tool_evidence: { attempts: [attempt({ runtime: 'pi', mcp: null, skills: skillsReport({ entries: [] }) })] } });
    const view = render(<RunToolEvidence run={run}/>); expect(screen.getByText('原生 Skills：列出 0 项')).toBeVisible(); openRecord();
    expect(screen.getByText('原生 Skills：命令目录未返回 Skill 命令。')).toBeVisible();
    expect(screen.queryByText('原生 Skills：尚无报告。')).not.toBeInTheDocument();
    view.rerender(<RunToolEvidence run={{ ...run, tool_evidence: { attempts: [attempt({ runtime: 'pi', mcp: null, skills: null })] } }}/>);
    expect(screen.getByText('原生 Skills：尚无报告。')).toBeVisible(); expect(screen.queryByText('原生 Skills：命令目录未返回 Skill 命令。')).not.toBeInTheDocument();
  });

  it.each([
    ['request_failed', '查询失败'], ['invalid_response', '原生回复无效'], ['timeout', '查询超时'], ['transport_unavailable', '运行时连接不可用'], ['process_exited', '查询期间进程已退出'],
  ] as const)('keeps a %s Skills report failure visible and separate from an empty or unknown catalog', (reason, message) => {
    const skills: NativeSkillsReport = { source: 'pi_get_commands', coverage: 'command_catalog', observed_at_ms: null, status: 'failed', reason };
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ runtime: 'pi', mcp: null, skills })] } })}/>);
    expect(screen.getByText('1 次启动原生 Skills 读取失败')).toBeVisible(); openRecord();
    expect(screen.getByText(`原生 Skills：${message}，未取得命令目录报告。`)).toBeVisible();
    expect(screen.queryByRole('group', { name: '原生列出的 Skill 命令' })).not.toBeInTheDocument();
    expect(screen.queryByText('原生 Skills：尚无报告。')).not.toBeInTheDocument();
    expect(screen.queryByText('原生 Skills：命令目录未返回 Skill 命令。')).not.toBeInTheDocument();
    expect(screen.getByText(reason)).not.toBeVisible(); fireEvent.click(screen.getByText('工具诊断详情')); expect(screen.getByText(reason)).toBeVisible();
  });

  it.each([{ entries: [] }, { entries: [{ name: 'retained-entry', scope: null, origin: null }] }] as const)('does not present a bounded or filtered command report as the whole catalog (%j)', ({ entries }) => {
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ runtime: 'pi', mcp: null, skills: skillsReport({ entries: [...entries], truncated: true }) })] } })}/>);
    expect(screen.getByText(`原生 Skills：部分报告 ${entries.length} 项`)).toBeVisible(); openRecord();
    expect(screen.getByText(`原生列出的 Skill 命令：${entries.length} 项（部分结果）。`)).toBeVisible();
    expect(screen.getByText('仅显示部分有效条目；列出不代表已启用或本轮已读取正文、执行。')).toBeVisible();
    expect(screen.queryByText('原生 Skills：命令目录未返回 Skill 命令。')).not.toBeInTheDocument();
  });

  it('never reuses a previous Skill catalog for a cold resume or a failed new attempt', () => {
    const original = attempt({ runtime: 'pi', mcp: null, skills: skillsReport() });
    const resumed = attempt({ attempt_id: 'resume-skills', resumed: true, runtime: 'pi', mcp: null, skills: null });
    const run = endedRun({ tool_evidence: { attempts: [original, resumed] } });
    const view = render(<RunToolEvidence run={run}/>); openRecord();
    expect(screen.getByText('原生 Skills：尚无报告。')).toBeVisible(); expect(screen.queryByText('evidence-review')).not.toBeInTheDocument();
    const failed: ToolEvidenceAttempt = { ...resumed, skills: { source: 'pi_get_commands', coverage: 'command_catalog', observed_at_ms: null, status: 'failed', reason: 'timeout' } };
    view.rerender(<RunToolEvidence run={{ ...run, tool_evidence: { attempts: [original, failed] } }}/>);
    expect(screen.getByText('原生 Skills：查询超时，未取得命令目录报告。')).toBeVisible(); expect(screen.queryByText('evidence-review')).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('查看启动记录'), { target: { value: original.attempt_id } });
    expect(screen.getByText('evidence-review')).toBeVisible(); expect(screen.queryByText('原生 Skills：查询超时，未取得命令目录报告。')).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText('查看启动记录'), { target: { value: resumed.attempt_id } });
    expect(screen.queryByText('evidence-review')).not.toBeInTheDocument(); expect(screen.getByText('原生 Skills：查询超时，未取得命令目录报告。')).toBeVisible();
  });

  it('retains separate MCP failure and Skills failure summaries when both are present', () => {
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ mcp: { source: 'codex_startup_status', coverage: 'reported_only', servers: [{ name: 'mcp-failure', status: 'failed', observed_at_ms: null }] }, skills: { source: 'pi_get_commands', coverage: 'command_catalog', observed_at_ms: null, status: 'failed', reason: 'request_failed' } })] } })}/>);
    expect(screen.getByText('1 次启动报告原生 MCP 失败 · 1 次启动原生 Skills 读取失败')).toBeVisible();
  });

  it('shows six commands first and expands only the reported entries without confusing UI folding with a truncated report', () => {
    const network = vi.spyOn(globalThis, 'fetch');
    const entries = Array.from({ length: 7 }, (_, index) => ({ name: `skill-${index + 1}`, scope: null, origin: null }));
    render(<RunToolEvidence run={endedRun({ tool_evidence: { attempts: [attempt({ runtime: 'pi', mcp: null, skills: skillsReport({ entries, truncated: true }) })] } })}/>); openRecord();
    const skills = within(screen.getByRole('group', { name: '原生列出的 Skill 命令' }));
    expect(skills.getByText('原生列出的 Skill 命令：7 项（部分结果）。')).toBeVisible();
    expect(skills.getAllByRole('listitem')).toHaveLength(6); expect(skills.queryByText('skill-7')).not.toBeInTheDocument();
    const expand = skills.getByRole('button', { name: '查看全部 7 项' }); expect(expand).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(expand); expect(skills.getAllByRole('listitem')).toHaveLength(7); expect(skills.getByText('skill-7')).toBeVisible();
    expect(skills.getByText('仅显示部分有效条目；列出不代表已启用或本轮已读取正文、执行。')).toBeVisible();
    expect(skills.getByRole('button', { name: '收起' })).toHaveAttribute('aria-expanded', 'true'); fireEvent.click(skills.getByRole('button', { name: '收起' }));
    expect(skills.getAllByRole('listitem')).toHaveLength(6); expect(network).not.toHaveBeenCalled();
  });

  it('resets local command-list expansion when switching attempts or Runs', () => {
    const entries = Array.from({ length: 8 }, (_, index) => ({ name: `command-${index + 1}`, scope: null, origin: null }));
    const first = attempt({ runtime: 'pi', mcp: null, skills: skillsReport({ entries }) });
    const second = attempt({ attempt_id: 'skills-resume', runtime: 'pi', mcp: null, resumed: true, skills: skillsReport({ entries }) });
    const run = endedRun({ tool_evidence: { attempts: [first, second] } }); const view = render(<RunToolEvidence run={run}/>); openRecord();
    fireEvent.click(screen.getByRole('button', { name: '查看全部 8 项' })); expect(screen.getByText('command-8')).toBeVisible();
    fireEvent.change(screen.getByLabelText('查看启动记录'), { target: { value: first.attempt_id } });
    expect(screen.queryByText('command-8')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '查看全部 8 项' })).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看全部 8 项' }));
    view.rerender(<RunToolEvidence run={{ ...run, id: 'another-run' }}/>);
    expect(screen.queryByText('command-8')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '查看全部 8 项' })).toBeVisible();
  });
});
