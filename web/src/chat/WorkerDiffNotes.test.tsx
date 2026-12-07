import { type ReactNode } from 'react';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { useDraftConnection } from '../drafts/store';
import { task } from '../test/fixtures';
import { instances, project, worker } from '../test/chatFixtures';
import { configuredRun } from '../test/customizationFixtures';
import { feedDiff, fileChange } from '../test/feedFixtures';
import WorkerDetail from './WorkerDetail';

let conversationSeq = 0;
function DraftBound({ api, conversationId, children }: { api: ApiClient; conversationId: string; children: ReactNode }) {
  useDraftConnection(JSON.stringify(['p', conversationId]), api, true, '测试对话');
  return <>{children}</>;
}

async function setup(unknown = false) {
  const conversationId = `diff-notes-conv-${++conversationSeq}`;
  const api = new ApiClient('key', undefined, 'p', conversationId);
  const child = new ApiClient('key', undefined, 'p', conversationId);
  vi.spyOn(api, 'forProject').mockReturnValue(child);
  vi.spyOn(api, 'uiDrafts').mockResolvedValue({ project_id: 'p', conversation_id: conversationId, items: [] });
  vi.spyOn(api, 'saveUiDraft').mockImplementation(async (_projectId, body) => ({
    project_id: 'p', conversation_id: conversationId,
    draft: { kind: body.kind, key: body.key, version: String(Number(body.expected_version) + 1), write_id: body.write_id, value: body.value, updated_at_ms: '1' },
  }));
  const run = configuredRun({ id: worker.run_id! });
  vi.spyOn(child, 'task').mockResolvedValue(task({ runs: [configuredRun({ id: 'run-older', exit: 'succeeded' }), run] }));
  vi.spyOn(api, 'feed').mockResolvedValue({ rev: '1', more: false, messages: [], turns: [], runs: [], activities: [{ ...fileChange, role: 'executor', task_id: worker.task_id, run_id: run.id }] });
  vi.spyOn(api, 'activityDetail').mockResolvedValue(feedDiff);
  const send = vi.spyOn(api, 'sendWorkerMessage');
  if (unknown) send.mockRejectedValueOnce(new ApiError('network_error', '发送结果未知')).mockResolvedValue(project());
  else send.mockResolvedValue(project());
  const close = vi.fn();
  const snapshot = project({ stoppable_scopes: [{ kind: 'run', task_id: worker.task_id, run_id: run.id }] });
  const renderView = () => render(
    <DraftBound api={api} conversationId={conversationId}>
      <WorkerDetail api={api} projectId="p" project={snapshot} connected worker={worker} instances={instances} onClose={close} onFailure={vi.fn()}/>
    </DraftBound>,
  );
  const rendered = renderView();
  await screen.findByLabelText('查看运行');
  await waitFor(() => expect(screen.getByRole('dialog').querySelector('.activity-row[data-kind="file_change"] .activity-trigger')).toBeInTheDocument());
  const activity = screen.getByRole('dialog').querySelector<HTMLButtonElement>('.activity-row[data-kind="file_change"] .activity-trigger')!; fireEvent.click(activity);
  fireEvent.click(screen.getByRole('button', { name: '查看差异' }));
  fireEvent.click(await screen.findByRole('button', { name: '为新文件第 12 行添加意见' }));
  const editor = screen.getByRole('textbox', { name: '差异行意见' });
  fireEvent.change(editor, { target: { value: '保留原运行的意见' } });
  await waitFor(() => expect(screen.getByRole('button', { name: '发送意见' })).toBeEnabled());
  return { send, close, activity, editor, api, rendered, renderView };
}

describe('Run-owned diff notes', () => {
  it('keeps stop directly available in the mobile title bar even while a note outcome is unknown', async () => {
    vi.spyOn(window, 'matchMedia').mockImplementation(media => ({ media, matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList));
    const { api } = await setup(true); const stop = vi.spyOn(api, 'controlProject').mockResolvedValue(project());
    fireEvent.click(screen.getByRole('button', { name: '发送意见' })); await screen.findByText('尚未确认请求结果');
    const control = screen.getByRole('button', { name: '停止执行' });
    expect(control).toHaveClass('worker-composer-stop');
    expect(control).toHaveAttribute('title', '停止此运行');
    expect(control).toBeEnabled();
    fireEvent.click(control); await waitFor(() => expect(stop).toHaveBeenCalledOnce());
    expect(stop.mock.calls[0][1].scope).toEqual({ kind: 'run', task_id: worker.task_id, run_id: worker.run_id });
  });
  it('preserves a Run-owned diff note draft across disclosures, Run switching, and closing', async () => {
    const { close, activity, rendered, renderView } = await setup();
    const runSelect = screen.getByRole('combobox', { name: /^查看运行/ });
    expect(runSelect).toBeEnabled();
    expect(screen.getByText('草稿随此运行保留，可切换查看其他尝试。')).toBeVisible();
    fireEvent.click(activity); fireEvent.click(activity);
    expect(await screen.findByRole('textbox', { name: '差异行意见' })).toHaveValue('保留原运行的意见');
    fireEvent.click(screen.getByRole('tab', { name: '产物' })); fireEvent.click(screen.getByRole('tab', { name: '运行记录' }));
    expect(screen.getByRole('textbox', { name: '差异行意见' })).toHaveValue('保留原运行的意见');
    fireEvent.change(runSelect, { target: { value: 'run-older' } });
    expect(screen.queryByRole('textbox', { name: '差异行意见' })).not.toBeInTheDocument();
    fireEvent.change(screen.getByRole('combobox', { name: '查看运行' }), { target: { value: worker.run_id! } });
    await waitFor(() => expect(screen.getByRole('dialog').querySelector('.activity-row[data-kind="file_change"] .activity-trigger')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('dialog').querySelector<HTMLButtonElement>('.activity-row[data-kind="file_change"] .activity-trigger')!);
    fireEvent.click(screen.getByRole('button', { name: '查看差异' }));
    expect(await screen.findByRole('textbox', { name: '差异行意见' })).toHaveValue('保留原运行的意见');
    fireEvent.click(screen.getByRole('button', { name: '关闭对话框' }));
    expect(close).toHaveBeenCalledOnce();
    rendered.unmount();
    renderView();
    await screen.findByLabelText(/^查看运行/);
    await waitFor(() => expect(screen.getByRole('dialog').querySelector('.activity-row[data-kind="file_change"] .activity-trigger')).toBeInTheDocument());
    fireEvent.click(screen.getByRole('dialog').querySelector<HTMLButtonElement>('.activity-row[data-kind="file_change"] .activity-trigger')!);
    fireEvent.click(screen.getByRole('button', { name: '查看差异' }));
    expect(await screen.findByRole('textbox', { name: '差异行意见' })).toHaveValue('保留原运行的意见');
  });
  it('keeps an unknown request frozen across every parent disclosure and retries its exact body', async () => {
    const { close, send, activity } = await setup(true);
    fireEvent.click(screen.getByRole('button', { name: '发送意见' })); await screen.findByText('尚未确认请求结果');
    fireEvent.click(screen.getByRole('button', { name: '收起差异' })); fireEvent.click(activity); fireEvent.click(activity);
    fireEvent.click(screen.getByRole('tab', { name: '产物' }));
    expect(screen.getByRole('button', { name: '关闭对话框' })).toBeDisabled(); expect(screen.getByRole('combobox', { name: /查看运行/ })).toBeDisabled();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(close).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('tab', { name: '运行记录' })); fireEvent.click(screen.getByRole('button', { name: '查看差异' }));
    expect(await screen.findByRole('textbox', { name: '差异行意见' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2)); expect(send.mock.calls[1]).toEqual(send.mock.calls[0]);
    await waitFor(() => expect(screen.getByRole('combobox', { name: '查看运行' })).toBeEnabled());
    fireEvent.change(screen.getByRole('combobox', { name: '查看运行' }), { target: { value: 'run-older' } });
    expect(screen.queryByRole('textbox', { name: '差异行意见' })).not.toBeInTheDocument();
  });
});
