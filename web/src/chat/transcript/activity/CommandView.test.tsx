import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../../api';
import { activity, commandFailed, commandOk, detailOf, failedCommandDetail, feedInstances, liveCommand, lintUnresolved } from '../../../test/feedFixtures';
import type { ActivitySummary, TurnState } from '../../feed/types';
import { TranscriptProvider, type TranscriptLoaders } from '../context';
import CommandView from './CommandView';

function view(item: ActivitySummary, turnState: TurnState | null = 'completed', loaders?: TranscriptLoaders) {
  return render(<TranscriptProvider instances={feedInstances} loaders={loaders}><CommandView activity={item} turnState={turnState}/></TranscriptProvider>);
}

describe('command execution card', () => {
  it('shows the command, working directory, exit code and native duration', () => {
    view(commandOk);
    expect(screen.getByText('cargo fmt --check')).toBeVisible(); expect(screen.getByText('D:/work/demo')).toBeVisible();
    const exit = screen.getByText('exit 0');
    expect(exit).toHaveClass('exit-badge', 'ok'); expect(exit).toHaveAttribute('title', '退出码 0');
    const duration = screen.getByText('1.2s');
    expect(duration).toBeVisible(); expect(duration).toHaveAttribute('title', '耗时 1.2s（原生报告）');
    expect(screen.getByText('无输出')).toBeVisible();
  });
  it('shows only the preview tail with its total size, then loads the stored head and tail on request', async () => {
    const load = vi.fn().mockResolvedValue(failedCommandDetail); const { container } = view(commandFailed, 'completed', { activity: load });
    const exit = screen.getByText('exit 101');
    expect(exit).toHaveClass('exit-badge', 'bad'); expect(exit).toHaveAttribute('title', '退出码 101');
    expect(screen.getByText('仅显示末尾部分 · 共 51.1 KB')).toBeVisible();
    expect(screen.getByLabelText('工具输出')).toHaveTextContent('test result: FAILED'); expect(load).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '显示更多输出' }));
    await waitFor(() => expect(screen.getByText(/已省略 11.7 KB/)).toBeVisible()); expect(load).toHaveBeenCalledWith(commandFailed.id);
    const output = screen.getByLabelText('工具输出'); expect(output.textContent!.startsWith('   Compiling prismlab-web')).toBe(true); expect(output).toHaveTextContent('test result: FAILED');
    expect(screen.getByText('共 51.1 KB · 显示开头与结尾 · 已按保存上限截断')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
  });
  it('reports a failed detail read without discarding the preview', async () => {
    const load = vi.fn().mockRejectedValue(new ApiError('not_found', '活动不存在', 404)); view(commandFailed, 'completed', { activity: load });
    fireEvent.click(screen.getByRole('button', { name: '显示更多输出' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('更多输出没有载入，请重试。'); expect(screen.getByLabelText('工具输出')).toHaveTextContent('test result: FAILED');
  });
  it('omits the load control when no loader is available, and handles a stored record without output', async () => {
    const { unmount } = view(commandFailed); expect(screen.queryByRole('button', { name: '显示更多输出' })).not.toBeInTheDocument(); unmount();
    const load = vi.fn().mockResolvedValue(detailOf(commandFailed, { output: null })); view(commandFailed, 'completed', { activity: load });
    fireEvent.click(screen.getByRole('button', { name: '显示更多输出' })); expect(await screen.findByText('无输出')).toBeVisible();
  });
  it('explains that Claude Code gives no live output, while Codex output simply has not arrived', () => {
    const { rerender } = view(activity({ kind: 'command', instance_id: 'claude-one', summary: 'pytest', status: 'started' }), 'running');
    expect(screen.getByText('原生不提供实时输出，结束后显示结果')).toBeVisible();
    rerender(<TranscriptProvider instances={feedInstances}><CommandView activity={activity({ kind: 'command', summary: 'cargo build', status: 'started' })} turnState="running"/></TranscriptProvider>);
    expect(screen.getByText('等待输出…')).toBeVisible();
  });
  it('streams a live command preview and does not invent an exit code', () => {
    view(liveCommand, 'running'); expect(screen.getByLabelText('工具输出')).toHaveTextContent('Compiling prismlab-web');
    expect(screen.queryByText(/退出码|exit /)).not.toBeInTheDocument();
  });
  it('marks a missing exit code on finished commands and missing output on unresolved ones', () => {
    const { rerender } = view(activity({ kind: 'command', summary: 'ls', exit_code: null })); expect(screen.getByText('退出码未报告')).toBeVisible();
    rerender(<TranscriptProvider instances={feedInstances}><CommandView activity={lintUnresolved} turnState="completed"/></TranscriptProvider>);
    expect(screen.getByText('未收到输出')).toBeVisible(); expect(screen.queryByText('退出码未报告')).not.toBeInTheDocument();
  });
  it('lists extra whitelisted fields but never a hidden value', () => {
    view(activity({ kind: 'command', summary: 'deploy', input: [{ label: '命令', value: 'deploy', hidden: false }, { label: '环境变量', value: null, hidden: true }, { label: '超时', value: '600s', hidden: false }] }));
    expect(screen.getByText('环境变量')).toBeVisible(); expect(screen.getByText('已隐藏')).toBeVisible(); expect(screen.getByText('600s')).toBeVisible();
    expect(screen.getAllByText('deploy')).toHaveLength(1);
  });
  it('shows a placeholder when the command text itself is not displayable', () => {
    view(activity({ kind: 'command', summary: '', input: [] })); expect(screen.getByText('命令未展示')).toBeVisible();
  });
  it('uses the full safe command field instead of the shortened row summary', async () => {
    const command = 'python evaluate.py --datasets ' + 'held-out-a,held-out-b,'.repeat(20);
    const { container } = view(activity({ kind: 'command', summary: 'python evaluate.py --datasets…', input: [{ label: '命令', value: command, hidden: false }] }));
    expect(container.querySelector('.terminal-line code')?.textContent).toBe(command);
    expect(screen.queryByText('python evaluate.py --datasets…')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '复制命令' })).toBeVisible();
    expect(screen.queryByText('命令', { selector: 'dt' })).not.toBeInTheDocument();
  });
  it('offers no copy action for a hidden command field', () => {
    view(activity({ kind: 'command', summary: '已隐藏', input: [{ label: '命令', value: null, hidden: true }] }));
    expect(screen.getByText('命令未展示')).toBeVisible(); expect(screen.queryByRole('button', { name: '复制命令' })).not.toBeInTheDocument();
    expect(screen.getByText('已隐藏')).toBeVisible();
  });
});
