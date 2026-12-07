import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import type { ActivityDetail, ActivityDetailText } from '../chat/feed/types';
import { instances } from '../test/chatFixtures';
import TaskChanges from './TaskChanges';
import type { RegisteredTaskChanges } from './types';

const SAMPLE_DIFF = [
  'diff --git a/src/runner.ts b/src/runner.ts',
  'index 1111111..2222222 100644',
  '--- a/src/runner.ts',
  '+++ b/src/runner.ts',
  '@@ -10,4 +10,5 @@ export function runTask(timeout: number) {',
  ' export function runTask(timeout: number) {',
  '-  const effective = timeout || 1000;',
  '+  const effective = Math.max(timeout, 0);',
  '+  if (effective === 0) return null;',
  '   return execute(effective);',
].join('\n');

function setupApi(diffText = SAMPLE_DIFF) {
  const api = new ApiClient('tok');
  const registered: RegisteredTaskChanges = {
    task_id: 'task-1',
    run_id: 'run-1',
    items: [
      {
        path: 'src/runner.ts',
        changes: ['modified'],
        completed_operations: 1,
        unconfirmed_operations: 0,
        additions: 2,
        deletions: 1,
        latest_activity_id: 'act-1',
        latest_run_id: 'run-1',
        latest_turn_id: 'turn-1',
        latest_detail_id: 'detail-1',
      },
    ],
    examined_operations: 1,
    withheld_change_records: 0,
    truncated: false,
  };
  const activityDetail: ActivityDetail = {
    id: 'act-1',
    rev: '1',
    order: '1',
    turn_id: 'turn-1',
    instance_id: 'claude-one',
    role: 'executor',
    task_id: 'task-1',
    run_id: 'run-1',
    revision: 1,
    kind: 'file_change',
    tool_name: 'edit_file',
    summary: 'Updated src/runner.ts',
    status: 'completed',
    input: [],
    exit_code: 0,
    cwd: 'D:\\research',
    duration: { ms: 20, source: 'lab' },
    started_at_ms: 1000,
    ended_at_ms: 1020,
    files: [
      {
        path: 'src/runner.ts',
        hidden: false,
        change: 'modified',
        additions: 2,
        deletions: 1,
        detail_id: 'detail-1',
      },
    ],
    plan: null,
    approval_id: null,
    flags: { private_file: false, unsupported_shape: false, hidden_fields: 0 },
    output: null,
    details: [
      { id: 'detail-1', kind: 'diff', file_path: 'src/runner.ts', bytes: diffText.length, truncated: false },
    ],
  };
  const diffDetail: ActivityDetailText = {
    id: 'detail-1',
    kind: 'diff',
    file_path: 'src/runner.ts',
    text: diffText,
    truncated: false,
  };

  vi.spyOn(api, 'taskChanges').mockResolvedValue(registered);
  vi.spyOn(api, 'activity').mockResolvedValue(activityDetail);
  vi.spyOn(api, 'activityDetail').mockResolvedValue(diffDetail);
  return api;
}

describe('TaskChanges — DiffInlineReview integration (C4-2)', () => {
  it('defaults to read-only DiffView, toggles 行内评审, creates a line comment, and submits formatted review markdown', async () => {
    const api = setupApi();
    const onSubmitDiffReview = vi.fn<
      (payload: { filePath: string; markdown: string; targetId: string }) => string | void
    >(() => undefined);

    const { container } = render(
      <TaskChanges
        api={api}
        projectId="proj-1"
        taskId="task-1"
        runId="run-1"
        connected={true}
        instances={instances}
        onFailure={vi.fn()}
        onSubmitDiffReview={onSubmitDiffReview}
      />,
    );

    const diffButton = await screen.findByRole('button', { name: '最近登记差异' });
    fireEvent.click(diffButton);

    const toggleButton = await screen.findByRole('button', { name: '行内评审' });
    expect(toggleButton).toHaveAttribute('aria-pressed', 'false');
    expect(screen.queryByRole('region', { name: 'src/runner.ts 行内差异评审' })).not.toBeInTheDocument();

    fireEvent.click(toggleButton);

    expect(screen.getByRole('button', { name: '返回纯差异' })).toHaveAttribute('aria-pressed', 'true');
    const reviewRegion = screen.getByRole('region', { name: 'src/runner.ts 行内差异评审' });
    expect(reviewRegion).toBeVisible();
    expect(container.innerHTML).not.toMatch(/style=|<style/i);

    const targetSelect = screen.getByRole('combobox', { name: '评审发送对象' });
    expect(targetSelect).toHaveDisplayValue('发送给主控');
    fireEvent.change(targetSelect, { target: { value: 'claude-one' } });

    const lineButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    fireEvent.click(lineButtons[2]);

    const textarea = screen.getByRole('textbox', { name: '评审意见内容' });
    fireEvent.change(textarea, { target: { value: '这里应保留负数超时防御' } });
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));

    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));

    expect(onSubmitDiffReview).toHaveBeenCalledTimes(1);
    const payload = onSubmitDiffReview.mock.calls[0][0];
    expect(payload.filePath).toBe('src/runner.ts');
    expect(payload.targetId).toBe('claude-one');
    expect(payload.markdown).toContain('`src/runner.ts:L11`');
    expect(payload.markdown).toContain('这里应保留负数超时防御');
    expect(screen.getByText('已发送 src/runner.ts 的 1 条行内评审意见')).toBeVisible();

    fireEvent.click(screen.getByRole('button', { name: '返回纯差异' }));
    expect(screen.queryByRole('region', { name: 'src/runner.ts 行内差异评审' })).not.toBeInTheDocument();
  });

  it('gracefully copies formatted review markdown when onSubmitDiffReview is omitted', async () => {
    const api = setupApi();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    render(
      <TaskChanges
        api={api}
        projectId="proj-1"
        taskId="task-1"
        runId="run-1"
        connected={true}
        instances={instances}
        onFailure={vi.fn()}
      />,
    );

    fireEvent.click(await screen.findByRole('button', { name: '最近登记差异' }));
    fireEvent.click(await screen.findByRole('button', { name: '行内评审' }));

    const lineButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    fireEvent.click(lineButtons[2]);
    fireEvent.change(screen.getByRole('textbox', { name: '评审意见内容' }), {
      target: { value: '边界条件需补充单测' },
    });
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));

    await waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    expect(writeText.mock.calls[0][0]).toContain('边界条件需补充单测');
    expect(await screen.findByText(/已生成并复制 src\/runner\.ts 的 1 条行内评审/)).toBeVisible();
  });

  it('preserves inline review drafts and shows an alert Notice when async onSubmitDiffReview fails or returns an error', async () => {
    const api = setupApi();
    const onSubmitDiffReview = vi
      .fn()
      .mockRejectedValueOnce(new Error('发送给执行者失败：网络中断'))
      .mockResolvedValueOnce('运行已结束，请改为发送给主控');

    const parentEscapeSpy = vi.fn();
    const { container } = render(
      <div onKeyDown={parentEscapeSpy}>
        <TaskChanges
          api={api}
          projectId="proj-1"
          taskId="task-1"
          runId="run-1"
          connected={true}
          instances={instances}
          onFailure={vi.fn()}
          onSubmitDiffReview={onSubmitDiffReview}
        />
      </div>,
    );

    fireEvent.click(await screen.findByRole('button', { name: '最近登记差异' }));
    fireEvent.click(await screen.findByRole('button', { name: '行内评审' }));

    const lineButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    // Verify Esc inside composer stops propagation and doesn't reach parent drawer.
    fireEvent.click(lineButtons[2]);
    fireEvent.keyDown(screen.getByRole('textbox', { name: '评审意见内容' }), { key: 'Escape' });
    expect(parentEscapeSpy).not.toHaveBeenCalled();

    // Save a draft and attempt submission that rejects.
    fireEvent.click(lineButtons[2]);
    fireEvent.change(screen.getByRole('textbox', { name: '评审意见内容' }), {
      target: { value: '请勿丢弃此条评审意见' },
    });
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('发送给执行者失败：网络中断');
    expect(screen.getByText('1 条草稿')).toBeVisible();
    expect(container.querySelector('.diff-inline-review-draft-body')?.textContent).toBe('请勿丢弃此条评审意见');
    expect(screen.queryByText(/已发送 src\/runner\.ts/)).not.toBeInTheDocument();

    // Attempt submission that resolves to an error string.
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('运行已结束，请改为发送给主控');
    expect(screen.getByText('1 条草稿')).toBeVisible();
    expect(container.querySelector('.diff-inline-review-draft-body')?.textContent).toBe('请勿丢弃此条评审意见');
    expect(screen.queryByText(/已发送 src\/runner\.ts/)).not.toBeInTheDocument();
  });
});
