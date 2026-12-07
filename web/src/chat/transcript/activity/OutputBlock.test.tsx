import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../../api';
import { activity, detailOf } from '../../../test/feedFixtures';
import type { ActivityDetail, ActivitySummary } from '../../feed/types';
import { TranscriptProvider } from '../context';
import OutputBlock from './OutputBlock';

const first = activity({ id: 'command-a', rev: '1', kind: 'command', status: 'started', summary: 'npm test', output_preview: { text: '旧版末尾', total_bytes: 12000, truncated: true } });
function Subject({ value = first, load, follow = false }: { value?: ActivitySummary; load?: (id: string) => Promise<ActivityDetail>; follow?: boolean }) {
  return <TranscriptProvider instances={[]} loaders={load ? { activity: load } : undefined}><OutputBlock activity={value} follow={follow}/></TranscriptProvider>;
}
const clipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
afterEach(() => { if (clipboard) Object.defineProperty(navigator, 'clipboard', clipboard); else Reflect.deleteProperty(navigator, 'clipboard'); });

describe('tool output reading', () => {
  it('keeps a manually scrolled position as live output changes, and explicitly resumes following', () => {
    const { rerender } = render(<Subject follow/>); const output = screen.getByLabelText('工具输出');
    Object.defineProperties(output, { scrollHeight: { configurable: true, value: 2000 }, clientHeight: { configurable: true, value: 300 } });
    output.scrollTop = 100; fireEvent.scroll(output);
    rerender(<Subject follow value={{ ...first, rev: '2', output_preview: { ...first.output_preview!, text: '新输出' } }}/>);
    expect(output.scrollTop).toBe(100); expect(output).toHaveTextContent('旧版末尾'); expect(output).not.toHaveTextContent('新输出');
    expect(screen.getByText('有新输出')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '跟随最新输出' })); expect(output.scrollTop).toBe(2000);
    expect(output).toHaveTextContent('新输出');
    expect(output).toHaveFocus(); expect(screen.queryByRole('button', { name: '跟随最新输出' })).not.toBeInTheDocument();
  });
  it('does not hide a newer preview behind previously expanded output when refreshing the detail fails', async () => {
    const full = detailOf(first, { output: { head: '旧版开头', tail: '旧版末尾', total_bytes: 12000, omitted_bytes: 0, truncated: false } });
    const load = vi.fn().mockResolvedValueOnce(full).mockRejectedValueOnce(new ApiError('offline', '连接中断'));
    const { rerender } = render(<Subject load={load}/>); fireEvent.click(screen.getByRole('button', { name: '显示更多输出' }));
    await waitFor(() => expect(screen.getByLabelText('工具输出')).toHaveTextContent('旧版开头'));
    const next = { ...first, rev: '2', output_preview: { text: '新版测试失败原因', total_bytes: 15000, truncated: true } };
    rerender(<Subject value={next} load={load}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('连接中断'); expect(screen.getByLabelText('工具输出')).toHaveTextContent('新版测试失败原因');
    expect(screen.getByLabelText('工具输出')).not.toHaveTextContent('旧版开头');
    load.mockResolvedValue(detailOf(next)); fireEvent.click(screen.getByRole('button', { name: '重试读取输出' }));
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
  });
  it('replaces an old no-output result when the feed acquires output', async () => {
    const load = vi.fn().mockResolvedValueOnce(detailOf(first, { output: null })).mockReturnValueOnce(new Promise(() => {}));
    const { rerender } = render(<Subject load={load}/>); fireEvent.click(screen.getByRole('button', { name: '显示更多输出' })); await screen.findByText('无输出');
    rerender(<Subject value={{ ...first, rev: '2', output_preview: { text: '刚到达的结果', total_bytes: 100, truncated: false } }} load={load}/>);
    expect(screen.getByLabelText('工具输出')).toHaveTextContent('刚到达的结果'); expect(screen.queryByText('无输出')).not.toBeInTheDocument();
  });
  it('keeps the current preview if a detail response belongs to another activity or predates its revision', async () => {
    const load = vi.fn().mockResolvedValueOnce(detailOf(first, { id: 'other-activity', output: { head: '错误活动的正文', tail: '', total_bytes: 24, omitted_bytes: 0, truncated: false } })).mockResolvedValueOnce(detailOf(first, { rev: '0' }));
    render(<Subject load={load}/>); fireEvent.click(screen.getByRole('button', { name: '显示更多输出' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('不属于当前活动'); expect(screen.getByLabelText('工具输出')).toHaveTextContent('旧版末尾'); expect(screen.queryByText('错误活动的正文')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '重试读取输出' })); await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('早于当前记录'));
  });
  it('copies a saved head/tail excerpt with its omission marker, never as a falsely complete output', async () => {
    const write = vi.fn().mockResolvedValue(undefined); Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: write } });
    const load = vi.fn().mockResolvedValue(detailOf(first, { output: { head: '开头\n', tail: '\n结尾', total_bytes: 12000, omitted_bytes: 2048, truncated: true } }));
    render(<Subject load={load}/>); fireEvent.click(screen.getByRole('button', { name: '显示更多输出' }));
    fireEvent.click(await screen.findByRole('button', { name: '复制已保存片段' }));
    expect(write).toHaveBeenCalledWith('开头\n\n… 已省略 2.0 KB …\n\n结尾');
    await screen.findByText('已复制');
    expect(screen.queryByRole('button', { name: '复制完整输出' })).not.toBeInTheDocument();
  });
  it('does not steal focus when a late detail response arrives after the reader moved elsewhere', async () => {
    let resolve!: (value: ActivityDetail) => void; const load = vi.fn(() => new Promise<ActivityDetail>(done => { resolve = done; }));
    render(<><Subject load={load}/><button type="button">其他操作</button></>);
    screen.getByRole('button', { name: '显示更多输出' }).focus(); fireEvent.click(screen.getByRole('button', { name: '显示更多输出' }));
    screen.getByRole('button', { name: '其他操作' }).focus(); await act(async () => resolve(detailOf(first)));
    expect(screen.getByRole('button', { name: '其他操作' })).toHaveFocus();
  });
  it('keeps the paused excerpt when the command finishes and lets the reader explicitly see the final output', () => {
    const { rerender } = render(<Subject follow/>); const output = screen.getByLabelText('工具输出');
    Object.defineProperties(output, { scrollHeight: { configurable: true, value: 2000 }, clientHeight: { configurable: true, value: 300 } });
    output.scrollTop = 100; fireEvent.scroll(output);
    rerender(<Subject follow={false} value={{ ...first, rev: '2', status: 'completed', output_preview: { text: '最终输出', total_bytes: 300, truncated: false } }}/>);
    expect(output).toHaveTextContent('旧版末尾'); expect(output.scrollTop).toBe(100);
    fireEvent.click(screen.getByRole('button', { name: '查看最新输出' })); expect(output).toHaveTextContent('最终输出');
  });
});
