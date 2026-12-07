import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';
import DiffInlineReview, {
  formatDiffReviewMarkdown,
  parseUnifiedDiffLines,
  type DiffInlineReviewDraft,
} from './DiffInlineReview';

const SAMPLE_UNIFIED_DIFF = [
  'diff --git a/src/runner.ts b/src/runner.ts',
  'index 1111111..2222222 100644',
  '--- a/src/runner.ts',
  '+++ b/src/runner.ts',
  '@@ -10,5 +10,6 @@ export function runTask(timeout: number) {',
  ' export function runTask(timeout: number) {',
  '-  const effective = timeout || 1000;',
  '+  const effective = Math.max(timeout, 0);',
  '+  if (effective === 0) return null;',
  '   return execute(effective);',
  ' }',
  '\\ No newline at end of file',
].join('\n');

const LONG_UNIFIED_DIFF = [
  '@@ -1,12 +1,12 @@',
  ' line 1',
  ' line 2',
  '-line 3 old',
  '+line 3 new',
  ' line 4',
  ' line 5',
  ' line 6',
  ' line 7',
  ' line 8',
  ' line 9',
  ' line 10',
  ' line 11',
  ' line 12',
].join('\n');

describe('parseUnifiedDiffLines', () => {
  it('parses standard unified diff headers, hunks, additions, deletions, context, and no-newline meta', () => {
    const rows = parseUnifiedDiffLines(SAMPLE_UNIFIED_DIFF);

    expect(rows.map(row => row.kind)).toEqual([
      'meta',
      'meta',
      'meta',
      'meta',
      'hunk',
      'context',
      'del',
      'add',
      'add',
      'context',
      'context',
      'meta',
    ]);

    expect(rows[4]).toMatchObject({
      kind: 'hunk',
      oldLine: null,
      newLine: null,
      text: '@@ -10,5 +10,6 @@ export function runTask(timeout: number) {',
    });
    expect(rows[5]).toMatchObject({ kind: 'context', oldLine: 10, newLine: 10, text: 'export function runTask(timeout: number) {' });
    expect(rows[6]).toMatchObject({ kind: 'del', oldLine: 11, newLine: null, text: '  const effective = timeout || 1000;' });
    expect(rows[7]).toMatchObject({ kind: 'add', oldLine: null, newLine: 11, text: '  const effective = Math.max(timeout, 0);' });
    expect(rows[8]).toMatchObject({ kind: 'add', oldLine: null, newLine: 12, text: '  if (effective === 0) return null;' });
    expect(rows[9]).toMatchObject({ kind: 'context', oldLine: 12, newLine: 13, text: '  return execute(effective);' });
    expect(rows[10]).toMatchObject({ kind: 'context', oldLine: 13, newLine: 14, text: '}' });
    expect(rows[11]).toMatchObject({ kind: 'meta', oldLine: null, newLine: null, text: '\\ No newline at end of file' });

    const uniqueIds = new Set(rows.map(row => row.id));
    expect(uniqueIds.size).toBe(rows.length);
  });

  it('handles empty, plain-text, and malformed diffs gracefully as numbered context rows', () => {
    expect(parseUnifiedDiffLines('')).toEqual([]);

    const plain = parseUnifiedDiffLines('const a = 1;\r\nconst b = 2;\r\n');
    expect(plain).toEqual([
      { id: 'diff-line-0', kind: 'context', oldLine: 1, newLine: 1, text: 'const a = 1;' },
      { id: 'diff-line-1', kind: 'context', oldLine: 2, newLine: 2, text: 'const b = 2;' },
    ]);

    const malformed = parseUnifiedDiffLines('@@ invalid hunk @@\n+not a real diff\n-still context');
    expect(malformed).toHaveLength(3);
    expect(malformed.every(row => row.kind === 'context')).toBe(true);
    expect(malformed.map(row => row.newLine)).toEqual([1, 2, 3]);
    expect(malformed.map(row => row.oldLine)).toEqual([1, 2, 3]);
  });
});

describe('formatDiffReviewMarkdown', () => {
  it('formats single-line and range anchors, severity badges, code excerpts, and comments cleanly', () => {
    expect(formatDiffReviewMarkdown('src/runner.ts', [])).toBe('');

    const drafts: DiffInlineReviewDraft[] = [
      {
        id: 'd-1',
        startLine: 15,
        endLine: 11, // intentionally reversed to verify normalization
        side: 'new',
        excerpt: '+  const effective = Math.max(timeout, 0);\n+  if (effective === 0) return null;',
        comment: '超时为 0 时直接返回 null 会跳过清理回调。',
        severity: 'blocker',
      },
      {
        id: 'd-2',
        startLine: 24,
        endLine: 24,
        side: 'new',
        excerpt: ' return execute(effective);',
        comment: '建议补充重试边界测试。',
        severity: 'suggestion',
      },
      {
        id: 'd-3',
        startLine: 11,
        endLine: 11,
        side: 'old',
        excerpt: '-  const effective = timeout || 1000;',
        comment: '确认旧逻辑默认 1000ms 的调用方已同步更新。',
      },
    ];

    const markdown = formatDiffReviewMarkdown('src/runner.ts', drafts);
    expect(markdown).toContain('### 代码评审意见：`src/runner.ts`（共 3 条）');
    expect(markdown).toContain('1. **`src/runner.ts:L11-L15`** · **[阻塞]**');
    expect(markdown).toContain('```diff\n+  const effective = Math.max(timeout, 0);\n+  if (effective === 0) return null;\n```');
    expect(markdown).toContain('超时为 0 时直接返回 null 会跳过清理回调。');
    expect(markdown).toContain('2. **`src/runner.ts:L24`** · **[建议]**');
    expect(markdown).toContain('3. **`src/runner.ts:L11`**（旧版本）');
    expect(markdown).not.toContain('3. **`src/runner.ts:L11`**（旧版本） · **[');
  });
});

describe('DiffInlineReview', () => {
  it('supports adding, editing, deleting inline comments, IME-guarded Ctrl/Cmd+Enter, and Esc cancel', () => {
    const onSubmitReview = vi.fn();
    const { container } = render(
      <DiffInlineReview
        filePath="src/runner.ts"
        diffText={SAMPLE_UNIFIED_DIFF}
        onSubmitReview={onSubmitReview}
      />,
    );

    // Header shows file path, +2 / −1 stats, 0 draft badge, default coordinator target, disabled submit.
    expect(screen.getByText('src/runner.ts')).toBeVisible();
    expect(screen.getByText('+2')).toBeVisible();
    expect(screen.getByText('−1')).toBeVisible();
    expect(screen.getByText('0 条草稿')).toBeVisible();
    expect(screen.getByRole('combobox', { name: '评审发送对象' })).toHaveValue('coordinator');
    expect(screen.getByRole('button', { name: '汇总发送评审 (0)' })).toBeDisabled();

    // Open composer on added line 12 (second '+' line).
    const addButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    // Code rows in SAMPLE_UNIFIED_DIFF: L10(ctx), L11(del), L11(add), L12(add), L13(ctx), L14(ctx) -> index 3 is L12(add).
    fireEvent.click(addButtons[3]);

    const textarea = screen.getByRole('textbox', { name: '评审意见内容' });
    fireEvent.change(textarea, { target: { value: '需要抛出明确错误而不是返回 null' } });

    // Select severity tag "阻塞".
    fireEvent.click(screen.getByRole('button', { name: '阻塞' }));
    expect(screen.getByRole('button', { name: '阻塞' })).toHaveAttribute('aria-pressed', 'true');

    // IME composing Ctrl+Enter MUST be ignored.
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true, isComposing: true, keyCode: 229 });
    expect(screen.getByText('0 条草稿')).toBeVisible();
    expect(screen.getByRole('textbox', { name: '评审意见内容' })).toBeVisible();

    // Non-composing Ctrl+Enter saves the draft.
    fireEvent.keyDown(textarea, { key: 'Enter', ctrlKey: true });
    expect(screen.getByText('1 条草稿')).toBeVisible();
    expect(screen.getByRole('button', { name: '汇总发送评审 (1)' })).toBeEnabled();
    expect(screen.queryByRole('textbox', { name: '评审意见内容' })).toBeNull();
    expect(container.querySelector('.diff-inline-review-draft-body')?.textContent).toBe('需要抛出明确错误而不是返回 null');

    // Open composer on L13 and cancel via Esc.
    fireEvent.click(addButtons[4]);
    const secondTextarea = screen.getByRole('textbox', { name: '评审意见内容' });
    fireEvent.change(secondTextarea, { target: { value: '临时未保存意见' } });
    fireEvent.keyDown(secondTextarea, { key: 'Escape' });
    expect(screen.queryByRole('textbox', { name: '评审意见内容' })).toBeNull();
    expect(screen.getByText('1 条草稿')).toBeVisible();

    // Edit existing draft and save via Cmd+Enter (metaKey).
    fireEvent.click(screen.getByRole('button', { name: '编辑 L12 评审草稿' }));
    const editTextarea = screen.getByRole('textbox', { name: '评审意见内容' });
    expect(editTextarea).toHaveValue('需要抛出明确错误而不是返回 null');
    fireEvent.change(editTextarea, { target: { value: '改为抛出 InvalidTimeoutError' } });
    fireEvent.click(screen.getByRole('button', { name: '问题' }));
    fireEvent.keyDown(editTextarea, { key: 'Enter', metaKey: true });
    expect(container.querySelector('.diff-inline-review-draft-body')?.textContent).toBe('改为抛出 InvalidTimeoutError');
    expect(screen.getAllByText('问题').length).toBeGreaterThanOrEqual(1);

    // Delete the draft.
    fireEvent.click(screen.getByRole('button', { name: '删除 L12 评审草稿' }));
    expect(screen.getByText('0 条草稿')).toBeVisible();
    expect(screen.getByRole('button', { name: '汇总发送评审 (0)' })).toBeDisabled();

    // Strict CSP invariant: zero inline style attributes anywhere.
    expect(container.querySelector('[style]')).toBeNull();
  });

  it('supports Shift+Click contiguous range anchoring (including reversed selection), caps excerpt at 8 lines, and highlights lines on click', () => {
    const onSubmitReview = vi.fn();
    const { container } = render(
      <DiffInlineReview
        filePath="src/long.ts"
        diffText={LONG_UNIFIED_DIFF}
        targets={[
          { id: 'coordinator', label: '发送给主控' },
          { id: 'worker-codex', label: '发给执行者 · Codex' },
        ]}
        onSubmitReview={onSubmitReview}
      />,
    );

    const addButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    // Reverse Shift+Click: start at last code row (L12, index 12) then Shift+Click L2 (index 1).
    // That spans 12 code rows (L2..L12 including del+add on L3), verifying both normalization and <= 8 line cap.
    fireEvent.click(addButtons[12]);
    fireEvent.click(addButtons[1], { shiftKey: true });

    expect(screen.getByText('L2-L12')).toBeVisible();
    expect(screen.getByText(/已截取前 8 行/)).toBeVisible();

    const textarea = screen.getByRole('textbox', { name: '评审意见内容' });
    fireEvent.change(textarea, { target: { value: '这段区间逻辑过长，建议拆分函数。' } });
    fireEvent.click(screen.getByRole('button', { name: '建议' }));
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));

    // Add a second single-line draft on L1 so highlight shifts away from L2-L12, then click L2-L12 queue pill to re-highlight.
    fireEvent.click(addButtons[0]);
    const secondBox = screen.getByRole('textbox', { name: '评审意见内容' });
    fireEvent.change(secondBox, { target: { value: '首行注释需同步更新' } });
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));

    const queue = screen.getByRole('list', { name: '待发送评审草稿队列' });
    const rangeQueuePill = within(queue).getByRole('button', { name: /L2-L12/ });
    expect(rangeQueuePill).toHaveAttribute('aria-pressed', 'false');

    fireEvent.click(rangeQueuePill);
    expect(rangeQueuePill).toHaveAttribute('aria-pressed', 'true');
    const highlightedRows = container.querySelectorAll('tr.diff-inline-review-row[data-highlighted="true"]');
    expect(highlightedRows.length).toBeGreaterThanOrEqual(11);

    // Switch target recipient and submit batch review.
    const select = screen.getByRole('combobox', { name: '评审发送对象' });
    fireEvent.change(select, { target: { value: 'worker-codex' } });
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (2)' }));

    expect(onSubmitReview).toHaveBeenCalledTimes(1);
    const payload = onSubmitReview.mock.calls[0][0];
    expect(payload.targetId).toBe('worker-codex');
    expect(payload.drafts).toHaveLength(2);
    expect(payload.drafts[0].startLine).toBe(2);
    expect(payload.drafts[0].endLine).toBe(12);
    expect(payload.drafts[0].severity).toBe('suggestion');
    expect(payload.drafts[0].excerpt.split('\n').length).toBeLessThanOrEqual(8);
    expect(payload.markdown).toContain('**`src/long.ts:L2-L12`** · **[建议]**');
    expect(payload.markdown).toContain('这段区间逻辑过长，建议拆分函数。');
    expect(payload.markdown).toContain('**`src/long.ts:L1`**');
    expect(payload.markdown).toContain('首行注释需同步更新');
  });

  it('supports Shift+Click on diff rows directly while composing and renders empty/plain-text diffs safely', () => {
    const { container, rerender } = render(
      <DiffInlineReview
        filePath="src/plain.txt"
        diffText={'alpha line\nbeta line\ngamma line'}
      />,
    );

    const addButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    expect(addButtons).toHaveLength(3);
    fireEvent.click(addButtons[0]);

    const gammaRow = container.querySelector('tr[data-row-id="diff-line-2"]');
    expect(gammaRow).not.toBeNull();
    fireEvent.click(gammaRow!, { shiftKey: true });
    expect(screen.getByText('L1-L3')).toBeVisible();

    rerender(<DiffInlineReview filePath="src/empty.ts" diffText="" />);
    expect(screen.getByText('当前没有可评审的差异内容。')).toBeVisible();
  });

  it('supports controlled drafts mode with external state management', () => {
    const onSubmitReview = vi.fn();

    function ControlledHarness() {
      const [drafts, setDrafts] = useState<DiffInlineReviewDraft[]>([
        {
          id: 'ext-1',
          startLine: 11,
          endLine: 12,
          side: 'new',
          excerpt: '+  const effective = Math.max(timeout, 0);\n+  if (effective === 0) return null;',
          comment: '外部传入的受控评审草稿',
          severity: 'issue',
        },
      ]);
      return (
        <DiffInlineReview
          filePath="src/runner.ts"
          diffText={SAMPLE_UNIFIED_DIFF}
          drafts={drafts}
          onDraftsChange={setDrafts}
          onSubmitReview={onSubmitReview}
        />
      );
    }

    const { container } = render(<ControlledHarness />);
    expect(screen.getByText('1 条草稿')).toBeVisible();
    expect(container.querySelector('.diff-inline-review-draft-body')?.textContent).toBe('外部传入的受控评审草稿');

    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));
    expect(onSubmitReview).toHaveBeenCalledWith(
      expect.objectContaining({
        targetId: 'coordinator',
        drafts: [expect.objectContaining({ id: 'ext-1', startLine: 11, endLine: 12 })],
      }),
    );

    fireEvent.click(screen.getByRole('button', { name: '删除 L11-L12 评审草稿' }));
    expect(screen.getByText('0 条草稿')).toBeVisible();
  });

  it('stops Escape propagation in the inline composer so parent drawers or modals are never closed', () => {
    const parentKeyDown = vi.fn();
    const documentKeyDown = vi.fn();
    document.addEventListener('keydown', documentKeyDown);

    try {
      render(
        <div onKeyDown={parentKeyDown}>
          <DiffInlineReview
            filePath="src/runner.ts"
            diffText={SAMPLE_UNIFIED_DIFF}
          />
        </div>,
      );

      const addButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
      fireEvent.click(addButtons[2]);
      const textarea = screen.getByRole('textbox', { name: '评审意见内容' });

      fireEvent.keyDown(textarea, { key: 'Escape' });

      expect(screen.queryByRole('textbox', { name: '评审意见内容' })).toBeNull();
      expect(parentKeyDown).not.toHaveBeenCalled();
      expect(documentKeyDown).not.toHaveBeenCalled();
    } finally {
      document.removeEventListener('keydown', documentKeyDown);
    }
  });

  it('awaits async onSubmitReview, displays inline alert Notice and preserves drafts on rejection or error string', async () => {
    const onSubmitReview = vi
      .fn()
      .mockRejectedValueOnce(new Error('发送通道暂时不可用'))
      .mockResolvedValueOnce('当前对话处于暂停状态，未发送')
      .mockResolvedValueOnce(undefined);

    const { container } = render(
      <DiffInlineReview
        filePath="src/runner.ts"
        diffText={SAMPLE_UNIFIED_DIFF}
        clearOnSubmit
        onSubmitReview={onSubmitReview}
      />,
    );

    const addButtons = screen.getAllByRole('button', { name: /在第 \d+ 行添加评审意见/ });
    fireEvent.click(addButtons[2]);
    fireEvent.change(screen.getByRole('textbox', { name: '评审意见内容' }), {
      target: { value: '请补充边界检查' },
    });
    fireEvent.click(screen.getByRole('button', { name: '保存草稿' }));
    expect(screen.getByText('1 条草稿')).toBeVisible();

    // 1st submit: rejected Promise -> inline alert Notice, draft preserved, no success notice.
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('发送通道暂时不可用');
    expect(screen.getByText('1 条草稿')).toBeVisible();
    expect(container.querySelector('.diff-inline-review-draft-body')?.textContent).toBe('请补充边界检查');
    expect(screen.queryByText(/已汇总 1 条评审/)).not.toBeInTheDocument();

    // 2nd submit: returned error string -> inline alert Notice, draft still preserved.
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('当前对话处于暂停状态，未发送');
    expect(screen.getByText('1 条草稿')).toBeVisible();
    expect(screen.queryByText(/已汇总 1 条评审/)).not.toBeInTheDocument();

    // 3rd submit: succeeds -> alert clears, drafts clear, success status appears.
    fireEvent.click(screen.getByRole('button', { name: '汇总发送评审 (1)' }));
    await waitFor(() => expect(screen.getByText('0 条草稿')).toBeVisible());
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.getByText('已汇总 1 条评审（发送给主控）')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();
  });
});
