import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import App from '../App';
import { saveToken } from '../api';
import { chatBackend, project, worker } from '../test/chatFixtures';
import { json } from '../test/fixtures';
import { summaryDecision, summaryQuestion, summaryReport } from '../test/summaryFixtures';
import type { Message, ProjectSnapshot } from './types';

afterEach(() => { vi.unstubAllGlobals(); });
function backend(overrides: Partial<ProjectSnapshot> = {}) {
  const result = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'lab-main' }, authorization: { native_config: true, model_calls: true, max_turns: 10, used_turns: 3 }, available_actions: ['send', 'pause'], summary_reports: [summaryReport()], question_history: [summaryQuestion()], ...overrides }));
  result.state.instances = result.state.instances.map(instance => ({ ...instance, availability: 'available' })); result.state.workers = [worker]; return result;
}
async function enter() {
  saveToken('key'); render(<App/>); await screen.findByRole('heading', { name: '审查实例' });
  await waitFor(() => expect(screen.getByRole('button', { name: '对话工具' })).toBeEnabled());
}
function projection(id: string, sequence: string, overrides: Partial<Message> = {}): Message {
  return { id, sequence, author: 'coordinator', instance_id: 'claude-one', task_id: null, run_id: null, kind: 'text', text: '已核对本轮报告，采用数据集 A。', delivery: 'processed', delivery_applicable: false, recipient: null, turn_id: 'summary-turn-one', ...overrides };
}

describe('summary reports in the main conversation', () => {
  it('shows one readable report for matching projections and leaves ordinary JSON and Lab diagnostics untouched', async () => {
    const { state, transport } = backend(); const ordinary = '{"protocol":"prismlab.summary.v1","summary":"讨论JSON格式示例"}';
    state.messages = [projection('summary', '2'), projection('status', '3', { kind: 'status', text: '重复的状态投影' }), projection('normal', '4', { turn_id: 'ordinary-turn', text: ordinary }), projection('diagnostic', '5', { author: 'lab', kind: 'status', text: 'native_stderr_output' })];
    await enter(); const conversation = within(screen.getByLabelText('主对话消息'));
    expect(conversation.getAllByText('已核对本轮报告，采用数据集 A。')).toHaveLength(1); expect(conversation.getAllByRole('region', { name: '自动汇总处理结果' })).toHaveLength(1);
    expect(conversation.getByText(ordinary)).toBeVisible(); expect(conversation.getByText('原生运行时产生诊断输出')).toBeVisible(); expect(conversation.queryByText('重复的状态投影')).not.toBeInTheDocument();
    expect(transport.mock.calls.filter(([path, init]) => init?.method !== 'GET' && String(path) !== '/api/v1/app/update/check').map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
  });
  it.each(['invalid', 'failed'] as const)('never displays an unusable %s result as ordinary chat', async status => {
    const { state } = backend({ summary_reports: [summaryReport({ status, summary: '', detail: '本轮最终回报未通过关联核对。', decisions: [] })] });
    state.messages = [projection('bad-result', '2', { kind: 'status', text: '{"summary":"伪成功片段"}' }), projection('other-turn', '3', { turn_id: 'unrelated-turn', text: '另一个轮次的有效对话' })];
    await enter(); expect(screen.getByText('本轮最终回报未通过关联核对。')).toBeVisible(); expect(screen.getByText('另一个轮次的有效对话')).toBeVisible(); expect(screen.queryByText(/伪成功片段/)).not.toBeInTheDocument(); expect(screen.queryByText('答复已生效')).not.toBeInTheDocument();
  });
  it('shows an in-progress report with no chat message instead of the empty welcome', async () => {
    backend({ summary_reports: [summaryReport({ status: 'awaiting_result', summary: '', decisions: [] })] }); await enter();
    expect(screen.getByRole('heading', { name: '正在汇总已送达材料' })).toBeVisible(); expect(screen.queryByRole('heading', { name: '告诉我目标，剩下的交给团队。' })).not.toBeInTheDocument();
  });
  it('opens the user-first and late-answer history from the report, including on a narrow screen', async () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    backend({ summary_reports: [summaryReport({ status: 'partial', decisions: [summaryDecision({ state: 'superseded', detail: '用户已先答，本轮答复未覆盖。' })] })], question_history: [summaryQuestion({ answer: '采用数据集 B', answered_by: 'user', answers: [{ command_id: 'first', text: '采用数据集 B', answered_by: 'user', answered_at_ms: 1000, effective: true }, { command_id: 'late', text: '采用数据集 A', answered_by: 'coordinator:claude-one', answered_at_ms: 2000, effective: false }] })] });
    await enter(); expect(screen.queryByRole('complementary', { name: '任务与执行者' })).not.toBeInTheDocument(); expect(screen.getByText('未覆盖先到答复')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '查看问题与答复' }));
    const dialog = within(screen.getByRole('dialog', { name: '问题与答复' })); expect(dialog.getByText('已生效答复 · 用户')).toBeVisible(); expect(dialog.getByText(/迟到答复（未覆盖）/)).toBeVisible(); expect(dialog.getByText('采用数据集 B')).toBeVisible(); expect(dialog.queryByLabelText('你的答复')).not.toBeInTheDocument();
  });
  it('keeps an open answer draft when a refreshed report records an effective coordinator answer', async () => {
    const question = summaryQuestion(); const { state } = backend({ pending_questions: [question], summary_reports: [summaryReport({ status: 'incomplete', decisions: [summaryDecision({ state: 'unanswered', detail: '本轮未给出答案。' })] })] });
    await enter(); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '主聊天草稿' } }); fireEvent.click(screen.getByRole('button', { name: '查看问题与答复' })); fireEvent.change(screen.getByLabelText('你的答复'), { target: { value: '仍在编辑的用户答复' } });
    state.project = { ...state.project, version: '2', pending_questions: [], summary_reports: [summaryReport()], question_history: [summaryQuestion({ answer: '采用 A', answered_by: 'coordinator:claude-one', answers: [{ command_id: 'coordinator-answer', text: '采用 A', answered_by: 'coordinator:claude-one', answered_at_ms: 1000, effective: true }] })] };
    fireEvent(window, new Event('focus')); await waitFor(() => expect(screen.getByLabelText('你的答复')).toBeDisabled()); expect(screen.getByLabelText('你的答复')).toHaveValue('仍在编辑的用户答复'); expect(screen.getByRole('button', { name: '提交答复' })).toBeDisabled(); expect(screen.getByText('采用 A')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '收起' })); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('主聊天草稿'); expect(screen.getByText('答复已生效')).toBeVisible();
  });
  it('submits a user answer to an unanswered report through the existing question command', async () => {
    const { transport } = backend({ project_id: 'project-answer', pending_questions: [summaryQuestion()], summary_reports: [summaryReport({ status: 'incomplete', decisions: [summaryDecision({ state: 'unanswered', detail: '' })] })] });
    const original = transport.getMockImplementation()!;
    transport.mockImplementation((input, init) => {
      const path = new URL(String(input), 'http://localhost').pathname;
      if (path.endsWith('/ui-drafts')) {
        if (init?.method === 'PUT') {
          const body = JSON.parse(String(init.body));
          return Promise.resolve(json({ project_id: 'project-answer', conversation_id: 'default', draft: { ...body, version: String(Number(body.expected_version) + 1), updated_at_ms: '1' } }));
        }
        return Promise.resolve(json({ project_id: 'project-answer', conversation_id: 'default', items: [] }));
      }
      return original(input, init);
    });
    await enter(); fireEvent.click(screen.getByRole('button', { name: '查看问题与答复' })); fireEvent.change(screen.getByLabelText('你的答复'), { target: { value: '采用数据集 C' } });
    await waitFor(() => expect(screen.getByRole('button', { name: '提交答复' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: '提交答复' }));
    await waitFor(() => expect(screen.queryByLabelText('你的答复')).not.toBeInTheDocument()); const answer = transport.mock.calls.find(([path]) => String(path).endsWith('/questions/question-one/answer'))!;
    expect(JSON.parse(String(answer[1]?.body))).toMatchObject({ command_id: expect.any(String), text: '采用数据集 C' });
  });
  it('opens the bound stale-review task without clearing the main-chat draft or confirming completion', async () => {
    const { transport } = backend({ summary_reports: [summaryReport({ status: 'partial', decisions: [summaryDecision({ kind: 'review', state: 'stale', question_id: null, submission_id: 'old-submission', outcome: 'accepted', detail: '任务已有新修订，本次未应用。' })] })] });
    await enter(); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '还要核查当前要求' } }); expect(screen.getByText('关联已过期 · 未应用')).toBeVisible(); expect(screen.queryByText('已登记验收通过')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '查看任务' })); expect((await screen.findAllByRole('heading', { name: '任务详情' }))[0]).toBeVisible(); await waitFor(() => expect(transport.mock.calls.some(([path]) => String(path).endsWith('/task-records/task-one'))).toBe(true));
    fireEvent.click(screen.getByRole('button', { name: '收起面板' })); await screen.findByRole('heading', { name: '审查实例' }); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('还要核查当前要求');
    expect(transport.mock.calls.filter(([path, init]) => init?.method !== 'GET' && String(path) !== '/api/v1/app/update/check').map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open']);
  });
  it('uses only the existing project resume control for paused pending decisions', async () => {
    const { state, transport } = backend({ status: 'paused', available_actions: ['resume'], summary_reports: [summaryReport({ status: 'pending', decisions: [summaryDecision({ state: 'pending', detail: '' })] })] });
    await enter(); expect(screen.getByText('项目已暂停。恢复推进后，服务会继续处理已保存的决定。')).toBeVisible(); expect(screen.queryByRole('button', { name: /批准|确认完成|重新汇总/ })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '继续对话' })); await waitFor(() => expect(state.project.status).toBe('idle')); expect(await screen.findByText('服务会继续处理已保存的决定，无需再次批准。')).toBeVisible();
    const writes = transport.mock.calls.filter(([path, init]) => init?.method !== 'GET' && String(path) !== '/api/v1/app/update/check'); expect(writes.map(([path]) => String(path))).toEqual(['/api/v1/projects/project-research/open', '/api/v1/projects/project-research/control']); expect(JSON.parse(String(writes[1][1]?.body))).toMatchObject({ action: 'resume', scope: { kind: 'project' } });
  });
  it('preserves the reading position and shows new-result feedback when only the report changes', async () => {
    const { state } = backend({ summary_reports: [summaryReport({ status: 'pending', decisions: [] })] }); await enter();
    const viewport = screen.getByLabelText('主对话消息'); Object.defineProperty(viewport, 'scrollHeight', { configurable: true, value: 1200 }); Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: 300 }); fireEvent.wheel(viewport, { deltaY: -120 }); viewport.scrollTop = 120; fireEvent.scroll(viewport);
    state.project = { ...state.project, version: '2', summary_reports: [summaryReport()] }; fireEvent(window, new Event('focus')); await screen.findByText('答复已生效');
    expect(viewport.scrollTop).toBe(120); const jump = await screen.findByRole('button', { name: '查看最新消息' }); expect(jump).toBeVisible(); fireEvent.click(jump); expect(viewport.scrollTop).toBe(1200);
  });
  it('keeps new report navigation locked while the original message command has an unknown result', async () => {
    const { state, transport } = backend(); state.failNextMessage = true; await enter(); fireEvent.change(screen.getByLabelText('发送给主控的消息'), { target: { value: '未知提交草稿' } }); fireEvent.click(screen.getByLabelText('发送消息'));
    await waitFor(() => expect(screen.getByRole('button', { name: '查看问题与答复' })).toBeDisabled());
    expect(screen.queryByRole('button', { name: '重试原请求' })).not.toBeInTheDocument();
    fireEvent(window, new Event('focus')); await waitFor(() => expect(screen.getByRole('button', { name: '重试原请求' })).toBeEnabled());
    expect(screen.getByRole('button', { name: '查看问题与答复' })).toBeDisabled(); expect(screen.getByRole('button', { name: '查看任务 · 比较方法' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '查看问题与答复' })); expect(screen.queryByRole('dialog')).not.toBeInTheDocument(); expect(screen.getByLabelText('发送给主控的消息')).toHaveValue('未知提交草稿');
    expect(transport.mock.calls.filter(([path, init]) => String(path).endsWith('/messages') && init?.method === 'POST')).toHaveLength(1);
  });
});
