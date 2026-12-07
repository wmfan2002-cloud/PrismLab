import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import { chatBackend, project, worker } from '../test/chatFixtures';
import type { QuestionRecord, RecoveryItem } from './types';
import { chooseContext, clickChatTool } from '../test/navigation';

const question: QuestionRecord = { id: 'answer-not-queued', task_id: null, run_id: null, instance_id: 'claude-one', revision: null, dependent_work: null, question: '选择本次分析口径', answer: '保持相同数据划分', answered_by: 'user', answers: [], native: { input: { kind: 'input', placeholder: null }, cancelled: false, response_delivery: 'not_queued' }, closed_reason: null };
const recovery: RecoveryItem = { session_id: 'exact-session', instance_id: 'codex-one', role: 'executor', task_id: 'exact-task', run_id: 'exact-run', revision: 1, can_resume: true, can_end: true, can_start_new: false, reason: '进程结束结果尚未确认' };
afterEach(() => vi.unstubAllGlobals());
async function enter() {
  saveToken('test');
  render(<App/>);
  await screen.findByRole('heading', { name: '审查实例' });
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
}

describe('actionable collaboration attention', () => {
  it('includes a coordinator-only recovery in the pending shortcut and opens its existing recovery dialog', async () => {
    chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'own-coordinator' }, recovery: { session_id: 'own-coordinator', reason: '原会话待核对', available: true }, available_actions: ['recover'] }));
    await enter(); const pending = screen.getByRole('button', { name: '查看待处理事项' }); expect(pending).toHaveTextContent('待处理 1'); fireEvent.click(pending);
    fireEvent.click(within(screen.getByRole('region', { name: '待处理事项' })).getByRole('button', { name: /主控原生会话待恢复/ }));
    expect(await screen.findByRole('dialog', { name: '恢复主控原生会话' })).toBeVisible();
  });
  it('resets pending search through the global shortcut while preserving ordinary chat drafts', async () => {
    const questions = Array.from({ length: 4 }, (_, index) => ({ id: `question-${index}`, task_id: null, question: `问题 ${index}`, answer: null }));
    chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null }, pending_questions: questions })); await enter();
    fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '保留普通聊天草稿' } });
    fireEvent.click(screen.getByRole('button', { name: '查看待处理事项' })); fireEvent.change(screen.getByRole('searchbox', { name: '搜索待处理事项' }), { target: { value: '问题 3' } });
    expect(within(screen.getByRole('region', { name: '待处理事项' })).getAllByRole('button', { name: /需要你的答复/ })).toHaveLength(1);
    clickChatTool('团队与模式'); fireEvent.click(screen.getByRole('button', { name: '查看待处理事项' }));
    expect(screen.getByRole('searchbox', { name: '搜索待处理事项' })).toHaveValue(''); expect(within(screen.getByRole('region', { name: '待处理事项' })).getAllByRole('button', { name: /需要你的答复/ })).toHaveLength(4);
    expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('保留普通聊天草稿');
  });
  it.each([false, true])('keeps pending attention inside an open team panel and ignores stale not_queued delivery history (narrow: %s)', async narrow => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: narrow, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    const b = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null }, question_history: [question], recovery_items: [recovery] }));
    await enter(); clickChatTool('团队与模式');
    const sidebar = screen.getByRole('complementary', { name: '任务与执行者' });
    const pending = screen.getByRole('button', { name: '查看待处理事项' }); if (narrow) expect(sidebar).toContainElement(pending); expect(screen.getAllByRole('button', { name: '查看待处理事项' })).toHaveLength(1);
    expect(pending).toHaveTextContent('待处理 1'); fireEvent.click(pending);
    const list = screen.getByRole('region', { name: '待处理事项' });
    expect(list).toBeVisible(); expect(screen.getByRole('complementary', { name: '任务与执行者' })).toBeVisible();
    expect(within(list).queryByRole('button', { name: /答复投递待处理/ })).not.toBeInTheDocument();
    expect(within(list).getByRole('button', { name: /执行者运行待核对/ })).toBeVisible();
    expect(b.transport.mock.calls.filter(([path, init]) => init?.method === 'POST' && !String(path).endsWith('/team/login'))).toHaveLength(1);
  });
  it('does not count a closed question as pending and makes recovery visible when the sidebar is closed', async () => {
    chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null }, pending_questions: [{ ...question, answer: null, closed_reason: '本轮已停止' }], recovery_items: [recovery] }));
    await enter();
    expect(screen.queryByRole('button', { name: /待回答问题|需要你的答复/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '关闭右栏' })).not.toBeInTheDocument();
    const pending = screen.getByRole('button', { name: '查看待处理事项' }); expect(pending).toHaveTextContent('待处理 1');
    fireEvent.click(pending); expect(screen.getByRole('region', { name: '待处理事项' })).toHaveTextContent('执行者运行待核对');
  });
  it('keeps a running task with pending tool permission in the attention filter and labels recorded decisions accurately', async () => {
    const b = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: null }, pending_approvals: [
      { id: 'permission-denied', task_id: worker.task_id, instance_id: worker.instance_id!, kind: 'Bash', summary: '执行请求', recorded_decision: 'deny' },
      { id: 'dispatch-committed', task_id: 'next-task', instance_id: 'codex-one', kind: 'dispatch', summary: '已批准的派发', execution_state: 'authorization_committed' },
    ] }));
    b.state.workers = [worker]; await enter(); chooseContext('任务');
    const tasks = screen.getByRole('region', { name: '任务与运行' });
    fireEvent.click(within(screen.getByRole('group', { name: '筛选任务' })).getByRole('button', { name: '需关注 1' }));
    expect(within(tasks).getByRole('heading', { name: worker.current_goal })).toBeVisible();
    const pending = screen.getByRole('region', { name: '待处理事项' });
    expect(within(pending).getByRole('button', { name: /拒绝通知待重试/ })).toBeVisible();
    expect(within(pending).getByRole('button', { name: /已批准 · 派发待确认/ })).toBeVisible();
  });
});
