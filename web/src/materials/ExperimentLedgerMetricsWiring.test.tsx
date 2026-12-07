import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiClient, type TaskDetail } from '../api';
import { material } from '../test/materialFixtures';
import IndependentReviewPanel from '../reviews/IndependentReviewPanel';
import type { IndependentReviews } from '../reviews/IndependentReviewTypes';
import ExperimentLedgerPanel from './ExperimentLedgerPanel';
import ExperimentLedgerReader from './ExperimentLedgerReader';
import type {
  ExperimentLedgerDocument,
  ExperimentLedgerEntry,
  ExperimentLedgerView,
} from './ExperimentLedgerTypes';
import type { MaterialView } from './types';

function makeActor(conversationId = 'default') {
  return {
    actor: { role: 'executor' as const, instance_id: 'exec-1' },
    project_id: 'proj-1',
    conversation_id: conversationId,
    source_turn_id: 'turn-1',
    at_ms: '1793126400000',
  };
}

function makeLedgerMaterial(doc: ExperimentLedgerDocument, version = '2'): MaterialView {
  return material({
    material_id: 'ledger-1',
    version,
    latest_version: version,
    title: '稀疏注意力实验台账',
    category: '实验记录',
    kind: 'markdown',
    content: {
      media_type: 'text/markdown',
      byte_length: '256',
      file_name: 'ledger.md',
      source_path: null,
      external_url: null,
      preview: 'text',
      text: `<!-- prismlab:experiment-ledger:v1 -->\n\n\`\`\`prismlab-experiment-ledger\n${JSON.stringify(doc)}\n\`\`\`\n`,
    },
  });
}

function makeProvenanceEntry(overrides: {
  entryId?: string;
  experiment?: string;
  metric?: string;
  value?: string;
  unit?: string | null;
  taskId?: string;
  runId?: string | null;
  sourceVersion?: string;
  conversationId?: string;
} = {}): ExperimentLedgerEntry {
  const conversationId = overrides.conversationId ?? 'default';
  const taskId = overrides.taskId ?? 'task-42';
  const runId = overrides.runId === undefined ? 'run-9' : overrides.runId;
  const sourceVersion = overrides.sourceVersion ?? '5';
  return {
    entry_id: overrides.entryId ?? 'entry-1',
    history: [
      {
        proposal_id: 'prop-1',
        values: {
          experiment: overrides.experiment ?? 'SparseAttn',
          metric: overrides.metric ?? 'accuracy',
          value: overrides.value ?? '0.913',
          unit: overrides.unit === undefined ? '%' : overrides.unit,
          statistic: 'mean',
          conditions: 'seed=42',
          conclusion: '按原运行记录。',
        },
        change_note: '记录主实验指标',
        acceptance_note: '核对原文后采纳',
        base: { material_id: 'ledger-1', version: '1' },
        result: { material_id: 'ledger-1', version: '2' },
        proposed_by: makeActor(conversationId),
        accepted_by: makeActor(conversationId),
        origin: taskId ? { task_id: taskId, run_id: runId, revision: 1 } : null,
        sources: [
          {
            project_id: 'proj-1',
            conversation_id: conversationId,
            material: { material_id: 'mat-table', version: sourceVersion },
            title: '结果表',
            origin: taskId ? { task_id: taskId, run_id: runId, revision: 1 } : null,
            shared_source: null,
          },
        ],
      },
    ],
  };
}

function makeTask(): TaskDetail {
  return {
    id: 'task-31',
    project_id: 'proj-1',
    coordinator_id: 'coord-1',
    version: '9',
    status: 'awaiting_review',
    control: 'active',
    current_revision: {
      number: 4,
      requirements: {
        goal: '验证稀疏注意力在长上下文上的准确率',
        work_scope: '只核对冻结的实验运行与材料版本',
        deliverables: ['结果表', '误差分析'],
        acceptance_criteria: ['每个指标绑定 Run、Task 与材料版本'],
      },
      reason: null,
    },
    revisions: [
      {
        number: 4,
        requirements: {
          goal: '验证稀疏注意力在长上下文上的准确率',
          work_scope: '只核对冻结的实验运行与材料版本',
          deliverables: ['结果表', '误差分析'],
          acceptance_criteria: ['每个指标绑定 Run、Task 与材料版本'],
        },
        reason: null,
      },
    ],
    runs: [
      {
        id: 'run-77',
        instance_id: 'exec-alpha',
        dispatched_revision: 4,
        adopted_revisions: [4],
        delivered: true,
        started: true,
        exit: 'succeeded',
        review_closed: false,
      },
    ],
    submissions: [
      {
        id: 'sub-8',
        run_id: 'run-77',
        revision: 4,
        summary: '完成两组长上下文运行，保存了结果表与误差分析。',
        artifacts: ['results/table.csv'],
        checks: ['指标核对通过'],
        remaining_work: [],
        outcome: 'completed',
      },
    ],
    run_count: 1,
    submission_count: 1,
    available_actions: [],
  };
}

function makeReviewsSnapshot(): IndependentReviews {
  return {
    task_id: 'task-31',
    task_version: '9',
    control: 'active',
    revision: 4,
    current_submission_id: 'sub-8',
    setting: {
      version: '3',
      enabled: true,
      reviewer_instance_id: 'reviewer-beta',
      changed_by: { role: 'user' },
      changed_at_ms: '1793126400000',
      change_note: '',
    },
    candidates: [
      {
        instance_id: 'reviewer-beta',
        label: '独立审查员',
        runtime: 'codex',
        eligible: true,
        available: true,
        reason: null,
      },
    ],
    items: [],
    total: 0,
    next_after: null,
    is_review_task: false,
    source_review_id: null,
  };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe('Wave 4 wiring: ExperimentMetricsStrip & researchStrategyPacks', () => {
  it('mounts ExperimentMetricsStrip in ExperimentLedgerReader with verbatim metrics and provenance, and stays absent when empty or untraceable', async () => {
    const user = userEvent.setup();
    const emptyDoc: ExperimentLedgerDocument = {
      schema: 'prismlab.experiment-ledger.v1',
      created_by: makeActor(),
      entries: [],
    };
    const emptyMat = makeLedgerMaterial(emptyDoc);
    const { rerender, container } = render(
      <ExperimentLedgerReader
        material={emptyMat}
        document={emptyDoc}
        projectId="proj-1"
      />,
    );
    expect(screen.queryByLabelText('实验指标')).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();

    const untraceableEntry = makeProvenanceEntry({ taskId: '', runId: null });
    const untraceableDoc: ExperimentLedgerDocument = { ...emptyDoc, entries: [untraceableEntry] };
    rerender(
      <ExperimentLedgerReader
        material={makeLedgerMaterial(untraceableDoc)}
        document={untraceableDoc}
        projectId="proj-1"
      />,
    );
    expect(screen.queryByLabelText('实验指标')).not.toBeInTheDocument();

    const recordedEntry = makeProvenanceEntry({
      experiment: 'SparseAttn',
      metric: 'accuracy',
      value: '0.913',
      unit: '%',
      taskId: 'task-42',
      runId: 'run-9',
      sourceVersion: '5',
    });
    const fullDoc: ExperimentLedgerDocument = { ...emptyDoc, entries: [recordedEntry] };
    const onOpenRun = vi.fn();
    const onOpenMaterial = vi.fn();

    rerender(
      <ExperimentLedgerReader
        material={makeLedgerMaterial(fullDoc)}
        document={fullDoc}
        projectId="proj-1"
        onOpenRun={onOpenRun}
        onOpenMaterial={onOpenMaterial}
      />,
    );

    const strip = screen.getByLabelText('实验指标');
    expect(strip).toBeInTheDocument();
    expect(strip).toHaveTextContent('SparseAttn · accuracy');
    expect(strip).toHaveTextContent('0.913');
    expect(strip).toHaveTextContent('%');
    expect(strip).toHaveTextContent('Run run-9');
    expect(strip).toHaveTextContent('Task task-42');
    expect(strip).toHaveTextContent('材料 v5');
    // No fabricated baseline delta, optimization direction, or unreported environment.
    expect(strip).not.toHaveTextContent(/改善|退化|持平|环境 /);
    expect(container.querySelector('[style]')).toBeNull();

    await user.click(screen.getByRole('button', { name: /查看 SparseAttn · accuracy 的来源/ }));
    expect(onOpenRun).toHaveBeenCalledTimes(1);
    expect(onOpenRun).toHaveBeenCalledWith('task-42', 'run-9');
    expect(onOpenMaterial).not.toHaveBeenCalled();
  });

  it('mounts ExperimentMetricsStrip inside ExperimentLedgerPanel when loaded entries have provenance and falls back to onOpenMaterial', async () => {
    const user = userEvent.setup();
    const doc: ExperimentLedgerDocument = {
      schema: 'prismlab.experiment-ledger.v1',
      created_by: makeActor('conv-1'),
      entries: [
        makeProvenanceEntry({
          experiment: 'Ablation',
          metric: 'F1',
          value: '88.4',
          unit: null,
          taskId: 'task-7',
          runId: 'run-3',
          sourceVersion: '11',
          conversationId: 'conv-1',
        }),
      ],
    };
    const mat = makeLedgerMaterial(doc, '4');
    const view: ExperimentLedgerView = {
      material: mat,
      document: doc,
      proposals: [],
      proposals_total: 0,
      proposals_pending: 0,
      proposals_next_after: null,
      pending_command_id: null,
      max_utf8_bytes: 65536,
    };

    const api = new ApiClient('synthetic', vi.fn()).forConversation('proj-1', 'conv-1');
    vi.spyOn(api, 'experimentLedger').mockReturnValue({
      read: vi.fn().mockResolvedValue(view),
      propose: vi.fn(),
      accept: vi.fn(),
      decline: vi.fn(),
      resume: vi.fn(),
    } as unknown as ReturnType<ApiClient['experimentLedger']>);

    const onOpenMaterial = vi.fn();
    render(
      <ExperimentLedgerPanel
        api={api}
        projectId="proj-1"
        material={mat}
        materials={[mat]}
        connected
        onOpenMaterial={onOpenMaterial}
        onFailure={vi.fn()}
      />,
    );

    const strip = await screen.findByLabelText('实验指标');
    expect(strip).toHaveTextContent('Ablation · F1');
    expect(strip).toHaveTextContent('88.4');
    expect(strip).toHaveTextContent('Run run-3');
    expect(strip).toHaveTextContent('Task task-7');
    expect(strip).toHaveTextContent('材料 v11');

    await user.click(screen.getByRole('button', { name: /查看 Ablation · F1 的来源/ }));
    expect(onOpenMaterial).toHaveBeenCalledWith({ material_id: 'mat-table', version: '11' });
  });

  it('forwards recorded environment_summary provenance verbatim when present without inventing one when absent', () => {
    const baseEntry = makeProvenanceEntry({
      entryId: 'entry-with-env',
      experiment: 'SparseAttn',
      metric: 'latency',
      value: '14.2',
      unit: 'ms',
      taskId: 'task-88',
      runId: 'run-12',
      sourceVersion: '6',
    });
    const entryWithEnv: ExperimentLedgerEntry = {
      ...baseEntry,
      history: [
        {
          ...baseEntry.history[0],
          environment_summary: 'A100 · CUDA 12.4',
        },
      ],
    };
    const doc: ExperimentLedgerDocument = {
      schema: 'prismlab.experiment-ledger.v1',
      created_by: makeActor(),
      entries: [entryWithEnv],
    };

    render(
      <ExperimentLedgerReader
        material={makeLedgerMaterial(doc)}
        document={doc}
        projectId="proj-1"
      />,
    );

    const strip = screen.getByLabelText('实验指标');
    expect(strip).toHaveTextContent('Run run-12');
    expect(strip).toHaveTextContent('Task task-88');
    expect(strip).toHaveTextContent('材料 v6');
    expect(strip).toHaveTextContent('环境 A100 · CUDA 12.4');
  });

  it('defaults IndependentReviewPanel to no strategy pack selected and applies optional dual-lens guidance on click', async () => {
    const user = userEvent.setup();
    const api = new ApiClient('synthetic', vi.fn()).forConversation('proj-1', 'conv-1');
    const requestSpy = vi.fn().mockResolvedValue({
      command_id: 'cmd-1',
      item: {
        request: {
          id: 'rev-1',
          command_id: 'cmd-1',
          source: {
            task_id: 'task-31',
            task_version: '9',
            revision: 4,
            submission_id: 'sub-8',
            run_id: 'run-77',
            instance_id: 'exec-alpha',
            coordinator_id: 'coord-1',
            requirements: makeTask().current_revision.requirements,
            summary: '完成两组长上下文运行，保存了结果表与误差分析。',
            artifacts: ['results/table.csv'],
            checks: ['指标核对通过'],
            remaining_work: [],
            outcome: 'completed',
            materials: [],
            material_details: [],
            implementation_instances: ['exec-alpha'],
          },
          reviewer_instance_id: 'reviewer-beta',
          setting_version: '3',
          review_task_id: 'task-review-1',
          requested_by: { role: 'user' },
          requested_at_ms: '1793126400000',
          receiver_coordinator_id: 'coord-1',
          creation_command: 'cmd-1',
          rule_ref: null,
          rule_exception: false,
          creation_result: { state: 'saved', task_id: 'task-review-1' },
        },
        target_current: true,
        reviewer_independent: true,
        review_task_version: '1',
        review_task_status: 'awaiting_authorization',
        creation_state: 'saved',
        hold_reason: null,
        report: null,
        report_applied: false,
        reports: [],
        applied_report_commands: [],
      },
      reviews: makeReviewsSnapshot(),
    });
    vi.spyOn(api, 'independentReview').mockReturnValue({
      read: vi.fn().mockResolvedValue(makeReviewsSnapshot()),
      settings: vi.fn(),
      request: requestSpy,
    } as unknown as ReturnType<ApiClient['independentReview']>);
    vi.spyOn(api, 'ruleEnforcement').mockResolvedValue({ version: '1', enabled: false });
    vi.spyOn(api, 'dispatchRules').mockResolvedValue({ items: [] });

    const { container } = render(
      <IndependentReviewPanel
        api={api}
        projectId="proj-1"
        task={makeTask()}
        connected
        onFailure={vi.fn()}
      />,
    );

    const requestBtn = await screen.findByRole('button', { name: '请求当前提交审查' });
    await user.click(requestBtn);

    expect(screen.getByText('可选审查视角：默认不启用')).toBeInTheDocument();
    const dualLensBtn = screen.getByRole('button', { name: '双面独立审稿（文本 + 图表）' });
    const literatureBtn = screen.getByRole('button', { name: '文献筛查与引用证据' });
    const reproBtn = screen.getByRole('button', { name: '实验复现与指标核对' });
    expect(dualLensBtn).toHaveAttribute('aria-pressed', 'false');
    expect(literatureBtn).toHaveAttribute('aria-pressed', 'false');
    expect(reproBtn).toHaveAttribute('aria-pressed', 'false');

    expect(screen.queryByLabelText(/^本地审查视角参考/)).not.toBeInTheDocument();
    expect(container.querySelector('[style]')).toBeNull();

    await user.click(dualLensBtn);
    expect(dualLensBtn).toHaveAttribute('aria-pressed', 'true');
    const guidancePreview = screen.getByLabelText(/^本地审查视角参考/) as HTMLTextAreaElement;
    expect(guidancePreview).toHaveAttribute('readonly');
    expect(guidancePreview.value).toContain('策略包：dual-lens-peer-review · 双面独立审稿（文本 + 图表）');
    expect(guidancePreview.value).toContain('## 文字面 · LLM');
    expect(guidancePreview.value).toContain('## 图表面 · VLM');
    expect(guidancePreview.value).toContain('源任务：task-31 · 要求 r4');
    expect(screen.getByRole('button', { name: '复制审查指引' })).toBeInTheDocument();

    // Toggling off hides the local reference guidance cleanly.
    await user.click(dualLensBtn);
    expect(dualLensBtn).toHaveAttribute('aria-pressed', 'false');
    expect(screen.queryByLabelText(/^本地审查视角参考/)).not.toBeInTheDocument();

    // Leaving no pack selected preserves exact default submission behavior.
    const submitBtn = await screen.findByRole('button', { name: '保存审查任务' });
    await waitFor(() => expect(submitBtn).not.toBeDisabled());
    await user.click(submitBtn);
    expect(requestSpy).toHaveBeenCalledTimes(1);
    expect(Object.keys(requestSpy.mock.calls[0][1]).sort()).toEqual([
      'command_id',
      'expected_setting_version',
      'expected_task_version',
      'revision',
      'submission_id',
    ]);
  });
});
