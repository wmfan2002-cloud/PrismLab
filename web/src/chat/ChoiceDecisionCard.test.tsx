import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import ChoiceDecisionCard, {
  formatChoiceAnswerText,
  parseChoiceOptionLabel,
  type ChoiceDecisionOption,
} from './ChoiceDecisionCard';

const sourcePath = (name: string) =>
  existsSync(resolve(process.cwd(), 'src/chat', name))
    ? resolve(process.cwd(), 'src/chat', name)
    : resolve(process.cwd(), 'web/src/chat', name);

const sampleOptions: ChoiceDecisionOption[] = [
  {
    label: '使用现有基线配置 (Recommended)',
    description: '复现速度最快，保持与上一轮相同的随机种子。',
  },
  {
    label: '重新网格搜索学习率',
    description: '会增加 3 倍算力开销。',
  },
  {
    label: '切换为轻量模型',
    recommended: true,
    preview: 'python run.py --model mini',
  },
];

describe('parseChoiceOptionLabel', () => {
  it('extracts trailing English and Chinese recommended markers cleanly', () => {
    expect(parseChoiceOptionLabel('保留基线 (Recommended)')).toEqual({
      displayLabel: '保留基线',
      recommended: true,
    });
    expect(parseChoiceOptionLabel('保留基线（推荐）')).toEqual({
      displayLabel: '保留基线',
      recommended: true,
    });
    expect(parseChoiceOptionLabel('普通选项')).toEqual({
      displayLabel: '普通选项',
      recommended: false,
    });
  });

  it('keeps pure marker labels unchanged rather than returning an empty string', () => {
    expect(parseChoiceOptionLabel('(Recommended)')).toEqual({
      displayLabel: '(Recommended)',
      recommended: false,
    });
  });
});

describe('formatChoiceAnswerText', () => {
  it('joins selected options and trimmed custom text cleanly', () => {
    expect(formatChoiceAnswerText(['A'], '')).toBe('A');
    expect(formatChoiceAnswerText(['A', 'B'], '  补充说明  ')).toBe('A\nB\n补充说明');
    expect(formatChoiceAnswerText([], '  仅自定义  ')).toBe('仅自定义');
  });
});

describe('ChoiceDecisionCard', () => {
  it('highlights recommended options with a 推荐 badge while preserving the verbatim submitted label', async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();

    render(
      <ChoiceDecisionCard
        prompt="下一步采用哪套实验参数？"
        options={sampleOptions}
        onSubmit={onSubmit}
      />,
    );

    expect(screen.getByText('下一步采用哪套实验参数？')).toBeVisible();
    // Both suffix-detected and explicitly flagged options show the 推荐 badge.
    expect(screen.getAllByText('推荐')).toHaveLength(2);
    expect(screen.getByText('使用现有基线配置')).toBeVisible();
    expect(screen.queryByText('使用现有基线配置 (Recommended)')).not.toBeInTheDocument();

    const submitBtn = screen.getByRole('button', { name: '确认选择' });
    expect(submitBtn).toBeDisabled();

    await user.click(screen.getByRole('radio', { name: /使用现有基线配置/ }));
    expect(submitBtn).toBeEnabled();

    await user.click(submitBtn);
    expect(onSubmit).toHaveBeenCalledOnce();
    expect(onSubmit).toHaveBeenCalledWith({
      selected: ['使用现有基线配置 (Recommended)'],
      customText: '',
      answerText: '使用现有基线配置 (Recommended)',
    });
  });

  it('supports keyboard navigation (Arrow/Digit) and Enter confirmation in single-select mode', async () => {
    const onSubmit = vi.fn();
    render(<ChoiceDecisionCard options={sampleOptions} onSubmit={onSubmit} />);

    const radios = screen.getAllByRole('radio');
    radios[0].focus();

    // ArrowDown moves focus and selects option 2.
    fireEvent.keyDown(radios[0], { key: 'ArrowDown' });
    expect(radios[1]).toHaveFocus();
    expect(radios[1]).toHaveAttribute('aria-checked', 'true');

    // Pressing Enter on the already-selected single-select option submits immediately.
    fireEvent.keyDown(radios[1], { key: 'Enter' });
    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit).toHaveBeenCalledWith({
      selected: ['重新网格搜索学习率'],
      customText: '',
      answerText: '重新网格搜索学习率',
    });

    // Digit key "3" selects and focuses option 3, revealing its preview.
    fireEvent.keyDown(radios[1], { key: '3' });
    expect(radios[2]).toHaveFocus();
    expect(radios[2]).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByText('python run.py --model mini')).toBeVisible();

    // Enter during IME composition must NOT submit.
    fireEvent.keyDown(radios[2], { key: 'Enter', isComposing: true });
    fireEvent.keyDown(radios[2], { key: 'Enter', keyCode: 229 });
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });

  it('supports multi-select checkboxes and combines selections with optional custom fallback', async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();

    render(
      <ChoiceDecisionCard
        prompt="需要补充哪些消融实验？"
        options={[
          { label: '移除注意力门控' },
          { label: '冻结底层权重' },
        ]}
        multiSelect
        allowCustom
        onSubmit={onSubmit}
      />,
    );

    expect(screen.getByText('可多选')).toBeVisible();
    await user.click(screen.getByRole('checkbox', { name: /移除注意力门控/ }));
    await user.click(screen.getByRole('checkbox', { name: /冻结底层权重/ }));
    await user.type(screen.getByLabelText('自定义答复'), '再测一次 4-bit 量化');
    await user.click(screen.getByRole('button', { name: '提交所选' }));

    expect(onSubmit).toHaveBeenCalledWith({
      selected: ['移除注意力门控', '冻结底层权重'],
      customText: '再测一次 4-bit 量化',
      answerText: '移除注意力门控\n冻结底层权重\n再测一次 4-bit 量化',
    });
  });

  it('switches cleanly to custom fallback in single-select mode and submits on Enter', async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn();

    render(
      <ChoiceDecisionCard
        options={sampleOptions}
        allowCustom
        onSubmit={onSubmit}
      />,
    );

    const firstRadio = screen.getByRole('radio', { name: /使用现有基线配置/ });
    await user.click(firstRadio);
    expect(firstRadio).toHaveAttribute('aria-checked', 'true');

    const input = screen.getByLabelText('自定义答复');
    await user.type(input, '  使用 cosine 退火调度  ');
    expect(firstRadio).toHaveAttribute('aria-checked', 'false');
    expect(screen.getByText('自定义')).toBeVisible();

    await user.keyboard('{Enter}');
    await waitFor(() =>
      expect(onSubmit).toHaveBeenCalledWith({
        selected: [],
        customText: '使用 cosine 退火调度',
        answerText: '使用 cosine 退火调度',
      }),
    );
  });

  it('hides the custom input when allowCustom is false', () => {
    render(
      <ChoiceDecisionCard
        options={sampleOptions}
        allowCustom={false}
        onSubmit={vi.fn()}
      />,
    );

    expect(screen.queryByLabelText('自定义答复')).not.toBeInTheDocument();
  });

  it('disables all controls and blocks keyboard submission when disabled or busy', async () => {
    const onSubmit = vi.fn();
    render(
      <ChoiceDecisionCard
        options={sampleOptions}
        defaultSelected={['重新网格搜索学习率']}
        disabled
        onSubmit={onSubmit}
      />,
    );

    for (const radio of screen.getAllByRole('radio')) {
      expect(radio).toBeDisabled();
    }
    expect(screen.getByLabelText('自定义答复')).toBeDisabled();
    expect(screen.getByRole('button', { name: '确认选择' })).toBeDisabled();

    fireEvent.keyDown(screen.getByRole('radiogroup'), { key: 'Enter', ctrlKey: true });
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it('maintains strict CSP invariants with zero inline styles or direct CSS imports', () => {
    const tsx = readFileSync(sourcePath('ChoiceDecisionCard.tsx'), 'utf8');
    expect(tsx).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=/);
    expect(tsx).not.toMatch(/<style[\s>]/i);
    expect(tsx).not.toMatch(/\.css['"]/);
  });
});
