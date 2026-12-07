import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { instances, worker } from '../test/chatFixtures';
import type { WorkerCard } from './types';
import AgentRequestBubbleTray, {
  type AgentRequestBubbleTrayProps,
  type BubbledApproval,
  type BubbledQuestion,
} from './AgentRequestBubbleTray';

const sourcePath = (name: string) =>
  existsSync(resolve(process.cwd(), 'src/chat', name))
    ? resolve(process.cwd(), 'src/chat', name)
    : resolve(process.cwd(), 'web/src/chat', name);

function makeApproval(overrides: Partial<BubbledApproval> = {}): BubbledApproval {
  return {
    id: 'appr-1',
    task_id: 'task-one',
    instance_id: 'codex-one',
    kind: 'shell',
    summary: '运行 pytest tests/test_eval.py --offline',
    allow_available: true,
    deny_available: true,
    ...overrides,
  };
}

function makeQuestion(overrides: Partial<BubbledQuestion> = {}): BubbledQuestion {
  return {
    id: 'q-1',
    task_id: 'task-two',
    run_id: 'run-two',
    question: '是否保留原始数据集中的缺失值样本？',
    answer: null,
    ...overrides,
  };
}

const workers: WorkerCard[] = [
  { ...worker, task_id: 'task-one', instance_id: 'codex-one', label: '分析实例', current_goal: '运行回归测试' },
  { ...worker, task_id: 'task-two', run_id: 'run-two', instance_id: 'claude-one', label: '审查实例', current_goal: '清洗训练数据' },
];

function setup(overrides: Partial<AgentRequestBubbleTrayProps> = {}) {
  const onApprove = vi.fn();
  const onDeny = vi.fn();
  const onOpenApprovalDetail = vi.fn();
  const onAnswerQuestion = vi.fn();
  const onOpenQuestionDetail = vi.fn();

  const props: AgentRequestBubbleTrayProps = {
    approvals: [],
    questions: [],
    instances,
    workers,
    onApprove,
    onDeny,
    onOpenApprovalDetail,
    onAnswerQuestion,
    onOpenQuestionDetail,
    ...overrides,
  };

  const view = render(<AgentRequestBubbleTray {...props} />);
  return {
    onApprove,
    onDeny,
    onOpenApprovalDetail,
    onAnswerQuestion,
    onOpenQuestionDetail,
    props,
    view,
  };
}

afterEach(() => {
  vi.useRealTimers();
});

describe('AgentRequestBubbleTray', () => {
  it('returns null when there are no open approvals or questions (zero idle clutter)', () => {
    const closedQuestion = makeQuestion({ id: 'q-closed', answer: '已回答' });
    const cancelledQuestion = makeQuestion({ id: 'q-cancelled', closed_reason: 'cancelled' });
    const { view } = setup({ approvals: [], questions: [closedQuestion, cancelledQuestion] });

    expect(view.container.firstChild).toBeNull();
    expect(screen.queryByRole('region', { name: '待处理协作请求' })).not.toBeInTheDocument();
  });

  it('renders a single approval with risk/kind chips and triggers approve, deny, and detail callbacks', async () => {
    const user = userEvent.setup();
    const approval = makeApproval({
      id: 'appr-shell',
      kind: 'shell',
      summary: 'cargo test --offline',
    });
    const { onApprove, onDeny, onOpenApprovalDetail } = setup({ approvals: [approval] });

    expect(screen.getByText('1 项待处理')).toBeVisible();
    expect(screen.getByText('执行命令')).toBeVisible();
    expect(screen.getByText('高危执行')).toBeVisible();
    expect(screen.getByText('分析实例')).toBeVisible();
    expect(screen.getByText('cargo test --offline')).toBeVisible();
    // Single item renders cleanly without redundant tablist.
    expect(screen.queryByRole('tablist')).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: '批准' }));
    expect(onApprove).toHaveBeenCalledWith(approval);

    await user.click(screen.getByRole('button', { name: '拒绝' }));
    expect(onDeny).toHaveBeenCalledWith(approval);

    await user.click(screen.getByRole('button', { name: '查看详情' }));
    expect(onOpenApprovalDetail).toHaveBeenCalledWith(approval);
  });

  it('displays high-risk badge and concise warning hint for high_risk approvals without blocking quick approve or detail view', async () => {
    const user = userEvent.setup();
    const highRiskApproval = makeApproval({
      id: 'appr-high-risk-tool',
      kind: 'tool',
      summary: 'mcp__external__delete_records\n参数：[已脱敏预览]',
      allow_available: true,
      deny_available: true,
      high_risk: true,
      risk_warnings: [
        '调用外部删除工具，批准后可能不可逆地清除远端数据。',
        '参数中包含疑似敏感凭据，已做脱敏预览。',
      ],
    });
    const { onApprove, onOpenApprovalDetail, view } = setup({ approvals: [highRiskApproval] });

    expect(screen.getByText('高危执行')).toBeVisible();
    const riskHint = screen.getByRole('note', { name: '高危风险提示' });
    expect(riskHint).toHaveTextContent('调用外部删除工具，批准后可能不可逆地清除远端数据。');
    expect(riskHint).toHaveTextContent('另有 1 项风险提示');
    expect(view.container.querySelector('[style]')).toBeNull();

    const approveBtn = screen.getByRole('button', { name: '批准' });
    expect(approveBtn).toBeEnabled();
    await user.click(approveBtn);
    expect(onApprove).toHaveBeenCalledWith(highRiskApproval);

    await user.click(screen.getByRole('button', { name: '查看详情' }));
    expect(onOpenApprovalDetail).toHaveBeenCalledWith(highRiskApproval);
  });

  it('disables quick approve when execution_preview has blockers or requires plan/fine configuration via 查看详情', async () => {
    const user = userEvent.setup();
    const blockedPreviewApproval = makeApproval({
      id: 'appr-blocked',
      kind: 'dispatch',
      summary: '派发消融实验',
      execution_preview: {
        available: false,
        executable: false,
        expected_configuration: { instance_id: 'codex-one', model: 'gpt-6.2', coordinator_mode: 'fine', revision: 'r1' },
        blockers: [{ code: 'missing_key', message: '目标模型凭证未就绪' }],
        warnings: [],
      } as unknown as BubbledApproval['execution_preview'],
    });
    const { onApprove, onOpenApprovalDetail, view } = setup({ approvals: [blockedPreviewApproval] });

    const approveBtn = screen.getByRole('button', { name: '批准' });
    expect(approveBtn).toBeDisabled();
    expect(screen.getByText(/前置检查未通过：目标模型凭证未就绪/)).toBeVisible();
    await user.click(approveBtn);
    expect(onApprove).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: '查看详情' }));
    expect(onOpenApprovalDetail).toHaveBeenCalledWith(blockedPreviewApproval);

    view.rerender(
      <AgentRequestBubbleTray
        approvals={[makeApproval({ id: 'appr-plan-disabled', kind: 'plan', summary: '计划草案' })]}
        questions={[]}
        instances={instances}
        workers={workers}
        onApprove={onApprove}
        onOpenApprovalDetail={onOpenApprovalDetail}
        onOpenQuestionDetail={vi.fn()}
      />,
    );
    expect(screen.getByRole('button', { name: '批准' })).toBeDisabled();
    expect(screen.getByText(/含工作计划，请在详情中确认/)).toBeVisible();

    view.rerender(
      <AgentRequestBubbleTray
        approvals={[makeApproval({ id: 'appr-fine-pre', kind: 'dispatch', summary: 'Claude 精细授权', fine_preapproval: true })]}
        questions={[]}
        instances={instances}
        workers={workers}
        onApprove={onApprove}
        onOpenApprovalDetail={onOpenApprovalDetail}
        onOpenQuestionDetail={vi.fn()}
      />,
    );
    expect(screen.getByRole('button', { name: '批准' })).toBeDisabled();
    expect(screen.getByText(/含工具规则，请在详情中确认/)).toBeVisible();
  });

  it('shows a helpful hint when an approval carries five-domain fine rules or a plan', () => {
    const fineApproval = makeApproval({
      id: 'appr-fine',
      kind: 'dispatch',
      fine_domains: {
        rules: 'allow_in_scope',
        sandbox: 'ask',
        skill: 'ask',
        request_permissions: 'ask',
        mcp_elicitations: 'ask',
      },
    });
    const { view } = setup({ approvals: [fineApproval] });
    expect(screen.getByText(/含工具规则，请在详情中确认/)).toBeVisible();

    view.rerender(
      <AgentRequestBubbleTray
        approvals={[makeApproval({ id: 'appr-plan', kind: 'plan', summary: '研究计划草案' })]}
        questions={[]}
        instances={instances}
        workers={workers}
        onOpenApprovalDetail={vi.fn()}
        onOpenQuestionDetail={vi.fn()}
      />,
    );
    expect(screen.getByText(/含工作计划，请在详情中确认/)).toBeVisible();
  });

  it('renders a tabbed pill switcher for 2+ items and switches cleanly between approvals and questions', async () => {
    const user = userEvent.setup();
    const appr = makeApproval({ id: 'appr-1', summary: '运行脚本 A' });
    const quest = makeQuestion({
      id: 'q-1',
      question: '评测集按哪种比例切分？',
      options: [
        { label: '80 / 20 切分 (Recommended)' },
        { label: '90 / 10 切分' },
      ],
    });

    setup({ approvals: [appr], questions: [quest] });

    expect(screen.getByText('2 项待处理')).toBeVisible();
    const tablist = screen.getByRole('tablist', { name: '切换待处理请求' });
    expect(tablist).toBeVisible();

    const tabs = screen.getAllByRole('tab');
    expect(tabs).toHaveLength(2);
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    expect(tabs[0]).toHaveTextContent('待审批');
    expect(tabs[1]).toHaveAttribute('aria-selected', 'false');
    expect(tabs[1]).toHaveTextContent('待代答');

    // Switch to the second tab (question).
    await user.click(tabs[1]);
    expect(tabs[1]).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('评测集按哪种比例切分？')).toBeVisible();
    expect(screen.getByText('推荐')).toBeVisible();
  });

  it('auto-advances to the next pending item when the active item resolves and collapses to null when all resolve', async () => {
    const user = userEvent.setup();
    const itemA = makeApproval({ id: 'appr-a', summary: '请求 A' });
    const itemB = makeApproval({ id: 'appr-b', summary: '请求 B' });
    const itemC = makeQuestion({ id: 'q-c', question: '问题 C' });

    const { props, view } = setup({ approvals: [itemA, itemB], questions: [itemC] });

    // Select middle item B (index 1).
    await user.click(screen.getAllByRole('tab')[1]);
    expect(screen.getByText('请求 B')).toBeVisible();

    // Resolve B -> should auto-advance directly to next item C (not jump back to A).
    view.rerender(<AgentRequestBubbleTray {...props} approvals={[itemA]} questions={[itemC]} />);
    expect(screen.getByText('2 项待处理')).toBeVisible();
    expect(screen.getByText('问题 C')).toBeVisible();
    expect(screen.getAllByRole('tab')[1]).toHaveAttribute('aria-selected', 'true');

    // Resolve C -> falls back to remaining item A.
    view.rerender(<AgentRequestBubbleTray {...props} approvals={[itemA]} questions={[]} />);
    expect(screen.getByText('1 项待处理')).toBeVisible();
    expect(screen.getByText('请求 A')).toBeVisible();

    // Resolve last item A -> collapses cleanly to null.
    view.rerender(<AgentRequestBubbleTray {...props} approvals={[]} questions={[]} />);
    expect(view.container.firstChild).toBeNull();
  });

  it('guards non-live / exited processes by disabling Approve/Decline and showing a clear Chinese hint while keeping detail view accessible', async () => {
    const user = userEvent.setup();
    const deadApproval = makeApproval({ id: 'appr-dead', live: false, summary: '已结束进程的命令' });
    const { onApprove, onDeny, onOpenApprovalDetail } = setup({ approvals: [deadApproval] });

    expect(screen.getByRole('status')).toHaveTextContent('执行进程已结束，无法直接审批');
    expect(screen.getByRole('button', { name: '批准' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '拒绝' })).toBeDisabled();

    const detailBtn = screen.getByRole('button', { name: '查看详情' });
    expect(detailBtn).toBeEnabled();
    await user.click(detailBtn);
    expect(onOpenApprovalDetail).toHaveBeenCalledWith(deadApproval);
    expect(onApprove).not.toHaveBeenCalled();
    expect(onDeny).not.toHaveBeenCalled();
  });

  it('infers dead-process guard from exited WorkerCard and disables inline question submission', () => {
    const exitedWorker: WorkerCard = { ...workers[1], exit: 'failed' };
    const deadQuestion = makeQuestion({ id: 'q-dead', task_id: exitedWorker.task_id });

    setup({
      questions: [deadQuestion],
      workers: [workers[0], exitedWorker],
    });

    expect(screen.getByRole('status')).toHaveTextContent('执行进程已结束，无法直接答复');
    expect(screen.getByLabelText('快捷回复')).toBeDisabled();
    expect(screen.getByRole('button', { name: '发送答复' })).toBeDisabled();
    expect(screen.getByRole('button', { name: '打开完整回复（支持附件）' })).toBeEnabled();
  });

  it('renders ChoiceDecisionCard inline for structured questions and forwards choice & custom answers', async () => {
    const user = userEvent.setup();
    const structuredQuestion = makeQuestion({
      id: 'q-choice',
      question: '请选择归一化方式',
      options: [
        { label: 'LayerNorm (Recommended)', description: '更稳定' },
        { label: 'RMSNorm', description: '更快' },
      ],
      allow_custom: true,
    });

    const { onAnswerQuestion, onOpenQuestionDetail } = setup({ questions: [structuredQuestion] });

    expect(screen.getByText('推荐')).toBeVisible();
    await user.click(screen.getByRole('radio', { name: /LayerNorm/ }));
    await user.click(screen.getByRole('button', { name: '确认选择' }));

    await waitFor(() =>
      expect(onAnswerQuestion).toHaveBeenCalledWith(structuredQuestion, 'LayerNorm (Recommended)'),
    );

    // Custom fallback inside ChoiceDecisionCard also works.
    await user.type(screen.getByLabelText('自定义答复'), '使用 GroupNorm');
    await user.keyboard('{Enter}');
    await waitFor(() =>
      expect(onAnswerQuestion).toHaveBeenCalledWith(structuredQuestion, '使用 GroupNorm'),
    );

    await user.click(screen.getByRole('button', { name: '打开完整回复（支持附件）' }));
    expect(onOpenQuestionDetail).toHaveBeenCalledWith(structuredQuestion);
  });

  it('supports quick inline text replies and attachment detail handoff for open-text questions', async () => {
    const user = userEvent.setup();
    const openQuestion = makeQuestion({ id: 'q-open', question: '请提供目标评估指标阈值' });
    const { onAnswerQuestion, onOpenQuestionDetail } = setup({ questions: [openQuestion] });

    const input = screen.getByLabelText('快捷回复');
    await user.type(input, 'F1 >= 0.85');
    await user.click(screen.getByRole('button', { name: '发送答复' }));

    await waitFor(() => expect(onAnswerQuestion).toHaveBeenCalledWith(openQuestion, 'F1 >= 0.85'));
    expect(input).toHaveValue('');

    await user.click(screen.getByRole('button', { name: '打开完整回复（支持附件）' }));
    expect(onOpenQuestionDetail).toHaveBeenCalledWith(openQuestion);
  });

  it('protects newly opened approvals with a first-frame stray-key gate and NEVER runs an auto-deny countdown', () => {
    vi.useFakeTimers();
    const approval = makeApproval({ id: 'appr-gate' });
    const { onApprove, onDeny } = setup({ approvals: [approval], confirmGuardMs: 350 });

    const approveBtn = screen.getByRole('button', { name: '批准' });
    approveBtn.focus();

    // Stray Enter during the opening frame is swallowed and shows a non-punitive hint.
    fireEvent.keyDown(approveBtn, { key: 'Enter' });
    expect(onApprove).not.toHaveBeenCalled();
    expect(screen.getByRole('status')).toHaveTextContent('按键已忽略，请核对后再确认');

    // Advance 10 full minutes: gate arms, NO countdown appears, NO auto-deny ever fires!
    act(() => {
      vi.advanceTimersByTime(600_000);
    });
    expect(onDeny).not.toHaveBeenCalled();
    expect(onApprove).not.toHaveBeenCalled();
    expect(screen.queryByText(/倒计时|秒后自动|auto-deny/i)).not.toBeInTheDocument();

    // Fresh pointer click / decision works cleanly once the user is ready.
    fireEvent.click(approveBtn);
    expect(onApprove).toHaveBeenCalledWith(approval);
  });

  it('keeps strict CSP & token-only CSS invariants across TSX and stylesheet', () => {
    const tsx = readFileSync(sourcePath('AgentRequestBubbleTray.tsx'), 'utf8');
    const css = readFileSync(sourcePath('agent-request-tray.css'), 'utf8');

    expect(tsx).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=/);
    expect(tsx).not.toMatch(/<style[\s>]/i);
    expect(tsx).not.toMatch(/\.css['"]/);
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(css).not.toMatch(/\brgba?\s*\(/i);
    expect(css).not.toMatch(/font-weight\s*:\s*(?:[6-9]00|bold|semibold)/i);
  });
});
