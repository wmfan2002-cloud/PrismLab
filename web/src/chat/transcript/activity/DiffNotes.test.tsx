import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiError } from '../../../api';
import { feedDiff, feedInstances, feedMessage, fileChange } from '../../../test/feedFixtures';
import type { ActivitySummary, FeedMessage } from '../../feed/types';
import { TranscriptProvider } from '../context';
import { DiffNoteProvider, type DiffNoteChannelProps, type DiffNoteWrite } from './DiffNoteContext';
import FileChangeView from './FileChangeView';
import { formatDiffNote, parseDiffNote } from './diffNotes';
import { parseUnifiedDiff } from './DiffView';

const runChange: ActivitySummary = { ...fileChange, role: 'executor', task_id: 'task-one', run_id: 'run-one', revision: 1 };
const path = 'crates/prismlab-web/src/feed.rs';

function view(overrides: Partial<DiffNoteChannelProps> = {}, item: ActivitySummary = runChange) {
  const loaders = { detail: vi.fn().mockResolvedValue(feedDiff) };
  const props: DiffNoteChannelProps = { taskId: 'task-one', runId: 'run-one', blocked: null, connected: true, messages: {}, send: vi.fn().mockResolvedValue({ version: '2' }), onSent: vi.fn(), onFailure: vi.fn(), ...overrides };
  const tree = (next: Partial<DiffNoteChannelProps>) => <TranscriptProvider instances={feedInstances} loaders={loaders}><DiffNoteProvider {...props} {...next}><FileChangeView activity={item}/></DiffNoteProvider></TranscriptProvider>;
  const result = render(tree({}));
  return { props, update: (next: Partial<DiffNoteChannelProps>) => result.rerender(tree(next)) };
}
async function openDiff() { fireEvent.click(screen.getByRole('button', { name: '查看差异' })); return screen.findByRole('region', { name: `${path} 的差异` }); }
const editor = () => screen.getByRole('textbox', { name: '差异行意见' });
const saved = (id: string, text: string, overrides: Partial<FeedMessage> = {}) => feedMessage({ id, author: 'user', instance_id: null, task_id: 'task-one', run_id: 'run-one', turn_id: null, text, delivery: 'queued', delivery_applicable: true, recipient: 'codex-one', ...overrides });

describe('diff-line notes', () => {
  it('keeps a draft and its selection when the file diff is collapsed or its row is remounted', async () => {
    const loaders = { detail: vi.fn().mockResolvedValue(feedDiff) };
    const tree = (visible: boolean) => <TranscriptProvider instances={feedInstances} loaders={loaders}><DiffNoteProvider taskId="task-one" runId="run-one" blocked={null} connected messages={{}} send={vi.fn()} onFailure={vi.fn()}>{visible && <FileChangeView activity={runChange}/>}</DiffNoteProvider></TranscriptProvider>;
    const rendered = render(tree(true)); await openDiff();
    fireEvent.click(screen.getByRole('button', { name: '为新文件第 13 行添加意见' }));
    fireEvent.change(editor(), { target: { value: '收起后仍然保留的意见' } });
    fireEvent.click(screen.getByRole('button', { name: '收起差异' })); await openDiff();
    expect(editor()).toHaveValue('收起后仍然保留的意见');
    rendered.rerender(tree(false)); rendered.rerender(tree(true));
    expect(await screen.findByRole('textbox', { name: '差异行意见' })).toHaveValue('收起后仍然保留的意见');
  });
  it('keeps the original unknown command across a parent collapse and a remount', async () => {
    const send = vi.fn().mockRejectedValueOnce(new ApiError('network_error', '连接中断，结果未知')).mockResolvedValue({});
    const loaders = { detail: vi.fn().mockResolvedValue(feedDiff) };
    const tree = (visible: boolean) => <TranscriptProvider instances={feedInstances} loaders={loaders}><DiffNoteProvider taskId="task-one" runId="run-one" blocked={null} connected messages={{}} send={send} onFailure={vi.fn()}>{visible && <FileChangeView activity={runChange}/>}</DiffNoteProvider></TranscriptProvider>;
    const rendered = render(tree(true)); await openDiff();
    fireEvent.click(screen.getByRole('button', { name: '为新文件第 13 行添加意见' }));
    fireEvent.change(editor(), { target: { value: '核对原请求' } }); fireEvent.click(screen.getByRole('button', { name: '发送意见' }));
    await screen.findByText('尚未确认请求结果'); fireEvent.click(screen.getByRole('button', { name: '收起差异' }));
    rendered.rerender(tree(false)); rendered.rerender(tree(true)); await openDiff();
    expect(editor()).toBeDisabled(); expect(editor()).toHaveValue('核对原请求'); expect(screen.getByRole('button', { name: '发送意见' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2)); expect(send.mock.calls[1][0]).toEqual(send.mock.calls[0][0]);
  });
  it('selects a continuous range using the touch controls without requiring Shift', async () => {
    const { props } = view(); await openDiff();
    fireEvent.change(screen.getByRole('combobox', { name: '意见起始行' }), { target: { value: '5' } });
    fireEvent.change(screen.getByRole('combobox', { name: '意见结束行' }), { target: { value: '6' } });
    fireEvent.click(screen.getByRole('button', { name: '写行意见' })); fireEvent.change(editor(), { target: { value: '核对这两行' } });
    fireEvent.click(screen.getByRole('button', { name: '发送意见' })); await waitFor(() => expect(props.send).toHaveBeenCalledOnce());
    expect(parseDiffNote(vi.mocked(props.send).mock.calls[0][0].text)?.newRange).toEqual([11, 12]);
  });
  it('keeps drafts separate by task, Run, activity and file', async () => {
    const loaders = { detail: vi.fn().mockResolvedValue(feedDiff) };
    const props = { taskId: 'task-one', runId: 'run-one', blocked: null, connected: true, messages: {}, send: vi.fn(), onFailure: vi.fn() };
    const tree = (taskId: string, runId: string, id: string, filePath: string) => <TranscriptProvider instances={feedInstances} loaders={loaders}><DiffNoteProvider {...props} taskId={taskId} runId={runId}><FileChangeView activity={{ ...runChange, id, task_id: taskId, run_id: runId, files: [{ ...runChange.files[0], path: filePath }] }}/></DiffNoteProvider></TranscriptProvider>;
    const rendered = render(tree('task-one', 'run-one', runChange.id, path)); await openDiff();
    fireEvent.click(screen.getByRole('button', { name: '为新文件第 13 行添加意见' })); fireEvent.change(editor(), { target: { value: '只属于原来的文件记录' } });
    for (const [taskId, runId, id, filePath] of [['task-two', 'run-one', runChange.id, path], ['task-one', 'run-two', runChange.id, path], ['task-one', 'run-one', 'other-activity', path], ['task-one', 'run-one', runChange.id, 'other.rs']]) {
      loaders.detail.mockResolvedValue({ ...feedDiff, file_path: filePath }); rendered.rerender(tree(taskId, runId, id, filePath));
      const open = screen.queryByRole('button', { name: '查看差异' }); if (open) fireEvent.click(open);
      fireEvent.click(await screen.findByRole('button', { name: '为新文件第 13 行添加意见' })); expect(editor()).toHaveValue('');
    }
    loaders.detail.mockResolvedValue(feedDiff); rendered.rerender(tree('task-one', 'run-one', runChange.id, path));
    expect(await screen.findByRole('textbox', { name: '差异行意见' })).toHaveValue('只属于原来的文件记录');
  });
  it('offers a note entry on every numbered line of the Run\'s own executor diff only', async () => {
    view(); await openDiff();
    expect(screen.getAllByRole('button', { name: /添加意见$/ }).map(button => button.getAttribute('aria-label'))).toEqual(
      ['为新文件第 10 行添加意见', '为旧文件第 11 行（删除行）添加意见', '为新文件第 11 行添加意见', '为新文件第 12 行添加意见', '为新文件第 13 行添加意见']);
    for (const other of [{ ...runChange, run_id: 'run-two' }, { ...runChange, role: 'coordinator' as const }]) {
      cleanup(); view({}, other); await openDiff();
      expect(screen.queryByRole('button', { name: /添加意见$/ })).not.toBeInTheDocument();
    }
  });
  it('extends a selection with Shift, cancels with Esc inside a dialog and sends with Ctrl+Enter', async () => {
    const { props, update } = view(); await openDiff(); const outside = vi.fn(); document.addEventListener('keydown', outside);
    fireEvent.click(screen.getByRole('button', { name: '为旧文件第 11 行（删除行）添加意见' }));
    fireEvent.click(screen.getByRole('button', { name: '为新文件第 12 行添加意见' }), { shiftKey: true });
    expect(screen.getByRole('group', { name: '对新文件第 11–12 行 · 旧文件第 11 行（删除行）写意见' })).toBeVisible();
    fireEvent.change(editor(), { target: { value: '草稿' } }); fireEvent.keyDown(editor(), { key: 'Escape' });
    expect(screen.queryByRole('textbox', { name: '差异行意见' })).not.toBeInTheDocument(); expect(outside).not.toHaveBeenCalled(); document.removeEventListener('keydown', outside);
    fireEvent.click(screen.getByRole('button', { name: '为新文件第 12 行添加意见' })); expect(editor()).toHaveValue('');
    fireEvent.change(editor(), { target: { value: '这里应保留上限 1000。' } }); fireEvent.keyDown(editor(), { key: 'Enter', ctrlKey: true });
    await waitFor(() => expect(props.send).toHaveBeenCalledOnce());
    const body = vi.mocked(props.send).mock.calls[0][0] as DiffNoteWrite;
    expect(body).toMatchObject({ command_id: expect.stringMatching(/^command-/), run_id: 'run-one' });
    expect(parseDiffNote(body.text)).toEqual({ path, runId: 'run-one', activityId: runChange.id, newRange: [12, 12], oldRange: null, note: '这里应保留上限 1000。' });
    expect(await screen.findByText('已保存 · 投递状态读取中')).toBeVisible(); expect(props.onSent).toHaveBeenCalledWith({ version: '2' });
    expect(screen.queryByRole('textbox', { name: '差异行意见' })).not.toBeInTheDocument();
    // A paused Lab keeps the saved message queued: the marker says so instead of claiming delivery.
    update({ messages: { [`user-worker-${body.command_id}`]: saved(`user-worker-${body.command_id}`, body.text) } });
    expect(screen.getByText('已保存 · 待投递 · 发往 分析实例')).toBeVisible(); expect(screen.queryByText('已保存 · 投递状态读取中')).not.toBeInTheDocument();
    update({ messages: { [`user-worker-${body.command_id}`]: saved(`user-worker-${body.command_id}`, body.text, { delivery: 'accepted' }) } });
    expect(screen.getByText('原生输入已确认 · 发往 分析实例')).toBeVisible(); expect(screen.queryByText('已保存 · 投递状态读取中')).not.toBeInTheDocument();
    expect(screen.getAllByText('这里应保留上限 1000。')).toHaveLength(1);
  });
  it('shows notes saved in the Run records under their last line, and nothing from other records or copies', async () => {
    const lines = parseUnifiedDiff(feedDiff.text); const note = formatDiffNote({ path, runId: 'run-one', activityId: runChange.id, note: '数组越界', selected: lines.slice(5, 7) });
    view({ messages: { a: saved('a', note, { delivery: 'reconcile' }), b: saved('b', note.replace(runChange.id, 'act:other')), c: saved('c', `用户给执行者的补充信息（不改变任务要求）\n${note}`, { recipient: 'claude-one' }) } });
    const region = await openDiff(); const rows = within(region).getAllByRole('row');
    const at = rows.findIndex(row => row.textContent?.includes('return Err(invalid_input("limit"));'));
    expect(rows[at + 1]).toHaveTextContent('意见 · 新文件第 11–12 行'); expect(within(rows[at + 1]).getByText('投递待核对 · 发往 分析实例')).toBeVisible();
    expect(screen.getAllByText('数组越界')).toHaveLength(1); expect(rows.filter(row => row.classList.contains('noted'))).toHaveLength(2);
  });
  it('refuses to send while the Run cannot take messages, and resends the same command after an unknown result', async () => {
    view({ blocked: '此运行已结束或不可继续接收消息。' }); await openDiff();
    fireEvent.click(screen.getByRole('button', { name: '为新文件第 13 行添加意见' })); fireEvent.change(editor(), { target: { value: '补充' } });
    expect(screen.getByText('此运行已结束或不可继续接收消息。')).toBeVisible(); expect(screen.getByRole('button', { name: '发送意见' })).toBeDisabled();
    cleanup(); const send = vi.fn().mockRejectedValueOnce(new ApiError('network_error', '连接中断，结果未知')).mockResolvedValue({});
    view({ send }); await openDiff(); fireEvent.click(screen.getByRole('button', { name: '为新文件第 13 行添加意见' }));
    fireEvent.change(editor(), { target: { value: '补充' } }); fireEvent.click(screen.getByRole('button', { name: '发送意见' }));
    expect(await screen.findByText('尚未确认请求结果')).toBeVisible(); expect(editor()).toBeDisabled();
    expect(screen.getByRole('button', { name: '为新文件第 10 行添加意见' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send.mock.calls[1][0]).toEqual(send.mock.calls[0][0]); await waitFor(() => expect(screen.queryByRole('textbox', { name: '差异行意见' })).not.toBeInTheDocument());
  });
});
