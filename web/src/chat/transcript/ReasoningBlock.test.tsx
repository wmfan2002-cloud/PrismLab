import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../api';
import { activity, detailOf, feedInstances } from '../../test/feedFixtures';
import type { ActivitySummary, TurnState } from '../feed/types';
import { TranscriptProvider, type TranscriptLoaders } from './context';
import ReasoningBlock from './ReasoningBlock';

const thinking = activity({ id: 'act:turn-c1:reasoning', kind: 'reasoning', tool_name: 'reasoning', summary: '', input: [], output_preview: { text: '先确认失败用例，再看召回率', total_bytes: 39, truncated: false } });
const long = { ...thinking, output_preview: { text: '……最后一段推理摘要', total_bytes: 30000, truncated: true } };
const empty = { ...thinking, output_preview: null };
function view(item: ActivitySummary = thinking, turnState: TurnState | null = 'completed', loaders?: TranscriptLoaders) {
  return render(<TranscriptProvider instances={feedInstances} loaders={loaders}><ReasoningBlock activity={item} turnState={turnState}/></TranscriptProvider>);
}
const toggle = () => screen.getByRole('button', { name: /已思考|思考中/ });

describe('reasoning block', () => {
  it('is collapsed by default with a duration hint, latest-line preview and no status for a finished item', () => {
    const { container } = view();
    expect(toggle()).toHaveAttribute('aria-expanded', 'false'); expect(toggle()).not.toHaveAttribute('aria-controls');
    expect(container.querySelector('.reasoning-text')).toBeNull();
    expect(screen.getByText('已思考 200ms')).toBeVisible();
    expect(container.querySelector('.reasoning-preview')).toHaveTextContent('先确认失败用例，再看召回率');
    expect(container.querySelector('.activity-status')).toBeNull();
  });
  it('opens and closes from the keyboard and links the panel', async () => {
    const user = userEvent.setup(); const { container } = view();
    await user.tab(); expect(toggle()).toHaveFocus();
    await user.keyboard('{Enter}'); expect(toggle()).toHaveAttribute('aria-expanded', 'true');
    const panel = document.getElementById(toggle().getAttribute('aria-controls')!)!; expect(panel).toHaveTextContent('先确认失败用例，再看召回率');
    expect(container.querySelector('.reasoning-preview')).toBeNull();
    await user.keyboard(' '); expect(toggle()).toHaveAttribute('aria-expanded', 'false'); expect(container.querySelector('.reasoning-text')).toBeNull();
  });
  it('says "思考中" in text, stays collapsed by default while streaming, and expands on click', () => {
    const live = { ...thinking, status: 'started' };
    const { container, rerender } = view(live, 'running');
    expect(container.querySelector('.reasoning-label')).toHaveTextContent(/^思考中/);
    expect(container.querySelector('.reasoning-block')).toHaveClass('tone-running');
    expect(toggle()).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelector('.reasoning-text')).toBeNull();
    expect(container.querySelector('.reasoning-preview')).toHaveTextContent('先确认失败用例，再看召回率');
    fireEvent.click(toggle());
    expect(toggle()).toHaveAttribute('aria-expanded', 'true');
    expect(container.querySelector('.reasoning-text')).toHaveTextContent('先确认失败用例，再看召回率');
    rerender(<TranscriptProvider instances={feedInstances}><ReasoningBlock activity={live} turnState="accepted"/></TranscriptProvider>);
    expect(container.querySelector('.reasoning-label')).toHaveTextContent(/^已思考/);
    expect(container.querySelector('.activity-status')).toBeNull(); expect(container.querySelector('.reasoning-block')).not.toHaveClass('tone-running');
  });
  it.each<[string, TurnState | null]>([
    ['completed', 'completed'], ['failed', 'failed'], ['unresolved', 'completed'], ['declined', 'completed'], ['output_only', 'running'], ['future_state', 'running'],
  ])('never reuses tool status wording for a %s trace', (status) => {
    const { container } = view({ ...thinking, status }, 'running');
    expect(container.querySelector('.activity-status')).toBeNull();
    expect(container.querySelector('.reasoning-block')).not.toHaveClass('tone-running');
    for (const wording of ['失败', '轮次已结束，未收到结果', '已拒绝，未执行', '运行中', '状态未知']) expect(screen.queryByText(wording)).not.toBeInTheDocument();
  });
  it('loads the stored full text of a truncated preview on request', async () => {
    const activityLoader = vi.fn().mockResolvedValue(detailOf(long, { details: [{ id: 'r1', kind: 'reasoning', file_path: null, bytes: 30000, truncated: false }] }));
    const detail = vi.fn().mockResolvedValue({ id: 'r1', kind: 'reasoning', file_path: null, text: '完整推理：先确认失败用例。', truncated: false });
    view(long, 'completed', { activity: activityLoader, detail });
    expect(screen.getByText('已思考 200ms')).toBeVisible(); fireEvent.click(toggle());
    expect(activityLoader).not.toHaveBeenCalled(); fireEvent.click(screen.getByRole('button', { name: '显示已保存的内容' }));
    expect(await screen.findByText('完整推理：先确认失败用例。')).toBeVisible(); expect(detail).toHaveBeenCalledWith(long.id, 'r1');
    expect(screen.queryByRole('button', { name: '显示已保存的内容' })).not.toBeInTheDocument();
    expect(screen.queryByText('内容过长，已省略中间部分')).not.toBeInTheDocument();
  });
  it('admits that even the stored text was cut in the middle', async () => {
    const activityLoader = vi.fn().mockResolvedValue(detailOf(long, { details: [{ id: 'r1', kind: 'reasoning', file_path: null, bytes: 30000, truncated: true }] }));
    const detail = vi.fn().mockResolvedValue({ id: 'r1', kind: 'reasoning', file_path: null, text: '开头……结尾', truncated: true });
    view(long, 'completed', { activity: activityLoader, detail });
    fireEvent.click(toggle()); fireEvent.click(screen.getByRole('button', { name: '显示已保存的内容' }));
    expect(await screen.findByText('开头……结尾')).toBeVisible();
    expect(screen.getByText('内容过长，已省略中间部分')).toBeVisible();
  });
  it('says when no full text was saved, and reports a failed read', async () => {
    const { unmount } = view(long, 'completed', { activity: vi.fn().mockResolvedValue(detailOf(long)), detail: vi.fn() });
    fireEvent.click(toggle()); fireEvent.click(screen.getByRole('button', { name: '显示已保存的内容' }));
    expect(await screen.findByText('未保存完整内容')).toBeVisible(); expect(screen.getByText('……最后一段推理摘要')).toBeVisible(); unmount();
    view(long, 'completed', { activity: vi.fn().mockRejectedValue(new ApiError('not_found', '活动不存在', 404)), detail: vi.fn() });
    fireEvent.click(toggle()); fireEvent.click(screen.getByRole('button', { name: '显示已保存的内容' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('完整内容没有载入，请重试。');
  });
  it('does not offer a full read without loaders and admits an empty preview', () => {
    const { unmount } = view(long); fireEvent.click(toggle()); expect(screen.queryByRole('button', { name: '显示已保存的内容' })).not.toBeInTheDocument(); unmount();
    view(empty); fireEvent.click(toggle()); expect(screen.getByText('没有可显示的思考内容')).toBeVisible();
  });
  it('uses the latest preview and exposes retry if an expanded saved trace cannot refresh', async () => {
    const activityLoader = vi.fn().mockResolvedValue(detailOf(long, { details: [{ id: 'r1', kind: 'reasoning', file_path: null, bytes: 30000, truncated: false }] }));
    const detail = vi.fn().mockResolvedValueOnce({ id: 'r1', kind: 'reasoning', file_path: null, text: '上次已读取的内容', truncated: false }).mockRejectedValueOnce(new ApiError('offline', '读取中断'));
    const { rerender } = view(long, 'running', { activity: activityLoader, detail });
    fireEvent.click(toggle()); fireEvent.click(screen.getByRole('button', { name: '显示已保存的内容' })); await screen.findByText('上次已读取的内容');
    const next = { ...long, rev: '2', output_preview: { ...long.output_preview!, text: '新到达的可读片段' } };
    rerender(<TranscriptProvider instances={feedInstances} loaders={{ activity: activityLoader, detail }}><ReasoningBlock activity={next} turnState="running"/></TranscriptProvider>);
    expect(await screen.findByRole('alert')).toHaveTextContent('读取中断'); expect(screen.queryByText('上次已读取的内容')).not.toBeInTheDocument(); expect(screen.getByText('新到达的可读片段')).toBeVisible();
    detail.mockResolvedValue({ id: 'r1', kind: 'reasoning', file_path: null, text: '新版已保存内容', truncated: false });
    fireEvent.click(screen.getByRole('button', { name: '重试读取内容' })); await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument()); expect(screen.getByText('新版已保存内容')).toBeVisible();
  });
  it('promises the content later instead of "not provided" while the trace is still streaming', () => {
    const { unmount } = view({ ...empty, status: 'started' }, 'running');
    expect(toggle()).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle());
    expect(toggle()).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByText('思考中…')).toBeVisible();
    expect(screen.queryByText('没有可显示的思考内容')).not.toBeInTheDocument(); unmount();
    view({ ...empty, status: 'started' }, 'completed');
    fireEvent.click(toggle()); expect(screen.getByText('没有可显示的思考内容')).toBeVisible();
  });
});
