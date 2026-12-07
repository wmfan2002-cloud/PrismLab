import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeAll, beforeEach, expect, it, vi } from 'vitest';
import App from '../App';
import TaskDetailPanel from '../TaskDetailPanel';
import { ApiClient, saveToken } from '../api';
import { chatBackend } from '../test/chatFixtures';
import { task } from '../test/fixtures';
import { fileMaterial } from '../test/materialFixtures';
import { clickChatTool } from '../test/navigation';

beforeAll(async () => {
  if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
  if (!HTMLElement.prototype.scrollTo) HTMLElement.prototype.scrollTo = () => {};
  await import('../task-center/TaskCenterWorkspace');
  await import('../TaskWorkbench');
});
beforeEach(() => {
  vi.spyOn(ApiClient.prototype, 'uiDrafts').mockImplementation(async function (this: ApiClient, id: string) {
    return { project_id: id, conversation_id: this.conversationId ?? 'default', items: [] };
  });
  vi.spyOn(ApiClient.prototype, 'saveUiDraft').mockImplementation(async function (this: ApiClient, id: string, body) {
    return { project_id: id, conversation_id: this.conversationId ?? 'default', draft: { kind: body.kind, key: body.key, version: String(Number(body.expected_version) + 1), write_id: body.write_id, value: body.value, updated_at_ms: '1' } };
  });
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); vi.unstubAllGlobals(); window.localStorage.clear(); });
it('keeps the same chat, draft and viewport through progress to task management and back', async () => {
  chatBackend(); vi.spyOn(ApiClient.prototype, 'materials').mockResolvedValue({ items: [], total: 0, next_after: null });
  saveToken('key'); render(<App/>);
  const composer = await screen.findByLabelText('发送给主控的消息'); fireEvent.change(composer, { target: { value: '保留未发送的研究想法' } });
  const viewport = screen.getByLabelText('主对话消息');
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
  clickChatTool('项目进展');
  fireEvent.click(within(await screen.findByRole('region', { name: '项目进展' })).getByRole('button', { name: /任务管理/ }));
  await screen.findByRole('heading', { name: '任务管理' }); expect(composer.isConnected).toBe(true); expect(viewport.isConnected).toBe(true); expect(composer).not.toBeVisible();
  fireEvent.click(within(screen.getByRole('region', { name: '任务中心' })).getByRole('button', { name: '返回对话' }));
  expect(screen.getByLabelText('发送给主控的消息')).toBe(composer); expect(composer).toHaveValue('保留未发送的研究想法'); expect(viewport).toBeVisible();
  await waitFor(() => expect(composer).toHaveFocus());
});
it('passes a historical origin Run through the no-worker-card fallback', async () => {
  chatBackend(); vi.spyOn(ApiClient.prototype, 'materials').mockResolvedValue({ items: [fileMaterial({ origin: { task_id: 'task-one', run_id: 'historical-run', revision: 1 } })], total: 1, next_after: null });
  saveToken('key'); render(<App/>);
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
  clickChatTool('项目进展'); fireEvent.click(await screen.findByRole('button', { name: /来源运行/ }));
  expect(await screen.findByText('未找到来源运行，未切换到其他运行。')).toBeVisible();
  expect(screen.getByRole('tab', { name: '运行' })).toHaveAttribute('aria-selected', 'true');
});
it('selects the requested Run rather than the newest one and opens the task overview for an unscoped entry', async () => {
  const run = { id: 'old-run', instance_id: 'one', dispatched_revision: 1, adopted_revisions: [1], delivered: true, started: true, exit: 'failed' as const, review_closed: false };
  const value = task({ runs: [run, { ...run, id: 'new-run' }], run_count: 2 });
  const props = { task: value, api: new ApiClient('key'), connected: false, onClose: vi.fn(), onAction: vi.fn(), onFailure: vi.fn() };
  const { unmount } = render(<TaskDetailPanel {...props} initialRunId="old-run"/>);
  expect(screen.getByLabelText('查看运行')).toHaveValue('old-run'); expect(document.querySelectorAll('.run-item')).toHaveLength(1); expect(document.querySelector('.run-item')).toHaveTextContent('old-run');
  fireEvent.change(screen.getByLabelText('查看运行'), { target: { value: '' } }); expect(document.querySelectorAll('.run-item')).toHaveLength(2);
  unmount(); render(<TaskDetailPanel {...props}/>); await waitFor(() => expect(screen.getByRole('tab', { name: '任务' })).toHaveAttribute('aria-selected', 'true'));
});
