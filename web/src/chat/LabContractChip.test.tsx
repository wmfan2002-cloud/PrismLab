import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import RichMarkdown from './RichMarkdown';
import { TranscriptProvider } from './transcript/context';
import { classifyLabContractToken, formatShortContractId, splitTextWithLabContracts } from './labContractRefs';
import type { AgentInstance, WorkerCard } from './types';

const instances: AgentInstance[] = [
  {
    instance_id: 'auto-dsh',
    version: '1',
    label: 'DeepSeek Harness',
    runtime: 'dsh',
    model: 'deepseek-chat',
    roles: ['coordinator', 'executor'],
    availability: 'available',
    detail: null,
  },
  {
    instance_id: 'auto-grok-build',
    version: '1',
    label: 'Grok Build',
    runtime: 'grok-build',
    model: 'grok-code',
    roles: ['coordinator', 'executor'],
    availability: 'available',
    detail: null,
  },
];

const workers: WorkerCard[] = [
  {
    task_id: 'task-call-turn-0123456789abcdef0123456789abcdef-13-i0',
    run_id: 'run-call-turn-0123456789abcdef0123456789abcdef-13-i0',
    instance_id: 'auto-dsh',
    label: 'DeepSeek Harness',
    goal: '写入 dispatch-smoke-test.txt 验证文件',
    revision: 1,
    status: 'queued',
    delivered: false,
    started: false,
    exit: null,
    turn_state: null,
    submitted: false,
    summary: null,
    artifacts: [],
    checks: [],
    pending_question: null,
    current_revision: 1,
    current_goal: '写入 dispatch-smoke-test.txt 验证文件',
    task_version: '1',
    control: 'active',
    submission_id: null,
    submission_revision: null,
    remaining_work: [],
  },
];

describe('labContractRefs parser', () => {
  it('classifies PrismLab internal contract IDs and ignores ordinary prose words', () => {
    expect(classifyLabContractToken('task-call-turn-0123456789abcdef0123456789abcdef-13-i0')).toEqual({
      kind: 'task',
      id: 'task-call-turn-0123456789abcdef0123456789abcdef-13-i0',
    });
    expect(classifyLabContractToken('auto-dsh')).toEqual({
      kind: 'instance',
      id: 'auto-dsh',
    });
    expect(classifyLabContractToken('awaiting_review')).toEqual({
      kind: 'status',
      id: 'awaiting_review',
    });
    expect(classifyLabContractToken('task-runner')).toBeNull();
    expect(classifyLabContractToken('queued')).toBeNull();
    expect(formatShortContractId('task', 'task-call-turn-0123456789abcdef0123456789abcdef-13-i0')).toBe('#13-i0');
  });

  it('extracts contextual labelled statuses without matching inside URLs', () => {
    const segments = splitTextWithLabContracts('状态：queued，参考 https://example.com/auto-dsh/task-call-turn-1234567890abcdef');
    expect(segments.filter(item => item.kind === 'contract')).toEqual([
      { kind: 'contract', ref: { kind: 'status', id: 'queued' }, raw: 'queued' },
    ]);
  });
});

describe('RichMarkdown interactive Lab contract chips', () => {
  it('upgrades task IDs, agent instance IDs, and labelled statuses into clickable icon chips', () => {
    const onOpenTask = vi.fn();
    const markdown = [
      '已派发验证任务给 auto-dsh：',
      '',
      '- 任务：`task-call-turn-0123456789abcdef0123456789abcdef-13-i0`',
      '- 写入：仅 `dispatch-smoke-test.txt`，三行内容（executor: `auto-dsh`）',
      '- 状态：`queued`，等待启动',
    ].join('\n');

    render(
      <TranscriptProvider instances={instances} workers={workers} onOpenTask={onOpenTask}>
        <RichMarkdown text={markdown} />
      </TranscriptProvider>,
    );

    // Task ID becomes a clickable button showing the resolved task goal & status badge instead of raw hash.
    const taskChip = screen.getByRole('button', { name: /写入 dispatch-smoke-test/ });
    expect(taskChip).toBeInTheDocument();
    expect(screen.queryByText(/task-call-turn-0123456789abcdef0123456789abcdef-13-i0/)).not.toBeInTheDocument();

    fireEvent.click(taskChip);
    expect(onOpenTask).toHaveBeenCalledWith(
      'task-call-turn-0123456789abcdef0123456789abcdef-13-i0',
      'run-call-turn-0123456789abcdef0123456789abcdef-13-i0',
    );

    // Agent instance ID `auto-dsh` becomes a branded DeepSeek Harness chip (twice).
    const agentChips = screen.getAllByRole('button', { name: 'DeepSeek Harness' });
    expect(agentChips).toHaveLength(2);

    // Labelled status `queued` becomes a localized badge `排队中` (also shown on the task chip).
    expect(screen.getAllByText('排队中').length).toBeGreaterThanOrEqual(2);
  });

  it('never alters internal IDs inside fenced code blocks', () => {
    const markdown = [
      '```json',
      '{"task":"task-call-turn-0123456789abcdef0123456789abcdef-13-i0","executor":"auto-dsh"}',
      '```',
    ].join('\n');

    render(
      <TranscriptProvider instances={instances} workers={workers}>
        <RichMarkdown text={markdown} />
      </TranscriptProvider>,
    );

    expect(screen.queryByRole('button', { name: /DeepSeek Harness/ })).not.toBeInTheDocument();
    expect(screen.getByText(/task-call-turn-0123456789abcdef0123456789abcdef-13-i0/)).toBeInTheDocument();
  });
});
