import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, type TaskDetail } from '../api';
import type { IndependentReviews } from '../reviews/IndependentReviewTypes';
import { instances, project, worker } from '../test/chatFixtures';
import { activity, feedMessage, T0, turnView } from '../test/feedFixtures';
import { task } from '../test/fixtures';
import type { FeedResponse } from './feed/types';
import WorkerDetail from './WorkerDetail';

const webSrcFile = (relFromSrc: string) => (
  existsSync(resolve(process.cwd(), 'src', relFromSrc))
    ? resolve(process.cwd(), 'src', relFromSrc)
    : resolve(process.cwd(), 'web/src', relFromSrc)
);

function reply(overrides: Partial<FeedResponse> = {}): FeedResponse {
  return { rev: '0', more: false, messages: [], activities: [], turns: [], runs: [], ...overrides };
}

let convSeq = 0;
function mockWorkerBackend(options: {
  feedReply: FeedResponse;
  taskDetail?: TaskDetail;
  independentReviews?: IndependentReviews | Error | null;
}) {
  const conversationId = `artifact-inspector-wiring-conv-${++convSeq}`;
  const api = new ApiClient('key', undefined, 'p', conversationId);
  const child = new ApiClient('key', undefined, 'p', conversationId);
  vi.spyOn(api, 'forProject').mockReturnValue(child);
  vi.spyOn(api, 'uiDrafts').mockResolvedValue({ project_id: 'p', conversation_id: conversationId, items: [] });
  vi.spyOn(api, 'saveUiDraft').mockImplementation(async (_projectId, body) => ({
    project_id: 'p',
    conversation_id: conversationId,
    draft: {
      kind: body.kind,
      key: body.key,
      version: String(Number(body.expected_version) + 1),
      write_id: body.write_id,
      value: body.value,
      updated_at_ms: '1',
    },
  }));
  vi.spyOn(child, 'task').mockResolvedValue(options.taskDetail ?? task());
  vi.spyOn(api, 'feed').mockResolvedValue(options.feedReply);
  vi.spyOn(api, 'taskMaterials').mockResolvedValue({
    task_id: worker.task_id,
    task_version: '1',
    revision: 1,
    version: '1',
    inputs: [],
    editable: false,
    edit_blocker: null,
    runs: [],
    runs_total: 0,
    runs_next_after: null,
  });
  vi.spyOn(api, 'runMaterials').mockResolvedValue({
    task_id: worker.task_id,
    run_id: worker.run_id!,
    revision: 1,
    adopted_revision: 1,
    input_groups: [],
    input_groups_total: 0,
    input_groups_next_before: null,
    outputs: [],
    outputs_total: 0,
    outputs_next_after: null,
  });

  const readIndependentReview = vi.fn();
  if (options.independentReviews instanceof Error) {
    readIndependentReview.mockRejectedValue(options.independentReviews);
  } else if (options.independentReviews) {
    readIndependentReview.mockResolvedValue(options.independentReviews);
  } else {
    readIndependentReview.mockResolvedValue({
      task_id: worker.task_id,
      task_version: '1',
      control: 'active',
      revision: 1,
      current_submission_id: null,
      setting: {
        version: '1',
        enabled: false,
        reviewer_instance_id: null,
        changed_by: null,
        changed_at_ms: null,
        change_note: '',
      },
      candidates: [],
      items: [],
      total: 0,
      next_after: null,
      is_review_task: false,
      source_review_id: null,
    } satisfies IndependentReviews);
  }
  vi.spyOn(api, 'independentReview').mockReturnValue({
    read: readIndependentReview,
    settings: vi.fn(),
    request: vi.fn(),
  } as unknown as ReturnType<ApiClient['independentReview']>);

  return { api, readIndependentReview };
}

function sampleIndependentReviews(runId: string): IndependentReviews {
  const sourceBase = {
    task_id: worker.task_id,
    task_version: '2',
    revision: 1,
    submission_id: 'sub-1',
    instance_id: worker.instance_id!,
    coordinator_id: 'claude-one',
    requirements: task().current_revision.requirements,
    summary: '完成消融实验实现',
    artifacts: ['scripts/train_ablation.py', 'outputs/report.md'],
    checks: ['pytest -q'],
    remaining_work: [],
    outcome: 'completed' as const,
    materials: [],
    material_details: [],
    implementation_instances: [worker.instance_id!],
  };

  return {
    task_id: worker.task_id,
    task_version: '2',
    control: 'active',
    revision: 1,
    current_submission_id: 'sub-1',
    setting: {
      version: '1',
      enabled: true,
      reviewer_instance_id: 'claude-one',
      changed_by: { role: 'user' },
      changed_at_ms: String(T0),
      change_note: '启用独立审查',
    },
    candidates: [],
    items: [
      {
        request: {
          id: 'req-current',
          command_id: 'cmd-req-1',
          source: { ...sourceBase, run_id: runId },
          reviewer_instance_id: 'claude-one',
          setting_version: '1',
          review_task_id: 'review-task-1',
          requested_by: { role: 'user' },
          requested_at_ms: String(T0 + 5_000),
          receiver_coordinator_id: 'claude-one',
          creation_command: 'cmd-create-1',
          rule_ref: null,
          rule_exception: false,
          creation_result: { state: 'created' },
        },
        target_current: true,
        reviewer_independent: true,
        review_task_version: '1',
        review_task_status: 'completed',
        creation_state: 'saved',
        hold_reason: null,
        report: {
          command_id: 'cmd-rep-1',
          review_id: 'rev-ind-1',
          reviewer_instance_id: 'claude-one',
          review_run_id: 'review-run-1',
          review_revision: 1,
          reported_at_ms: String(T0 + 20_000),
          source_turn_id: 'turn-rev-1',
          recommendation: 'rework',
          summary: '发现 2 项独立审查意见。',
          findings: [
            {
              severity: 'critical',
              issue: 'DataLoader 未固定随机种子，实验无法复现。',
              evidence: ['scripts/train_ablation.py:42-55', 'worker_init_fn 未传入 seed'],
              suggestion: '在 worker_init_fn 中显式设置 numpy 与 torch 种子。',
            },
            {
              severity: 'minor',
              issue: '缺少最终 loss 曲线的图例说明。',
              evidence: ['outputs/report.md'],
              suggestion: '补充基线与消融组图例。',
            },
          ],
          submission_id: 'sub-1',
          submission_result: { state: 'applied', applied: true },
        },
        report_applied: true,
        reports: [],
        applied_report_commands: ['cmd-rep-1'],
      },
      {
        request: {
          id: 'req-other-run',
          command_id: 'cmd-req-2',
          source: { ...sourceBase, run_id: 'run-other-history' },
          reviewer_instance_id: 'claude-one',
          setting_version: '1',
          review_task_id: 'review-task-2',
          requested_by: { role: 'user' },
          requested_at_ms: String(T0 + 1_000),
          receiver_coordinator_id: 'claude-one',
          creation_command: 'cmd-create-2',
          rule_ref: null,
          rule_exception: false,
          creation_result: { state: 'created' },
        },
        target_current: false,
        reviewer_independent: true,
        review_task_version: '1',
        review_task_status: 'completed',
        creation_state: 'saved',
        hold_reason: null,
        report: {
          command_id: 'cmd-rep-other',
          review_id: 'rev-ind-other',
          reviewer_instance_id: 'claude-one',
          review_run_id: 'review-run-other',
          review_revision: 1,
          reported_at_ms: String(T0 + 2_000),
          source_turn_id: 'turn-rev-other',
          recommendation: 'rework',
          summary: '历史运行问题',
          findings: [
            {
              severity: 'major',
              issue: '其他历史运行的无关评审意见，不应混入当前运行。',
              evidence: [],
              suggestion: '仅属于 run-other-history。',
            },
          ],
          submission_id: 'sub-old',
          submission_result: { state: 'applied', applied: true },
        },
        report_applied: true,
        reports: [],
        applied_report_commands: ['cmd-rep-other'],
      },
    ],
    total: 2,
    next_after: null,
    is_review_task: false,
    source_review_id: null,
  };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe('WorkerDetail ArtifactInspector (C5-3) wiring', () => {
  it('toggles 五标签工件检查器 inside 产物 tab, switches all 5 tabs with real data & ::orx:: live metrics, and keeps zero [style]', async () => {
    const user = userEvent.setup();
    const onOpenFile = vi.fn();
    const onReferenceFile = vi.fn();

    const scoped = {
      task_id: worker.task_id,
      run_id: worker.run_id!,
      role: 'executor' as const,
      instance_id: worker.instance_id!,
    };

    const runTurn = turnView({
      ...scoped,
      id: 'turn-exp-1',
      session_id: 'native-sess-09',
      order: '1',
      revision: 1,
      state: 'completed',
      started_at_ms: T0,
      ended_at_ms: T0 + 15_000,
      observed_model: 'gpt-6.2-sol',
      observed_effort: 'high',
    });

    const editAct = activity({
      ...scoped,
      id: 'act-edit-1',
      turn_id: runTurn.id,
      order: '2',
      kind: 'file_change',
      tool_name: 'apply_patch',
      summary: '2 个文件',
      files: [
        { path: 'scripts/train_ablation.py', hidden: false, change: 'modified', additions: 38, deletions: 4, detail_id: null },
        { path: '.env.local', hidden: true, change: 'modified', additions: null, deletions: null, detail_id: null },
      ],
      flags: { private_file: true, unsupported_shape: false, hidden_fields: 0 },
      started_at_ms: T0 + 500,
      ended_at_ms: T0 + 1_000,
    });

    const cmdStep1 = activity({
      ...scoped,
      id: 'act-cmd-1',
      turn_id: runTurn.id,
      order: '3',
      kind: 'command',
      tool_name: 'shell',
      summary: 'python scripts/train_ablation.py --stage warmup',
      exit_code: 0,
      cwd: 'D:\\research\\exp',
      started_at_ms: T0 + 2_000,
      ended_at_ms: T0 + 2_000,
      output_preview: {
        text: [
          'Initializing ablation experiment...',
          '::orx:: status phase=training note="warmup complete"',
          '::orx:: metric step=1 loss=0.84 accuracy=0.62',
          '::orx:: progress done=10 total=100 unit=epochs',
        ].join('\n'),
        truncated: false,
        total_bytes: 180,
      },
    });

    const cmdStep2 = activity({
      ...scoped,
      id: 'act-cmd-2',
      turn_id: runTurn.id,
      order: '4',
      kind: 'command',
      tool_name: 'shell',
      summary: 'python scripts/train_ablation.py --stage eval',
      exit_code: 0,
      cwd: 'D:\\research\\exp',
      started_at_ms: T0 + 10_000,
      ended_at_ms: T0 + 12_000,
      output_preview: {
        text: [
          '::orx:: metric step=2 loss=0.39 accuracy=0.87',
          '::orx:: progress done=30 total=100 unit=epochs',
          '::orx:: artifact path=outputs/loss_curve.png kind=figure label="Loss 曲线"',
        ].join('\n'),
        truncated: false,
        total_bytes: 170,
      },
    });

    const runDetail = task({
      version: '2',
      runs: [
        {
          id: worker.run_id!,
          instance_id: worker.instance_id!,
          coordinator_id: 'claude-one',
          dispatched_revision: 1,
          adopted_revisions: [1],
          delivered: true,
          started: true,
          exit: 'succeeded',
          review_closed: false,
        },
      ],
      submissions: [
        {
          id: 'sub-1',
          run_id: worker.run_id!,
          revision: 1,
          summary: '完成消融实验并输出指标曲线',
          artifacts: ['scripts/train_ablation.py', 'outputs/report.md'],
          checks: ['pytest -q'],
          remaining_work: [],
        },
      ],
    });

    const { api, readIndependentReview } = mockWorkerBackend({
      taskDetail: runDetail,
      independentReviews: sampleIndependentReviews(worker.run_id!),
      feedReply: reply({
        rev: '10',
        turns: [runTurn],
        activities: [editAct, cmdStep1, cmdStep2],
        messages: [
          feedMessage({
            id: 'msg-user-1',
            sequence: '1',
            rev: '1',
            observed_at_ms: T0 + 100,
            author: 'user',
            instance_id: null,
            task_id: worker.task_id,
            run_id: worker.run_id!,
            kind: 'text',
            text: '请重点记录学习率预热阶段的 loss 与 accuracy。',
            delivery: 'processed',
            delivery_applicable: true,
            recipient: worker.instance_id!,
          }),
          feedMessage({
            id: 'msg-exec-1',
            sequence: '2',
            rev: '2',
            observed_at_ms: T0 + 13_000,
            author: 'executor',
            instance_id: worker.instance_id!,
            task_id: worker.task_id,
            run_id: worker.run_id!,
            kind: 'text',
            text: '已完成 30 个 epoch，验证准确率提升至 0.87。',
            delivery: 'processed',
            delivery_applicable: false,
            recipient: 'claude-one',
          }),
        ],
      }),
    });

    const { container } = render(
      <WorkerDetail
        api={api}
        projectId="p"
        project={project({ coordinator: { instance_id: 'claude-one', session_id: 'coord-sess' } })}
        connected
        worker={worker}
        instances={instances}
        onClose={vi.fn()}
        onFailure={vi.fn()}
        onOpenFile={onOpenFile}
        onReferenceFile={onReferenceFile}
      />,
    );

    await waitFor(() => expect(api.feed).toHaveBeenCalled());

    // Switch to 产物 tab: existing submissions remain intact, ArtifactInspector starts collapsed.
    await user.click(screen.getByRole('tab', { name: '产物' }));
    expect(await screen.findByText('完成消融实验并输出指标曲线')).toBeVisible();
    expect(screen.queryByRole('region', { name: '研究工件检查器' })).not.toBeInTheDocument();
    expect(readIndependentReview).not.toHaveBeenCalled();

    const toggle = screen.getByRole('button', { name: '五标签工件检查器' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // Expand 五标签工件检查器
    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(toggle).toHaveTextContent('收起工件检查器');

    const inspector = screen.getByRole('region', { name: '研究工件检查器' });
    expect(inspector).toBeVisible();
    await waitFor(() => expect(readIndependentReview).toHaveBeenCalledWith(worker.task_id));

    // 1. 代码 tab (active by default) — real file change + submission artifact, hidden private file excluded
    expect(within(inspector).getByText('scripts/train_ablation.py')).toBeVisible();
    expect(within(inspector).getByText('python')).toBeVisible();
    expect(within(inspector).getByText('+38')).toBeVisible();
    expect(within(inspector).getByText('-4')).toBeVisible();
    expect(within(inspector).getByText('outputs/report.md')).toBeVisible();
    expect(within(inspector).queryByText('.env.local')).not.toBeInTheDocument();

    const openButtons = within(inspector).getAllByRole('button', { name: '打开文件' });
    await user.click(openButtons[0]!);
    expect(onOpenFile).toHaveBeenCalledWith({ path: 'scripts/train_ablation.py' });
    const refButtons = within(inspector).getAllByRole('button', { name: '引用到对话' });
    await user.click(refButtons[0]!);
    expect(onReferenceFile).toHaveBeenCalledWith({ path: 'scripts/train_ablation.py' });
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // 2. 日志 tab — automatic ::orx:: experiment metric card, progress bar, factual ETA (35s), and SVG sparklines
    await user.click(within(inspector).getByRole('tab', { name: /^日志/ }));
    const orxCard = within(inspector).getByRole('region', { name: '::orx:: 实验指标卡' });
    expect(orxCard).toBeVisible();
    expect(within(orxCard).getByText('training')).toBeVisible();
    expect(within(orxCard).getByText('30 / 100 epochs')).toBeVisible();
    expect(within(orxCard).getByText('35s')).toBeVisible();
    const progressEl = within(orxCard).getByRole('progressbar', { name: '实验进度' });
    expect(progressEl).toHaveAttribute('value', '30');
    expect(progressEl).toHaveAttribute('max', '100');

    const polylines = orxCard.querySelectorAll('svg.ainsp-sparkline polyline');
    expect(polylines).toHaveLength(2);
    expect(polylines[0]!.getAttribute('points')).toMatch(/\d+\.\d,\d+\.\d \d+\.\d,\d+\.\d/);
    expect(within(orxCard).getByText('outputs/loss_curve.png')).toBeVisible();
    expect(within(inspector).getByText('Initializing ablation experiment...')).toBeVisible();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // 3. 消息 tab — real scoped run messages in chronological order
    await user.click(within(inspector).getByRole('tab', { name: /^消息/ }));
    const msgList = within(inspector).getByRole('tabpanel').querySelectorAll('li');
    expect(msgList).toHaveLength(2);
    expect(msgList[0]!.textContent).toContain('请重点记录学习率预热阶段的 loss 与 accuracy。');
    expect(msgList[1]!.textContent).toContain('已完成 30 个 epoch，验证准确率提升至 0.87。');
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // 4. 环境 tab — factual runtime, observed model, observed effort, workspace dir, run ID, session ID
    await user.click(within(inspector).getByRole('tab', { name: /^环境/ }));
    expect(within(inspector).getByText('Codex')).toBeVisible();
    expect(within(inspector).getByText('gpt-6.2-sol')).toBeVisible();
    expect(within(inspector).getByText('high')).toBeVisible();
    expect(within(inspector).getByText('D:\\research')).toBeVisible();
    expect(within(inspector).getByText('native-sess-09')).toBeVisible();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // 5. 评审 tab — real independent review findings scoped strictly to selected run + clickable file:line anchor
    await user.click(within(inspector).getByRole('tab', { name: /^评审/ }));
    expect(within(inspector).getByText('阻断 1')).toBeVisible();
    expect(within(inspector).getByText('次要 1')).toBeVisible();
    expect(within(inspector).getByText('DataLoader 未固定随机种子，实验无法复现。')).toBeVisible();
    expect(within(inspector).queryByText(/其他历史运行的无关评审意见/)).not.toBeInTheDocument();

    await user.click(within(inspector).getByRole('button', { name: 'scripts/train_ablation.py:42-55' }));
    expect(onOpenFile).toHaveBeenCalledWith({
      path: 'scripts/train_ablation.py',
      line: 42,
      endLine: 55,
    });
    expect(container.querySelectorAll('[style]')).toHaveLength(0);

    // Close via inspector header close button
    await user.click(within(inspector).getByRole('button', { name: '关闭研究工件检查器' }));
    expect(screen.queryByRole('region', { name: '研究工件检查器' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: '五标签工件检查器' })).toHaveAttribute('aria-expanded', 'false');
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('shows truthful empty and unreported states when no artifacts, ::orx:: logs, messages, model/effort, or reviews exist', async () => {
    const user = userEvent.setup();
    const onFailure = vi.fn();
    const { api } = mockWorkerBackend({
      feedReply: reply({ rev: '1' }),
      independentReviews: new Error('independent_review_unavailable'),
    });

    const { container } = render(
      <WorkerDetail
        api={api}
        projectId="p"
        project={project()}
        connected
        worker={worker}
        instances={instances}
        onClose={vi.fn()}
        onFailure={onFailure}
      />,
    );

    await waitFor(() => expect(api.feed).toHaveBeenCalled());
    await user.click(screen.getByRole('tab', { name: '产物' }));
    await user.click(screen.getByRole('button', { name: '五标签工件检查器' }));

    const inspector = screen.getByRole('region', { name: '研究工件检查器' });
    expect(within(inspector).getByText('当前运行暂无代码产物或文件改动记录。')).toBeVisible();

    await user.click(within(inspector).getByRole('tab', { name: '日志' }));
    expect(within(inspector).getByText('当前运行暂无执行日志或 ::orx:: 指标输出。')).toBeVisible();
    expect(within(inspector).queryByRole('region', { name: '::orx:: 实验指标卡' })).not.toBeInTheDocument();

    await user.click(within(inspector).getByRole('tab', { name: '消息' }));
    expect(within(inspector).getByText('当前运行暂无跨 Agent 协作消息记录。')).toBeVisible();

    await user.click(within(inspector).getByRole('tab', { name: '环境' }));
    expect(within(inspector).getAllByText('原生未报告').length).toBeGreaterThanOrEqual(2);

    await user.click(within(inspector).getByRole('tab', { name: '评审' }));
    expect(within(inspector).getByText('当前运行尚无独立评审记录。')).toBeVisible();

    // Optional independentReview error must degrade quietly without triggering onFailure.
    expect(onFailure).not.toHaveBeenCalled();
    expect(container.querySelectorAll('[style]')).toHaveLength(0);
  });

  it('keeps styles.css layer registration and WorkerDetail.tsx strictly compliant with CSP and cascade rules', () => {
    const stylesSource = readFileSync(webSrcFile('styles.css'), 'utf8');
    expect(stylesSource).toMatch(/@import\s+['"]\.\/artifacts\/artifact-inspector\.css['"]\s+layer\(components\);/);

    const workerDetailSource = readFileSync(webSrcFile('chat/WorkerDetail.tsx'), 'utf8');
    expect(workerDetailSource).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=\s*(?:\{|["'])/);
    expect(workerDetailSource).not.toMatch(/<style[\s>]/i);
    expect(workerDetailSource).not.toMatch(/\.style\.[A-Za-z_]/);
    expect(workerDetailSource).not.toMatch(/^\s*import\s+[^'"]*\.css['"]/m);
  });
});
