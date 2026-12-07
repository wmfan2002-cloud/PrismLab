import { type ReactNode } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type Run, type TaskDetail } from '../api';
import { useDraftConnection } from '../drafts/store';
import { task } from '../test/fixtures';
import { instances, project, worker } from '../test/chatFixtures';
import { configuredRun, customization } from '../test/customizationFixtures';
import { activity, turnView } from '../test/feedFixtures';
import { structuredMessages, structuredRunId, structuredTaskId } from '../test/structuredMessages';
import WorkerDetail from './WorkerDetail';
import * as taskExecution from '../TaskExecution';
import type { FeedMessage, FeedQuery, FeedResponse } from './feed/types';

function record(id: string, sequence: string, text: string, overrides: Partial<FeedMessage> = {}): FeedMessage {
  return { id, sequence, rev: sequence, observed_at_ms: null, text, author: 'executor', instance_id: worker.instance_id, task_id: worker.task_id, run_id: worker.run_id, kind: 'text', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: null, ...overrides };
}
function reply(overrides: Partial<FeedResponse> = {}): FeedResponse { return { rev: '0', more: false, messages: [], activities: [], turns: [], runs: [], ...overrides }; }
const runScope = (run = worker.run_id!, taskId = worker.task_id) => ({ scope: { task: taskId, run } });
let conversationSeq = 0;
function backend() {
  const conversationId = `worker-detail-conv-${++conversationSeq}`;
  const api = new ApiClient('key', undefined, 'p', conversationId);
  const child = new ApiClient('key', undefined, 'p', conversationId);
  vi.spyOn(api, 'forProject').mockReturnValue(child);
  vi.spyOn(api, 'uiDrafts').mockResolvedValue({ project_id: 'p', conversation_id: conversationId, items: [] });
  vi.spyOn(api, 'saveUiDraft').mockImplementation(async (_projectId, body) => ({
    project_id: 'p', conversation_id: conversationId,
    draft: { kind: body.kind, key: body.key, version: String(Number(body.expected_version) + 1), write_id: body.write_id, value: body.value, updated_at_ms: '1' },
  }));
  const detail = vi.spyOn(child, 'task').mockResolvedValue(task()); const read = vi.spyOn(api, 'feed').mockResolvedValue(reply());
  return { api, detail, read, conversationId };
}
function DraftBound({ api, conversationId, connected = true, children }: { api: ApiClient; conversationId: string; connected?: boolean; children: ReactNode }) {
  useDraftConnection(JSON.stringify(['p', conversationId]), api, connected, '测试对话');
  return <>{children}</>;
}
function deferred<T>() {
  let resolve!: (value: T) => void; let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
async function tick(milliseconds = 3000) { await act(async () => { await vi.advanceTimersByTimeAsync(milliseconds); }); }

afterEach(() => { vi.useRealTimers(); });

describe('scoped execution detail', () => {
  it('puts mobile operations first in reading and keyboard order without remounting them on resize', async () => {
    let changed: (event: MediaQueryListEvent) => void = () => undefined;
    vi.spyOn(window, 'matchMedia').mockImplementation(media => ({ media, matches: true, addEventListener: (_event: string, callback: (event: MediaQueryListEvent) => void) => { changed = callback; }, removeEventListener: vi.fn() } as unknown as MediaQueryList));
    const { api, detail } = backend(); const run = configuredRun({ id: worker.run_id! }); detail.mockResolvedValue(task({ runs: [run], execution_actions: ['review'] }));
    render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    const review = await screen.findByRole('button', { name: '验收当前提交' }); const body = screen.getByRole('dialog').querySelector('.run-context-body')!;
    fireEvent.click(screen.getByRole('button', { name: '运行状态与操作' })); expect(body.firstElementChild).toContainElement(review); expect(body.firstElementChild).toHaveTextContent('当前可用操作');
    act(() => changed({ matches: false } as MediaQueryListEvent));
    expect(body.firstElementChild).toHaveTextContent('任务与本次尝试'); expect(body.lastElementChild).toContainElement(review); expect(screen.getByRole('button', { name: '验收当前提交' })).toBe(review);
  });
  it('keeps exact-run review and stop actions beside the transcript without another control tab', async () => {
    const { api, detail } = backend(); const run = configuredRun({ id: worker.run_id! });
    detail.mockResolvedValue(task({ runs: [run], execution_actions: ['review'], current_review_candidate_id: 'review-now', submissions: [{ id: 'review-now', run_id: run.id, revision: 1, summary: '本次运行的正式结果', artifacts: ['report.md'], checks: [], remaining_work: [] }] }));
    const snapshot = project({ stoppable_scopes: [{ kind: 'run', task_id: worker.task_id, run_id: run.id }] });
    render(<WorkerDetail api={api} projectId="p" project={snapshot} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await screen.findByLabelText('查看运行'); const context = screen.getByRole('complementary', { name: '所选运行上下文' });
    expect(screen.getByRole('tab', { name: '运行记录' })).toHaveAttribute('aria-selected', 'true'); expect(within(context).getByRole('button', { name: '验收当前提交' })).toBeVisible(); expect(within(context).getByRole('button', { name: '停止此运行' })).toBeVisible();
    const toggle = within(context).getByRole('button', { name: '运行状态与操作' }); fireEvent.click(toggle); expect(toggle).toHaveAttribute('aria-expanded', 'true');
    fireEvent.click(within(context).getByRole('button', { name: /查看本运行提交/ })); expect(screen.getByRole('tab', { name: '产物' })).toHaveAttribute('aria-selected', 'true'); expect(screen.getByText('本次运行的正式结果')).toBeVisible(); expect(toggle).toHaveAttribute('aria-expanded', 'false');
  });
  it('keeps every selected-run submission after a newer revision is adopted and attaches only its own reviews', async () => {
    const { api, detail } = backend(); const first = task().current_revision; const second = { ...first, number: 2 }; const third = { ...first, number: 3 };
    const older = configuredRun({ id: 'run-old', dispatched_revision: 1, adopted_revisions: [1], exit: 'succeeded' });
    const current = configuredRun({ id: worker.run_id!, dispatched_revision: 2, adopted_revisions: [2, 3] });
    const submission = { id: 's2-first', run_id: current.id, revision: 2, summary: '仍可核对的第二版草案', artifacts: ['v2.md'], checks: ['已核对第二版'], remaining_work: ['第三版仍待提交'] };
    detail.mockResolvedValue(task({ current_revision: third, revisions: [first, second, third], runs: [older, current], submissions: [
      { ...submission, id: 's1', run_id: older.id, revision: 1, summary: '另一运行的报告' }, submission, { ...submission, id: 's2-more', summary: '同次运行的补充提交' },
    ], reviews: [
      { id: 'review-old', submission_id: 's1', revision: 1, actor: { kind: 'user', instance_id: null }, outcome: 'rework', rationale: '另一运行的返工结论', assessments: [] },
      { id: 'review-v2', submission_id: submission.id, revision: 2, actor: { kind: 'user', instance_id: null }, outcome: 'needs_evidence', rationale: '这份草案需要补充对照', assessments: [] },
    ] }));
    render(<WorkerDetail api={api} projectId="p" worker={{ ...worker, revision: 3, current_revision: 3 }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await screen.findByLabelText('查看运行'); fireEvent.click(screen.getByRole('tab', { name: '产物' }));
    expect(screen.getByText(submission.summary)).toBeVisible(); expect(screen.getByText('同次运行的补充提交')).toBeVisible(); expect(screen.getByText('这份草案需要补充对照')).toBeVisible();
    expect(screen.queryByText('另一运行的报告')).not.toBeInTheDocument(); expect(screen.queryByText('另一运行的返工结论')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.getByText(/本运行提交：已收到 2 份/)).toBeVisible();
  });
  it('keeps current-task review actions out of a historical attempt and returns explicitly to the latest run', async () => {
    const { api, detail } = backend(); const older = configuredRun({ id: 'run-old', exit: 'succeeded' }); const current = configuredRun({ id: worker.run_id! });
    detail.mockResolvedValue(task({ runs: [older, current], execution_actions: ['review'], current_review_candidate_id: 'current-submission', submissions: [{ id: 'current-submission', run_id: current.id, revision: 1, summary: '当前待验收结果', artifacts: [], checks: [], remaining_work: [] }] }));
    render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} initialRunId={older.id} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await screen.findByLabelText('查看运行'); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.queryByRole('button', { name: '验收当前提交' })).not.toBeInTheDocument();
    fireEvent.click(within(screen.getByRole('complementary', { name: '所选运行上下文' })).getByRole('button', { name: '查看最近运行' })); expect(screen.getByLabelText('查看运行')).toHaveValue(current.id); expect(screen.getByRole('button', { name: '验收当前提交' })).toBeVisible();
  });
  it('uses the ended run for reading and keeps all exact identifiers in one disclosure', async () => {
    const { api, detail } = backend(); const run = configuredRun({ id: worker.run_id!, coordinator_id: 'original-coordinator', exit: 'succeeded' });
    detail.mockResolvedValue(task({ runs: [run] })); const send = vi.spyOn(api, 'sendWorkerMessage');
    render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={{ ...worker, exit: 'succeeded' }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await screen.findByLabelText('查看运行'); expect(screen.queryByLabelText('给执行者补充信息')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '发送补充信息' })).not.toBeInTheDocument();
    expect(screen.getByText('此运行已结束，不能继续接收消息。')).toBeVisible(); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' }));
    const dialog = screen.getByRole('dialog');
    expect(dialog.querySelector('.run-revision-facts .technical-details')).toBeNull(); const identifiers = dialog.querySelector<HTMLElement>('.worker-run-controls > .technical-details')!; fireEvent.click(within(identifiers).getByText('任务与运行标识'));
    for (const value of [worker.task_id, run.id, run.instance_id, run.coordinator_id!]) expect(within(identifiers).getByText(value)).toBeVisible();
    expect(send).not.toHaveBeenCalled();
  });
  it('retains a focused draft when the Run ends, including an empty draft until focus leaves the input', async () => {
    const { api, detail } = backend(); const run = configuredRun({ id: worker.run_id! }); detail.mockResolvedValue(task({ runs: [run] }));
    render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    const input = await screen.findByLabelText('给执行者补充信息'); fireEvent.change(input, { target: { value: '结束时尚未发送的补充材料' } }); act(() => input.focus());
    detail.mockResolvedValue(task({ version: '2', runs: [{ ...run, exit: 'interrupted' }] })); fireEvent(window, new Event('focus'));
    await screen.findByText('此运行已结束，不能继续接收消息。'); expect(input).toHaveValue('结束时尚未发送的补充材料'); expect(input).toHaveFocus();
    expect(screen.getByRole('button', { name: '发送补充信息' })).toBeDisabled(); fireEvent.change(input, { target: { value: '' } }); expect(input).toHaveFocus(); expect(input).toBeVisible();
    act(() => screen.getByRole('region', { name: '此运行记录' }).focus()); expect(screen.queryByLabelText('此运行的补充信息草稿')).not.toBeInTheDocument(); expect(screen.queryByLabelText('给执行者补充信息')).not.toBeInTheDocument(); expect(screen.getByRole('region', { name: '此运行记录' })).toHaveFocus();
  });
  it('keeps an unknown send recoverable with its original request after the Run ends', async () => {
    const { api, detail, conversationId } = backend(); const run = configuredRun({ id: worker.run_id! }); detail.mockResolvedValue(task({ runs: [run] }));
    const pending = deferred<ReturnType<typeof project>>(); const send = vi.spyOn(api, 'sendWorkerMessage').mockReturnValueOnce(pending.promise).mockResolvedValue(project());
    render(<DraftBound api={api} conversationId={conversationId}><WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/></DraftBound>);
    const input = await screen.findByLabelText('给执行者补充信息'); fireEvent.change(input, { target: { value: '待核对的发送' } });
    await waitFor(() => expect(screen.getByRole('button', { name: '发送补充信息' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '发送补充信息' }));
    detail.mockResolvedValue(task({ version: '2', runs: [{ ...run, exit: 'interrupted' }] })); fireEvent(window, new Event('focus')); await screen.findByText('此运行已结束，不能继续接收消息。');
    await act(async () => pending.reject(new ApiError('network_error', '发送结果未知'))); expect(input).toHaveValue('待核对的发送'); expect(input).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByText('补充信息已保存，投递状态见运行记录。');
    expect(send).toHaveBeenCalledTimes(2); expect(send.mock.calls[1]).toEqual(send.mock.calls[0]); expect(screen.queryByLabelText('此运行的补充信息草稿')).not.toBeInTheDocument(); expect(screen.queryByLabelText('给执行者补充信息')).not.toBeInTheDocument();
  });
  it.each([false, true])('keeps supplemental input tied to its original Run after a dispatch response (draft: %s)', async drafted => {
    const { api, detail } = backend(); const original = configuredRun({ id: 'run-one' }); const next = configuredRun({ id: 'run-two' });
    const current = task({ runs: [original] }); detail.mockResolvedValue(current);
    const response = { command_id: 'dispatch', committed_version: '2', task: { ...current, version: '2', runs: [original, next] }, run_id: next.id };
    const control = vi.spyOn(taskExecution, 'default').mockImplementation(({ onSaved }) => <button onClick={() => onSaved(response, 'dispatch')}>模拟已保存派发回执</button>);
    try {
      render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
      await screen.findByLabelText('查看运行'); if (drafted) fireEvent.change(screen.getByLabelText('给执行者补充信息'), { target: { value: '原运行的草稿' } });
      fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); fireEvent.click(screen.getByRole('button', { name: '模拟已保存派发回执' }));
      expect(screen.getByLabelText(/^查看运行/)).toHaveValue(next.id);
      expect(screen.getByText('最近运行')).toBeVisible();
      if (drafted) {
        fireEvent.click(screen.getByRole('tab', { name: '运行记录' }));
        expect(screen.getByLabelText('给执行者补充信息')).toHaveValue('');
        fireEvent.change(screen.getByLabelText(/^查看运行/), { target: { value: original.id } });
        expect(screen.getByText('历史运行')).toBeVisible();
        expect(screen.getByLabelText('给执行者补充信息')).toHaveValue('原运行的草稿');
      }
    } finally { control.mockRestore(); }
  });
  it('keeps inspected output, reading position and the separate input dock when switching to artifacts and back', async () => {
    const { api, read } = backend(); const scoped = { task_id: worker.task_id, run_id: worker.run_id, role: 'executor' as const };
    const first = activity({ ...scoped, id: 'a', output_preview: { text: '已展开的工具内容', truncated: false, total_bytes: 27 } });
    read.mockResolvedValue(reply({ rev: '3', turns: [turnView(scoped)], activities: [first, activity({ ...scoped, id: 'b', order: '2', summary: 'second.md' })] }));
    render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    const processSummary = (await screen.findByText(/已读取 2 个文件/)).closest('summary')!;
    fireEvent.click(processSummary); fireEvent.click(screen.getByRole('button', { name: /读取.*projects.rs/ }));
    const output = screen.getByLabelText('工具输出'); const reading = screen.getByRole('region', { name: '此运行记录' });
    fireEvent.wheel(reading, { deltaY: -100 }); reading.scrollTop = 137; fireEvent.scroll(reading);
    const input = screen.getByLabelText('给执行者补充信息'); fireEvent.change(input, { target: { value: '保留的运行草稿' } }); expect(reading).not.toContainElement(input);
    fireEvent.click(screen.getByRole('tab', { name: '产物' })); expect(output).not.toBeVisible(); expect(input).not.toBeVisible();
    fireEvent.click(screen.getByRole('tab', { name: '运行记录' })); expect(screen.getByLabelText('工具输出')).toBe(output); expect(output).toBeVisible();
    expect(reading.scrollTop).toBe(137); expect(input).toHaveValue('保留的运行草稿'); expect(processSummary.closest('details')).toHaveAttribute('open');
  });
  it('preserves an unsent draft across closing and reopening the same run without sending it', async () => {
    const { api, conversationId } = backend(); const onClose = vi.fn(); const send = vi.spyOn(api, 'sendWorkerMessage');
    const view = render(<DraftBound api={api} conversationId={conversationId}><WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={onClose} onFailure={vi.fn()}/></DraftBound>);
    const input = await screen.findByLabelText('给执行者补充信息'); fireEvent.change(input, { target: { value: '尚未发送的材料位置' } });
    fireEvent.click(screen.getByRole('button', { name: '关闭对话框' }));
    expect(onClose).toHaveBeenCalledOnce(); expect(send).not.toHaveBeenCalled();
    view.unmount();
    render(<DraftBound api={api} conversationId={conversationId}><WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={onClose} onFailure={vi.fn()}/></DraftBound>);
    expect(await screen.findByLabelText('给执行者补充信息')).toHaveValue('尚未发送的材料位置');
  });
  it('offers an immediate retry after a failed record read without clearing the selected run', async () => {
    const { api, read } = backend(); read.mockRejectedValueOnce(new ApiError('network_error', '读取中断')).mockResolvedValue(reply({ rev: '2', messages: [record('retry', '2', '已恢复的运行记录')] }));
    render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.click(await screen.findByRole('button', { name: '重新读取运行' })); expect(await screen.findByText('已恢复的运行记录')).toBeVisible();
    expect(read.mock.calls.every(([, query]) => query.scope !== 'main' && query.scope.run === worker.run_id)).toBe(true);
  });
  it('keeps a withdrawn, non-exited dispatch historical and removes unavailable input and execution controls', async () => {
    const { api, detail } = backend(); const run = configuredRun({ id: 'run-one', coordinator_id: 'original-coordinator', started: false, delivered: false, withdrawal: { command_id: 'handoff', reason: '用户交接主控，撤回尚未开工派发。' } }); detail.mockResolvedValue(task({ runs: [run] })); const send = vi.spyOn(api, 'sendWorkerMessage');
    render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={{ ...worker, status: 'withdrawn', started: false, withdrawal: run.withdrawal }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>); await screen.findByLabelText('查看运行'); expect(screen.queryByLabelText('给执行者补充信息')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '发送补充信息' })).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.getByText(/派发已撤回（未开工）/)).toBeVisible(); expect(screen.getByText('派发时项目助手').nextElementSibling).toHaveTextContent('助手名称未记录'); expect(screen.getByText('original-coordinator')).not.toBeVisible(); expect(screen.queryByRole('button', { name: '追加本次运行轮次额度' })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '停止此运行' })).not.toBeInTheDocument(); expect(send).not.toHaveBeenCalled();
  });
  it('labels dispatched requirements without inventing an adoption receipt', async () => {
    const { api, detail } = backend(); const previous = task().current_revision; const next = { ...previous, number: 2 };
    detail.mockResolvedValue(task({ current_revision: next, revisions: [previous, next], runs: [{ id: 'run-one', instance_id: 'codex-one', dispatched_revision: 1, authorized_revisions: [1, 2], delivered_revisions: [1, 2], adopted_revisions: [], delivered: true, started: true, exit: null, review_closed: false }] }));
    render(<WorkerDetail api={api} projectId="p" worker={{ ...worker, current_revision: 2 }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    expect(await screen.findByText(/所选运行派发 r1 · 尚无采用回执/)).toBeVisible(); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent('尚未登记'); fireEvent.click(screen.getByRole('tab', { name: '任务要求' })); expect(screen.getByText('所选运行派发的要求 · r1')).toBeVisible(); expect(screen.queryByText('所选运行采用的要求 · r1')).not.toBeInTheDocument();
  });
  it('keeps three revision facts distinct and uses the highest adoption even when older receipts arrive later', async () => {
    const { api, detail } = backend(); const previous = task().current_revision; const second = { ...previous, number: 2 }; const third = { ...previous, number: 3 };
    detail.mockResolvedValue(task({ current_revision: third, revisions: [previous, second, third], runs: [{ id: 'run-one', instance_id: 'codex-one', dispatched_revision: 1, authorized_revisions: [1, 2, 3], delivered_revisions: [1, 2], adopted_revisions: [2, 1], delivered: true, started: true, exit: null, review_closed: false }], submissions: [{ id: 's2', run_id: 'run-one', revision: 2, summary: '最高采用修订的提交', artifacts: [], checks: [], remaining_work: [] }] }));
    render(<WorkerDetail api={api} projectId="p" worker={{ ...worker, revision: 2, current_revision: 3 }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await screen.findByText(/所选运行采用 r2/); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.getByText('已授权修订').nextElementSibling).toHaveTextContent('r1、r2、r3'); expect(screen.getByText('原生输入确认').nextElementSibling).toHaveTextContent('r1、r2'); expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent('r2、r1');
    fireEvent.click(screen.getByRole('tab', { name: '产物' })); expect(screen.getByText('最高采用修订的提交')).toBeVisible(); fireEvent.click(screen.getByRole('tab', { name: '任务要求' })); expect(screen.getByText('所选运行采用的要求 · r2')).toBeVisible();
  });
  it('consumes formal revision delivery on the same selected Run without claiming native confirmation or adoption', async () => {
    const { api, detail } = backend(); const previous = task().current_revision; const next = { ...previous, number: 2 };
    const run: Run = { id: 'run-one', instance_id: 'codex-one', dispatched_revision: 1, authorized_revisions: [1], delivered_revisions: [1], pending_revision_authorizations: [], adopted_revisions: [1], delivered: true, started: true, exit: null, review_closed: false };
    const current = task({ current_revision: next, revisions: [previous, next], runs: [run], execution_actions: ['deliver_revision'] }); const snapshot = project(); detail.mockResolvedValue(current);
    vi.spyOn(api, 'project').mockResolvedValue(snapshot); vi.spyOn(api, 'instances').mockResolvedValue({ items: instances });
    const deliver = vi.spyOn(api.forProject('p'), 'deliverRevision').mockResolvedValue({ command_id: 'delivery', committed_version: '2', run_id: 'run-one', task: { ...current, version: '2', execution_actions: [], runs: [{ ...run, authorized_revisions: [1, 2], pending_revision_authorizations: [2] }] } });
    render(<WorkerDetail api={api} projectId="p" worker={{ ...worker, current_revision: 2 }} project={snapshot} connected instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); const action = await screen.findByRole('button', { name: '发送新修订给当前协作助手' }); const stale = deferred<TaskDetail>(); detail.mockReturnValueOnce(stale.promise); fireEvent(window, new Event('focus'));
    fireEvent.click(action); await waitFor(() => expect(screen.getByLabelText('接收新修订的运行')).toBeEnabled()); fireEvent.change(screen.getByLabelText('接收新修订的运行'), { target: { value: 'run-one' } }); fireEvent.change(screen.getByLabelText('发送修订的原因'), { target: { value: '继续新要求' } }); fireEvent.click(screen.getByRole('button', { name: '授权并排队发送新修订' }));
    expect(await screen.findByText('新修订已授权并排队，送达与采用状态见运行记录')).toBeVisible(); expect(deliver).toHaveBeenCalledOnce(); expect(screen.getByLabelText('查看运行')).toHaveValue('run-one'); expect(screen.getByText('已授权修订').nextElementSibling).toHaveTextContent('r1、r2'); expect(screen.getByText('原生输入确认').nextElementSibling).toHaveTextContent(/^r1$/); expect(screen.getByText('实际采用修订').nextElementSibling).toHaveTextContent(/^r1$/);
    await act(async () => stale.resolve(current)); expect(screen.getByText('已授权修订').nextElementSibling).toHaveTextContent('r1、r2'); expect(screen.queryByRole('button', { name: '发送新修订给当前协作助手' })).not.toBeInTheDocument();
  });
  it('shows readable projections, run-bound Lab facts and tool traces of the selected Run in one run record', async () => {
    const { api, read } = backend(); const scoped = { task_id: structuredTaskId, run_id: structuredRunId };
    read.mockResolvedValue(reply({ rev: '3', messages: structuredMessages.map(message => ({ ...message, rev: message.sequence, observed_at_ms: null, delivery: 'processed' as const })), turns: [turnView({ id: 'turn-x', rev: '2', order: '2', role: 'executor', instance_id: 'codex-one', ...scoped, revision: 1 })], activities: [activity({ id: 'act:turn-x:cmd', rev: '3', order: '3', turn_id: 'turn-x', role: 'executor', instance_id: 'codex-one', ...scoped, kind: 'command', tool_name: 'shell', summary: 'pytest -q', exit_code: 0 })] }));
    render(<WorkerDetail api={api} projectId="p" worker={{ ...worker, ...scoped }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    expect(await screen.findByRole('region', { name: '提交结果 · r1' })).toHaveTextContent('【合成 QA】结果回流样例已提交，等待主控验收。'); expect(screen.getByRole('article', { name: /^分析实例的提问：【合成 QA】恢复前需要核对旧进程/ })).toBeVisible();
    const dialog = screen.getByRole('dialog');
    const lifecycleRows = [...dialog.querySelectorAll('.lab-lifecycle-row')];
    expect(lifecycleRows.length).toBeGreaterThanOrEqual(1);
    expect(lifecycleRows.length).toBeLessThan(5);
    expect(dialog.querySelectorAll('.chat-event:not(.lab-lifecycle-row)')).toHaveLength(0);
    for (const row of lifecycleRows) {
      expect(row.querySelector('.prism')).not.toBeNull();
      const trigger = row.querySelector<HTMLButtonElement>('.lab-lifecycle-trigger');
      expect(trigger).not.toBeNull();
      fireEvent.click(trigger!);
    }
    const panels = [...dialog.querySelectorAll('.lab-lifecycle-panel')];
    expect(panels.length).toBeGreaterThanOrEqual(1);
    for (const panel of panels) expect(panel).toBeVisible();
    const expandedFacts = panels.map(panel => panel.textContent ?? '').join('\n');
    expect(expandedFacts).toContain('执行者已确认收到任务输入');
    expect(expandedFacts).toContain('原生进程已退出：成功');
    expect(screen.queryByText(/RecordFact/)).not.toBeInTheDocument();
    expect(screen.getByRole('region', { name: '分析实例的轮次' })).toHaveTextContent('pytest -q'); expect(read).toHaveBeenCalledWith('p', { scope: { task: structuredTaskId, run: structuredRunId }, since: null });
    expect(screen.queryByRole('button', { name: /查看任务/ })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '代答这个问题' })).not.toBeInTheDocument();
  });
  it('wires TurnInfoCard on demand from the executor transcript instead of dumping raw usage inline', async () => {
    const { api, read } = backend();
    const scoped = { task_id: worker.task_id, run_id: worker.run_id, role: 'executor' as const, instance_id: worker.instance_id! };
    read.mockResolvedValue(reply({
      rev: '2',
      turns: [turnView({
        ...scoped,
        id: 'turn-inspect-1',
        order: '1',
        state: 'completed',
        observed_model: 'gpt-5.4',
        observed_effort: 'high',
        usage: {
          source: 'upstream',
          scope: 'turn_total',
          input_tokens: 1200,
          output_tokens: 340,
          cost_usd: 0.012,
          input_includes_cache: false,
        },
      })],
      messages: [record('m-turn-1', '2', '已完成指标对比。', { turn_id: 'turn-inspect-1' })],
    }));
    render(<WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    expect(await screen.findByText('已完成指标对比。')).toBeVisible();
    expect(screen.queryByText('用量未知')).not.toBeInTheDocument();
    const toggle = screen.getByRole('button', { name: '本轮详情' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(toggle);
    const card = screen.getByRole('complementary', { name: '本轮详情' });
    expect(card).toBeVisible();
    expect(within(card).getByText('gpt-5.4')).toBeVisible();
    expect(within(card).getByText('1,200 入 / 340 出')).toBeVisible();
    expect(screen.getByRole('dialog').querySelectorAll('[style]')).toHaveLength(0);
    fireEvent.click(within(card).getByRole('button', { name: '关闭本轮详情' }));
    expect(screen.queryByRole('complementary', { name: '本轮详情' })).not.toBeInTheDocument();
  });
  it('loads earlier run history with before=history_before, keeps other runs out and reports a failed page', async () => {
    vi.useFakeTimers(); const { api, read } = backend(); const failed = vi.fn(); let history = 0;
    read.mockImplementation(async (_project: string, query: FeedQuery) => {
      if (!query.before) return reply({ rev: '5', messages: [record('actual', '4', '本运行的消息')], ...(query.since ? {} : { history_before: '3' }) });
      if (history++ === 0) return reply({ rev: '9', history_before: '1', messages: [record('older', '2', '更早的运行消息'), record('foreign', '1', '另一个运行的消息', { run_id: 'older-run' })] });
      throw new ApiError('network_error', '读取失败');
    });
    render(<WorkerDetail api={api} projectId="p" connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={failed}/>); await tick(0);
    fireEvent.click(screen.getByRole('button', { name: '加载更早记录' })); await tick(0);
    expect(screen.getByText('更早的运行消息')).toBeVisible(); expect(screen.queryByText('另一个运行的消息')).not.toBeInTheDocument(); expect(read).toHaveBeenNthCalledWith(2, 'p', { ...runScope(), before: '3' });
    const texts = [...screen.getByRole('tabpanel').querySelectorAll('.message-content')].map(item => item.textContent); expect(texts).toEqual(['更早的运行消息', '本运行的消息']);
    fireEvent.click(screen.getByRole('button', { name: '加载更早记录' })); await tick(0);
    expect(screen.getByRole('alert')).toHaveTextContent('更早的记录没有载入，请重试。'); expect(failed).toHaveBeenCalled(); expect(read).toHaveBeenLastCalledWith('p', { ...runScope(), before: '1' }); expect(screen.getByRole('button', { name: '重新加载' })).toBeEnabled();
    await tick(); expect(read).toHaveBeenLastCalledWith('p', { ...runScope(), since: '5' });
    fireEvent.click(screen.getByRole('tab', { name: '产物' })); expect(screen.getByText('此运行尚无已保存的正式提交。')).toBeVisible();
  });
  it('reports an initial failure rather than manufacturing empty successful results', async () => {
    const { api, read } = backend(); read.mockRejectedValue(new ApiError('forbidden', '无法读取', 403));
    const failed = vi.fn(); render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={failed}/>);
    expect(await screen.findByRole('alert')).toHaveTextContent('无法读取'); expect(failed).toHaveBeenCalled(); expect(screen.queryByText('此运行尚无已保存的记录。')).not.toBeInTheDocument();
  });
  it('replaces a record in place only for a higher rev and keeps the reading position', async () => {
    vi.useFakeTimers(); const { api, read } = backend();
    read.mockResolvedValueOnce(reply({ rev: '1', messages: [record('reply', '1', '命令正在执行')] }))
      .mockResolvedValueOnce(reply({ rev: '3', messages: [record('reply', '1', '命令完成，退出码 0', { rev: '3' }), record('late', '2', '检查完成')] }))
      .mockResolvedValue(reply({ rev: '3', messages: [record('reply', '1', '过期副本', { rev: '2' })] }));
    render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await tick(0); const original = screen.getByText('命令正在执行').closest('article'); const viewport = screen.getByRole('tabpanel'); viewport.scrollTop = 137;
    await tick();
    expect(screen.getByText('命令完成，退出码 0').closest('article')).toBe(original); expect(screen.queryByText('命令正在执行')).not.toBeInTheDocument(); expect(screen.getByText('检查完成')).toBeVisible(); expect(viewport.scrollTop).toBe(137);
    await tick(); expect(screen.getByText('命令完成，退出码 0')).toBeVisible(); expect(screen.queryByText('过期副本')).not.toBeInTheDocument();
    expect(read.mock.calls.map(([, query]) => query.since)).toEqual([null, '1', '3']);
  });
  it('follows truncated pages immediately with since=rev without waiting for the next poll', async () => {
    vi.useFakeTimers(); const { api, read } = backend();
    read.mockResolvedValueOnce(reply({ rev: '5', more: true, messages: [record('first', '1', '第一段')] })).mockResolvedValueOnce(reply({ rev: '9', messages: [record('second', '6', '第二段新输出')] }));
    render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await tick(0); expect(screen.getByText('第一段')).toBeVisible(); expect(screen.getByText('第二段新输出')).toBeVisible();
    expect(read.mock.calls.map(([, query]) => query.since)).toEqual([null, '5']); expect(screen.queryByRole('button', { name: '加载更早记录' })).not.toBeInTheDocument();
  });
  it('merges a history page and an in-flight poll without losing either update', async () => {
    vi.useFakeTimers(); const { api, read } = backend(); const poll = deferred<FeedResponse>();
    read.mockResolvedValueOnce(reply({ rev: '5', history_before: '3', messages: [record('first', '4', '旧记录')] })).mockReturnValueOnce(poll.promise)
      .mockResolvedValueOnce(reply({ rev: '7', history_before: null, messages: [record('older', '2', '更早记录')] })).mockResolvedValue(reply({ rev: '6' }));
    render(<WorkerDetail api={api} projectId="p" connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await tick(0); await tick(); expect(read).toHaveBeenCalledTimes(2);
    fireEvent.click(screen.getByRole('button', { name: '加载更早记录' })); await tick(0); expect(screen.getByText('更早记录')).toBeVisible();
    await act(async () => { poll.resolve(reply({ rev: '6', messages: [record('first', '4', '刷新记录', { rev: '6' })] })); });
    expect(screen.getByText('刷新记录')).toBeVisible(); expect(screen.getByText('更早记录')).toBeVisible(); expect(screen.queryByText('旧记录')).not.toBeInTheDocument();
    await tick(); expect(read).toHaveBeenLastCalledWith('p', { ...runScope(), since: '6' });
  });
  it('pauses background reads while hidden, refreshes on return and removes all polling listeners on close', async () => {
    vi.useFakeTimers(); const { api, detail, read } = backend(); read.mockResolvedValue(reply({ rev: '1', messages: [record('first', '1', '已保存记录')] }));
    const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible'); const failed = vi.fn();
    const { rerender, unmount } = render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await tick(0); rerender(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={failed}/>); await tick(0); expect(read).toHaveBeenCalledTimes(1); expect(detail).toHaveBeenCalledTimes(1);
    visibility.mockReturnValue('hidden'); fireEvent(document, new Event('visibilitychange')); await tick(6000); fireEvent(window, new Event('focus')); expect(read).toHaveBeenCalledTimes(1); expect(detail).toHaveBeenCalledTimes(1);
    visibility.mockReturnValue('visible'); fireEvent(document, new Event('visibilitychange')); await tick(0); expect(read).toHaveBeenCalledTimes(2); expect(detail).toHaveBeenCalledTimes(2);
    unmount(); fireEvent(window, new Event('focus')); fireEvent(document, new Event('visibilitychange')); await tick(9000); expect(read).toHaveBeenCalledTimes(2); expect(detail).toHaveBeenCalledTimes(2); expect(failed).not.toHaveBeenCalled();
  });
  it('ignores an older task response that finishes after switching to a different task', async () => {
    vi.useFakeTimers(); const { api, read } = backend(); const oldPage = deferred<FeedResponse>(); const failed = vi.fn();
    read.mockImplementation(async (_project: string, query: FeedQuery) => query.scope !== 'main' && query.scope.task === 'task-one' ? oldPage.promise : reply({ rev: '1', messages: [record('new', '1', '新任务会话', { task_id: 'task-two', run_id: 'run-two' })] }));
    const { rerender } = render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={failed}/>);
    await tick(0); rerender(<WorkerDetail api={api} projectId="p" worker={{ ...worker, task_id: 'task-two', run_id: 'run-two' }} instances={instances} onClose={vi.fn()} onFailure={failed}/>); await tick(0);
    await act(async () => { oldPage.resolve(reply({ rev: '2', messages: [record('old-late', '2', '旧任务迟到记录')] })); });
    expect(screen.getByText('新任务会话')).toBeVisible(); expect(screen.queryByText('旧任务迟到记录')).not.toBeInTheDocument(); expect(read).toHaveBeenLastCalledWith('p', { ...runScope('run-two', 'task-two'), since: null }); expect(failed).not.toHaveBeenCalled();
  });
  it('keeps loaded records visible after refresh failure and clears the error after recovery', async () => {
    vi.useFakeTimers(); const { api, read } = backend(); const failed = vi.fn();
    read.mockResolvedValueOnce(reply({ rev: '1', messages: [record('first', '1', '上次已读记录')] })).mockRejectedValueOnce(new ApiError('network_error', '临时读取失败'))
      .mockResolvedValue(reply({ rev: '2', messages: [record('first', '1', '恢复后的记录', { rev: '2' })] }));
    render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={failed}/>);
    await tick(0); await tick(); expect(screen.getByText('上次已读记录')).toBeVisible(); expect(screen.getByRole('alert')).toHaveTextContent('临时读取失败'); expect(failed).toHaveBeenCalledTimes(1);
    await tick(); expect(screen.getByText('恢复后的记录')).toBeVisible(); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
  it('does not report late failures or keep polling after the detail has unmounted', async () => {
    vi.useFakeTimers(); const { api, read } = backend(); const pending = deferred<FeedResponse>(); const failed = vi.fn(); read.mockReturnValue(pending.promise);
    const { unmount } = render(<WorkerDetail api={api} projectId="p" worker={worker} instances={instances} onClose={vi.fn()} onFailure={failed}/>);
    unmount(); await act(async () => { pending.reject(new ApiError('network_error', '关闭后的失败')); }); await tick(9000); fireEvent(window, new Event('focus'));
    expect(failed).not.toHaveBeenCalled(); expect(read).toHaveBeenCalledTimes(1);
  });
  it('keeps current requirements separate from historical runs, switches the run record with the run and supports the tab keyboard pattern', async () => {
    const { api, detail, read } = backend(); const old = task().current_revision; const next = { ...old, number: 2, requirements: { ...old.requirements, goal: '新目标 r2' } };
    detail.mockResolvedValue(task({ current_revision: next, revisions: [old, next], runs: [{ id: 'run-one', instance_id: 'codex-one', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: 'succeeded', review_closed: true }, { id: 'run-two', instance_id: 'codex-one', dispatched_revision: 2, adopted_revisions: [2], delivered: true, started: true, exit: null, review_closed: false }], submissions: [{ id: 's1', run_id: 'run-one', revision: 1, summary: '旧修订提交', artifacts: ['old.md'], checks: [], remaining_work: ['旧局限'] }] }));
    read.mockImplementation(async (_project: string, query: FeedQuery) => query.scope !== 'main' && query.scope.run === 'run-one' ? reply({ rev: '1', messages: [record('old', '1', '旧运行输出')] }) : reply({ rev: '2', messages: [record('new', '2', '新运行输出', { run_id: 'run-two' })] }));
    render(<WorkerDetail api={api} projectId="p" worker={{ ...worker, run_id: 'run-two', revision: 2, current_revision: 2, current_goal: '新目标 r2' }} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await screen.findByText('新运行输出'); expect(screen.queryByText('旧运行输出')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.getByText('本运行提交：未收到')).toBeVisible(); fireEvent.click(screen.getByRole('tab', { name: '运行记录' }));
    fireEvent.change(await screen.findByLabelText('查看运行'), { target: { value: 'run-one' } }); expect(await screen.findByText('旧运行输出')).toBeVisible(); expect(screen.queryByText('新运行输出')).not.toBeInTheDocument();
    expect(read).toHaveBeenCalledWith('p', { ...runScope('run-one'), since: null });
    const records = screen.getByRole('tab', { name: '运行记录' }); records.focus(); fireEvent.keyDown(records, { key: 'ArrowRight' }); expect(screen.getByRole('tab', { name: '产物' })).toHaveFocus();
    expect(screen.getByText('旧修订提交')).toBeVisible(); expect(screen.getByText('旧局限')).toBeVisible();
    fireEvent.keyDown(document.activeElement!, { key: 'End' }); expect(screen.getByText('所选运行采用的要求 · r1')).toBeVisible(); expect(screen.getByText('当前要求 · r2')).toBeVisible();
    expect(screen.getByRole('tabpanel')).toHaveAttribute('aria-labelledby', screen.getByRole('tab', { name: '任务要求' }).id);
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' }); expect(screen.getByRole('tab', { name: '运行与控制' })).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: 'Home' }); expect(records).toHaveFocus(); expect(screen.getAllByRole('tab').filter(tab => tab.tabIndex === 0)).toEqual([records]);
    expect(screen.getAllByRole('tab').map(tab => tab.textContent)).toEqual(['运行记录', '产物', '运行与控制', '任务要求']);
  });
  it('opens a preselected Run and reads only that Run until another one is chosen', async () => {
    const { api, detail, read } = backend();
    detail.mockResolvedValue(task({ runs: [{ id: 'run-zero', instance_id: 'codex-one', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: 'failed', review_closed: false }, { id: 'run-one', instance_id: 'codex-one', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: null, review_closed: false }] }));
    render(<WorkerDetail api={api} projectId="p" worker={worker} initialRunId="run-zero" instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    expect(await screen.findByLabelText('查看运行')).toHaveValue('run-zero'); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.getByText('退出：失败退出')).toBeVisible();
    expect(read.mock.calls.every(([, query]) => query.scope !== 'main' && query.scope.run === 'run-zero')).toBe(true);
    fireEvent.change(screen.getByLabelText('查看运行'), { target: { value: 'run-one' } }); await waitFor(() => expect(read).toHaveBeenLastCalledWith('p', { ...runScope('run-one'), since: null }));
  });
  it('targets supplemental messages and independent stop requests to the selected run', async () => {
    const { api, read, conversationId } = backend(); const snapshot = project({ stoppable_scopes: [{ kind: 'run', task_id: worker.task_id, run_id: worker.run_id! }] });
    const send = vi.spyOn(api, 'sendWorkerMessage').mockRejectedValue(new ApiError('network_error', '结果未知')); const stop = vi.spyOn(api, 'controlProject').mockResolvedValue(snapshot);
    render(<DraftBound api={api} conversationId={conversationId}><WorkerDetail api={api} projectId="p" project={snapshot} connected onSnapshot={vi.fn()} worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/></DraftBound>);
    await screen.findByText('此运行尚无已保存的记录。'); fireEvent.change(screen.getByLabelText('给执行者补充信息'), { target: { value: '补充材料位置' } });
    await waitFor(() => expect(screen.getByRole('button', { name: '发送补充信息' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '发送补充信息' })); await screen.findByRole('alert');
    expect(send.mock.calls[0]).toEqual(['p', 'task-one', { command_id: expect.any(String), run_id: 'run-one', text: '补充材料位置' }]);
    fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); fireEvent.click(screen.getByRole('button', { name: '停止此运行' })); expect(stop).toHaveBeenCalledWith('p', { command_id: expect.any(String), expected_version: '1', action: 'stop', scope: { kind: 'run', task_id: 'task-one', run_id: 'run-one' } });
    fireEvent.click(screen.getByRole('tab', { name: '运行记录' })); expect(screen.getByLabelText('给执行者补充信息')).toHaveValue('补充材料位置'); expect(read.mock.calls.every(([, query]) => query.scope !== 'main' && query.scope.run === 'run-one')).toBe(true);
  });
  it('confirms a saved supplemental message and reads the run record again right away', async () => {
    const { api, read, conversationId } = backend(); const snapshot = project(); const onSnapshot = vi.fn(); vi.spyOn(api, 'sendWorkerMessage').mockResolvedValue(snapshot);
    render(<DraftBound api={api} conversationId={conversationId}><WorkerDetail api={api} projectId="p" project={snapshot} connected onSnapshot={onSnapshot} worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/></DraftBound>);
    await screen.findByText('此运行尚无已保存的记录。'); const before = read.mock.calls.length; read.mockResolvedValue(reply({ rev: '4', messages: [record('sent', '4', '补充材料位置', { author: 'user', instance_id: null, delivery: 'queued', delivery_applicable: true })] }));
    fireEvent.change(screen.getByLabelText('给执行者补充信息'), { target: { value: '补充材料位置' } });
    await waitFor(() => expect(screen.getByRole('button', { name: '发送补充信息' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '发送补充信息' }));
    expect(await screen.findByText('补充信息已保存，投递状态见运行记录。')).toBeVisible(); expect(onSnapshot).toHaveBeenCalledWith(snapshot); const sentSupplement = await screen.findByText('补充材料位置'); expect(sentSupplement.closest('article')).toHaveAttribute('data-delivery-status', '已保存 · 待投递'); expect(read.mock.calls.length).toBeGreaterThan(before);
  });
  it('keeps expandable run configuration and budget controls inside the scrollable panel instead of the fixed heading', async () => {
    const { api, detail } = backend(); const run = configuredRun(); const current = task({ runs: [run], customization: customization() }); detail.mockResolvedValue(current);
    const grant = vi.spyOn(api.forProject('p'), 'grantRunBudget').mockResolvedValue({ command_id: 'budget', committed_version: '2', task: { ...current, version: '2', runs: [{ ...run, authorized_turn_limit: 5 }] } }); const manage = vi.fn();
    render(<WorkerDetail api={api} projectId="p" worker={{ ...worker, run_id: run.id }} connected instances={instances} onClose={vi.fn()} onFailure={vi.fn()} onTaskManagement={manage}/>); await screen.findByLabelText('查看运行');
    screen.getByRole('region', { name: '此运行记录' }).scrollTop = 180; fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); const panel = screen.getByRole('tabpanel'); expect(panel.scrollTop).toBe(0); const heading = screen.getByRole('dialog').querySelector<HTMLElement>('.worker-detail-heading')!;
    fireEvent.click(within(panel).getByText('派发时的执行配置')); expect(heading).not.toContainElement(screen.getByText('派发时的执行配置')); expect(panel).toContainElement(screen.getByText(/上游当前前提已变化/)); expect(panel).toContainElement(screen.getByRole('button', { name: '追加本次运行轮次额度' }));
    fireEvent.click(screen.getByRole('button', { name: '追加本次运行轮次额度' })); expect(screen.getByRole('dialog', { name: '追加本次运行轮次额度' })).toBeVisible(); fireEvent.change(screen.getByLabelText('新的总轮次上限'), { target: { value: '5' } }); fireEvent.change(screen.getByLabelText('追加授权原因'), { target: { value: '继续当前运行' } }); fireEvent.click(screen.getByRole('button', { name: '保存追加授权' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '追加本次运行轮次额度' })).not.toBeInTheDocument()); expect(grant).toHaveBeenCalled(); expect(screen.getByText(/当前获准上限：5/)).toBeVisible(); expect(screen.getByText(/本次运行上限：3/)).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '修订与任务历史' })); expect(manage).toHaveBeenCalled(); fireEvent.click(screen.getByRole('tab', { name: '任务要求' })); expect(screen.getByText('当前要求 · r1')).toBeVisible();
  });
  it('keeps selected-run recovery reachable from the scrollable controls and returns its saved state to the project', async () => {
    const { api } = backend(); const snapshot = project({ recovery_items: [{ session_id: 'owned-worker', instance_id: 'codex-one', role: 'executor', task_id: 'task-one', run_id: 'run-one', revision: 1, can_resume: true, can_end: true, can_start_new: false, reason: '核对原运行的未知结果' }] });
    const next = { ...snapshot, version: '2', recovery_items: [] }; const recover = vi.spyOn(api, 'recoverSession').mockResolvedValue(next); const onSnapshot = vi.fn(); render(<WorkerDetail api={api} projectId="p" project={snapshot} connected onSnapshot={onSnapshot} worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    await screen.findByText('此运行尚无已保存的记录。'); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); fireEvent.click(screen.getByRole('button', { name: '核对此运行' })); fireEvent.click(within(screen.getByRole('dialog', { name: '恢复或处理执行者运行' })).getByRole('button', { name: '返回' })); expect(screen.queryByRole('dialog', { name: '恢复或处理执行者运行' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '核对此运行' }));
    const dialog = screen.getByRole('dialog', { name: '恢复或处理执行者运行' });
    fireEvent.click(within(dialog).getByRole('button', { name: '结束此运行' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '恢复或处理执行者运行' })).not.toBeInTheDocument()); expect(recover).toHaveBeenCalledWith('project-research', expect.objectContaining({ session_id: 'owned-worker', action: 'confirm_ended' })); expect(onSnapshot).toHaveBeenCalledWith(next); expect(screen.getByRole('tab', { name: '运行与控制' })).toHaveAttribute('aria-selected', 'true');
  });
  it('selects the first newly dispatched run while an unassigned task detail stays open', async () => {
    const { api, read } = backend(); read.mockResolvedValue(reply({ rev: '2', messages: [record('new', '2', '新派发输出', { run_id: 'new-run' })] }));
    const props = { api, projectId: 'p', worker: { ...worker, run_id: null, started: false, delivered: false }, instances, onClose: vi.fn(), onFailure: vi.fn() };
    const { rerender } = render(<WorkerDetail {...props}/>); expect(await screen.findByText('此任务尚未派发，还没有运行记录。')).toBeVisible(); expect(read).not.toHaveBeenCalled();
    rerender(<WorkerDetail {...props} worker={{ ...worker, run_id: 'new-run' }}/>);
    expect(await screen.findByText('新派发输出')).toBeVisible(); expect(read).toHaveBeenCalledWith('p', { ...runScope('new-run'), since: null }); fireEvent.click(screen.getByRole('tab', { name: '运行与控制' })); expect(screen.getByText('原生开始：已确认')).toBeVisible();
  });
  it('tells that a running executor keeps its launch configuration after a native change', async () => {
    const { api } = backend();
    const pending = { revision: '4', instance_version: '1', categories: ['model'], reason: '已更新：模型', native_config: true, hot_reload: 'unknown' as const, restartable: false, turn_active: false, launch_blocked: null, fresh_process: false, executor_runs: [{ task_id: worker.task_id, run_id: worker.run_id! }], terminal_hint: null };
    const { rerender } = render(<WorkerDetail api={api} projectId="p" project={project({ instance_restarts: [{ instance_id: worker.instance_id!, pending, request: null }] })} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    expect(await screen.findByText(/配置已更新，下次运行生效/)).toBeVisible();
    rerender(<WorkerDetail api={api} projectId="p" project={project()} connected worker={worker} instances={instances} onClose={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.queryByText(/配置已更新，下次运行生效/)).not.toBeInTheDocument();
  });

  it('wires TaskChanges onSubmitDiffReview to sendMessage (coordinator) and sendWorkerMessage (executor), preserving drafts on failure', async () => {
    const { api } = backend();
    const diffText = [
      '@@ -10,3 +10,4 @@ export function run() {',
      ' export function run() {',
      '-  return 1;',
      '+  return 2;',
      '+  // extra',
    ].join('\n');
    vi.spyOn(api, 'taskChanges').mockResolvedValue({
      task_id: worker.task_id,
      run_id: worker.run_id!,
      items: [
        {
          path: 'src/runner.ts',
          changes: ['modified'],
          completed_operations: 1,
          unconfirmed_operations: 0,
          additions: 2,
          deletions: 1,
          latest_activity_id: 'act-diff-1',
          latest_run_id: worker.run_id!,
          latest_turn_id: 'turn-1',
          latest_detail_id: 'detail-diff-1',
        },
      ],
      examined_operations: 1,
      withheld_change_records: 0,
      truncated: false,
    });
    vi.spyOn(api, 'activity').mockResolvedValue({
      ...activity({
        id: 'act-diff-1',
        task_id: worker.task_id,
        run_id: worker.run_id!,
        turn_id: 'turn-1',
        role: 'executor',
        instance_id: worker.instance_id!,
        kind: 'file_change',
        tool_name: 'edit_file',
        files: [{ path: 'src/runner.ts', hidden: false, change: 'modified', additions: 2, deletions: 1, detail_id: 'detail-diff-1' }],
      }),
      input: [],
      output: null,
      details: [{ id: 'detail-diff-1', kind: 'diff', file_path: 'src/runner.ts', bytes: diffText.length, truncated: false }],
    });
    vi.spyOn(api, 'activityDetail').mockResolvedValue({
      id: 'detail-diff-1',
      kind: 'diff',
      file_path: 'src/runner.ts',
      text: diffText,
      truncated: false,
    });

    const snapshot = project({
      coordinator: { instance_id: 'claude-one', session_id: 'coord-sess' },
      available_actions: ['select_coordinator', 'authorize', 'send', 'pause'],
    });
    const sendMessage = vi.spyOn(api, 'sendMessage').mockResolvedValue(snapshot);
    const sendWorkerMessage = vi
      .spyOn(api, 'sendWorkerMessage')
      .mockRejectedValueOnce(new ApiError('network_error', '投递执行者失败', 503))
      .mockResolvedValueOnce(snapshot);
    const onSnapshot = vi.fn();

    render(
      <WorkerDetail
        api={api}
        projectId="p"
        project={snapshot}
        connected
        onSnapshot={onSnapshot}
        worker={worker}
        instances={instances}
        onClose={vi.fn()}
        onFailure={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByRole('tab', { name: '产物' }));
    fireEvent.click(screen.getByRole('button', { name: '改动' }));
    fireEvent.click(await screen.findByRole('button', { name: '最近登记差异' }));
    fireEvent.click(await screen.findByRole('button', { name: '行内评审' }));

    // 1. Submit to coordinator -> calls api.sendMessage and clears draft on success.
    const lineButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    fireEvent.click(lineButtons[2]!);
    fireEvent.change(screen.getByRole('textbox', { name: '评审意见内容' }), { target: { value: '主控请复核返回值' } });
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));

    await waitFor(() => expect(sendMessage).toHaveBeenCalledTimes(1));
    expect(sendMessage).toHaveBeenCalledWith('p', expect.objectContaining({
      expected_version: snapshot.version,
      text: expect.stringContaining('主控请复核返回值'),
    }));
    await waitFor(() => expect(screen.getByText('0 条草稿')).toBeVisible());
    expect(onSnapshot).toHaveBeenCalledWith(snapshot);

    // 2. Submit to executor: first fails (preserves draft & shows alert), retry succeeds via sendWorkerMessage.
    fireEvent.change(screen.getByRole('combobox', { name: '评审发送对象' }), { target: { value: worker.instance_id! } });
    fireEvent.click(lineButtons[2]!);
    fireEvent.change(screen.getByRole('textbox', { name: '评审意见内容' }), { target: { value: '执行者请补充单测' } });
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('投递执行者失败');
    expect(screen.getByText('1 条草稿')).toBeVisible();
    expect(screen.getByRole('dialog').querySelector('.diff-inline-review-draft-body')?.textContent).toBe('执行者请补充单测');

    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));
    await waitFor(() => expect(sendWorkerMessage).toHaveBeenCalledTimes(2));
    expect(sendWorkerMessage).toHaveBeenLastCalledWith('p', worker.task_id, expect.objectContaining({
      run_id: worker.run_id!,
      text: expect.stringContaining('执行者请补充单测'),
    }));
    await waitFor(() => expect(screen.getByText('0 条草稿')).toBeVisible());
  });
  it('pauses task polling when explicitly disconnected, relaxes completed tasks to 10s, backs off errors, and pauses on 401', async () => {
    vi.useFakeTimers();
    const { api, detail, read } = backend();
    const failed = vi.fn();
    detail.mockResolvedValue(task({ status: 'completed' }));

    const view = render(
      <WorkerDetail api={api} projectId="p" connected={false} worker={{ ...worker, status: 'completed' }} instances={instances} onClose={vi.fn()} onFailure={failed}/>,
    );
    await tick(10000);
    expect(detail).not.toHaveBeenCalled();
    expect(read).not.toHaveBeenCalled();

    view.rerender(
      <WorkerDetail api={api} projectId="p" connected worker={{ ...worker, status: 'completed' }} instances={instances} onClose={vi.fn()} onFailure={failed}/>,
    );
    await tick(0);
    expect(detail).toHaveBeenCalledTimes(1);
    await tick(9999);
    expect(detail).toHaveBeenCalledTimes(1);

    detail.mockRejectedValueOnce(new ApiError('server_error', '服务忙', 503))
      .mockRejectedValueOnce(new ApiError('server_error', '服务忙', 503))
      .mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401));
    await tick(1);
    expect(detail).toHaveBeenCalledTimes(2);
    await tick(2999);
    expect(detail).toHaveBeenCalledTimes(2);
    await tick(1);
    expect(detail).toHaveBeenCalledTimes(3);
    await tick(5999);
    expect(detail).toHaveBeenCalledTimes(3);
    await tick(1);
    expect(detail).toHaveBeenCalledTimes(4);
    await tick(60000);
    expect(detail).toHaveBeenCalledTimes(4);
  });
});
