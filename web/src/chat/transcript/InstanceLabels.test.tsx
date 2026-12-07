import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { activity, feedInstances } from '../../test/feedFixtures';
import ActivityRow from './ActivityRow';
import { TranscriptProvider } from './context';
import FieldsView from './activity/FieldsView';
import { activityLine, activityTitle } from './presentation';

const dispatch = activity({ kind: 'lab_tool', tool_name: 'mcp__prismlab__lab_dispatch', summary: '复核检索实验', input: [{ label: '执行者', value: 'claude-one', hidden: false }, { label: '目标', value: '复核检索实验', hidden: false }] });
const message = activity({ kind: 'lab_tool', tool_name: 'lab_send_message', summary: 'codex-one', input: [{ label: '接收者', value: 'codex-one', hidden: false }, { label: '内容', value: 'codex-one', hidden: false }] });

describe('instance names in Lab tool records', () => {
  it('shows the executor of a dispatch by its label, with the identifier kept in the ID popover', () => {
    render(<TranscriptProvider instances={feedInstances}><ActivityRow activity={dispatch} turnState="completed"/></TranscriptProvider>);
    expect(screen.getByText('提出派工')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: /提出派工/ }));
    const executor = screen.getByText('审查实例'); expect(executor).toHaveClass('field-instance'); expect(executor).not.toHaveAttribute('title');
    expect(screen.queryByText('claude-one')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看并复制执行者 ID' }));
    expect(within(screen.getByRole('dialog', { name: '执行者 ID' })).getByText('claude-one')).toBeVisible();
  });
  it('names the recipient of a peer message in the row title and only maps instance fields', () => {
    expect(activityTitle(message, feedInstances).object).toBe('分析实例'); expect(activityTitle(message).object).toBe('执行者');
    expect(activityLine(message, 'completed', feedInstances)).toBe('发送协作消息 分析实例 · 已完成');
    render(<FieldsView fields={message.input} instances={feedInstances}/>);
    expect(screen.getByText('分析实例')).toHaveClass('field-instance');
    expect(screen.getAllByText('codex-one')).toHaveLength(1);
    expect(screen.getByText('codex-one')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '查看并复制接收者 ID' }));
    expect(within(screen.getByRole('dialog', { name: '接收者 ID' })).getByText('codex-one')).toBeVisible();
  });
  it('keeps unknown or non-Lab values verbatim', () => {
    render(<><FieldsView fields={[{ label: '执行者', value: 'removed-instance', hidden: false }]} instances={feedInstances}/><FieldsView fields={[{ label: '执行者', value: 'claude-one', hidden: false }]}/></>);
    expect(screen.getByText('removed-instance').tagName).toBe('CODE'); expect(screen.getByText('claude-one').tagName).toBe('CODE');
  });
  it('never repeats a reasoning tool name in its title', () => {
    const trace = activity({ kind: 'reasoning', tool_name: 'reasoning', summary: '' });
    expect(activityTitle(trace)).toEqual({ verb: '思考过程', object: '', mono: false });
    expect(activityTitle({ ...trace, summary: '先确认失败用例' }).object).toBe('先确认失败用例');
    expect(activityLine(trace, 'completed')).toBe('思考过程 · 已完成');
    const { container } = render(<TranscriptProvider instances={feedInstances}><ActivityRow activity={trace} turnState="completed"/></TranscriptProvider>);
    expect(screen.getByRole('button', { name: /思考过程/ })).toBeVisible();
    expect(container.querySelector('.activity-object')).toBeNull(); expect(screen.queryByText('reasoning')).not.toBeInTheDocument();
  });
  it('labels a plan revision as 更新中 / 已更新 and never as a tool outcome', () => {
    const plan = activity({ kind: 'plan', tool_name: 'TodoWrite', summary: '', plan: [{ text: '核对召回率计算', status: 'in_progress' }] });
    expect(activityLine(plan, 'running')).toBe('更新计划 0/1 项完成 · 已更新');
    expect(activityLine({ ...plan, status: 'started' }, 'running')).toBe('更新计划 0/1 项完成 · 更新中');
    expect(activityLine({ ...plan, status: 'failed' }, 'failed')).toBe('更新计划 0/1 项完成 · 已更新');
  });
});
