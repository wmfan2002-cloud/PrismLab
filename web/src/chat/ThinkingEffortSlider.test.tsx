import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { fireEvent, render, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { instances } from '../test/chatFixtures';
import ChatComposer from './ChatComposer';
import ComposerSelectors from './ComposerSelectors';
import ThinkingEffortSlider, { type ThinkingEffortOption } from './ThinkingEffortSlider';

const sourcePath = (name: string) => (
  existsSync(resolve(process.cwd(), 'src/chat', name))
    ? resolve(process.cwd(), 'src/chat', name)
    : resolve(process.cwd(), 'web/src/chat', name)
);

const HARNESS_OPTIONS: ThinkingEffortOption[] = [
  { value: 'auto', label: 'auto', description: '由运行时自动选择思考深度' },
  { value: 'low', label: 'low', description: '轻量推理，快速响应' },
  { value: 'medium', label: 'medium', description: '均衡速度与思考深度' },
  { value: 'high', label: 'high', description: '深入推理与多步核查' },
  { value: 'UltraCode', label: 'UltraCode', description: 'Harness 自定义高深度档位' },
];

describe('ThinkingEffortSlider', () => {
  it('preserves exact harness-reported level order without re-sorting and reflects active level & description', () => {
    const onChange = vi.fn();
    render(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        value="medium"
        onChange={onChange}
      />,
    );

    const group = screen.getByRole('radiogroup', { name: '思考深度档位' });
    const radios = within(group).getAllByRole('radio');
    expect(radios.map(radio => radio.getAttribute('aria-label'))).toEqual([
      'auto',
      'low',
      'medium',
      'high',
      'UltraCode',
    ]);
    expect(radios[2]).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('thinking-effort-value')).toHaveTextContent('medium');
    expect(screen.getByText('均衡速度与思考深度')).toBeVisible();

    const slider = screen.getByRole('slider', { name: '思考深度' });
    expect(slider).toHaveAttribute('aria-valuemin', '0');
    expect(slider).toHaveAttribute('aria-valuemax', '4');
    expect(slider).toHaveAttribute('aria-valuenow', '2');
    expect(slider).toHaveAttribute('aria-valuetext', 'medium');
  });

  it('previews locally on pointer drag and commits once on pointer release', () => {
    const onChange = vi.fn();
    const onCommit = vi.fn();
    const onPreviewChange = vi.fn();
    render(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        value="low"
        onChange={onChange}
        onCommit={onCommit}
        onPreviewChange={onPreviewChange}
      />,
    );

    const slider = screen.getByRole('slider', { name: '思考深度' });
    vi.spyOn(slider, 'getBoundingClientRect').mockReturnValue({
      left: 0,
      right: 264,
      width: 264,
      top: 0,
      bottom: 24,
      height: 24,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    const pointerEvent = (type: 'pointerdown' | 'pointermove' | 'pointerup', clientX: number) => {
      const event = new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, clientX });
      Object.defineProperty(event, 'pointerId', { value: 1 });
      return event;
    };

    // Pointer down near index 2 (medium) previews without committing yet.
    fireEvent(slider, pointerEvent('pointerdown', 132));
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByTestId('thinking-effort-value')).toHaveTextContent('medium');
    expect(screen.getByText('均衡速度与思考深度')).toBeVisible();

    // Dragging to the far right (UltraCode) updates preview immediately, still zero commits.
    fireEvent(slider, pointerEvent('pointermove', 258));
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByTestId('thinking-effort-value')).toHaveTextContent('UltraCode');
    expect(screen.getByText('Harness 自定义高深度档位')).toBeVisible();

    // Pointer release commits exactly once with final level and calls onCommit.
    fireEvent(slider, pointerEvent('pointerup', 258));
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith('UltraCode');
    expect(onCommit).toHaveBeenCalledTimes(1);
    expect(onPreviewChange).toHaveBeenLastCalledWith(null, null);
  });

  it('supports keyboard Left/Right/Home/End stepping without dismissing the menu', () => {
    const onChange = vi.fn();
    const onCommit = vi.fn();
    const { rerender } = render(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        value="medium"
        onChange={onChange}
        onCommit={onCommit}
      />,
    );

    const slider = screen.getByRole('slider', { name: '思考深度' });
    fireEvent.keyDown(slider, { key: 'ArrowRight' });
    expect(onChange).toHaveBeenLastCalledWith('high');
    expect(onCommit).not.toHaveBeenCalled();

    rerender(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        value="high"
        onChange={onChange}
        onCommit={onCommit}
      />,
    );

    fireEvent.keyDown(slider, { key: 'ArrowLeft' });
    expect(onChange).toHaveBeenLastCalledWith('medium');
    expect(onCommit).not.toHaveBeenCalled();

    fireEvent.keyDown(slider, { key: 'End' });
    expect(onChange).toHaveBeenLastCalledWith('UltraCode');

    fireEvent.keyDown(slider, { key: 'Home' });
    expect(onChange).toHaveBeenLastCalledWith('auto');

    fireEvent.keyDown(slider, { key: 'Enter' });
    expect(onCommit).toHaveBeenCalledTimes(1);
  });

  it('supports direct segment button click, hover preview, inherited default display, and reset button', () => {
    const onChange = vi.fn();
    const onReset = vi.fn();
    const onCommit = vi.fn();
    const { rerender } = render(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        value={null}
        defaultValue="medium"
        onChange={onChange}
        onReset={onReset}
        onCommit={onCommit}
      />,
    );

    expect(screen.getByTestId('thinking-effort-value')).toHaveAttribute('data-inherited', 'true');
    expect(screen.queryByRole('button', { name: '恢复默认思考深度' })).not.toBeInTheDocument();

    const highRadio = screen.getByRole('radio', { name: 'high' });
    fireEvent.mouseEnter(highRadio);
    expect(screen.getByTestId('thinking-effort-value')).toHaveTextContent('high');
    expect(screen.getByText('深入推理与多步核查')).toBeVisible();
    fireEvent.mouseLeave(highRadio);
    expect(screen.getByTestId('thinking-effort-value')).toHaveTextContent('medium');

    fireEvent.click(highRadio);
    expect(onChange).toHaveBeenCalledWith('high');
    expect(onCommit).toHaveBeenCalledTimes(1);

    // Once overridden away from defaultValue, reset button appears and calls onReset.
    rerender(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        value="high"
        defaultValue="medium"
        onChange={onChange}
        onReset={onReset}
        onCommit={onCommit}
      />,
    );

    const resetBtn = screen.getByRole('button', { name: '恢复默认思考深度' });
    fireEvent.click(resetBtn);
    expect(onReset).toHaveBeenCalledTimes(1);
  });

  it('gracefully shows locked reason and blocks changes when locked, and omits slider when unsupported or single-option', () => {
    const onChange = vi.fn();
    const { rerender } = render(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        value="high"
        lockedReason="会话运行中暂不可调整思考深度"
        onChange={onChange}
      />,
    );

    expect(screen.getByText('会话运行中暂不可调整思考深度')).toBeVisible();
    const slider = screen.getByRole('slider', { name: '思考深度' });
    expect(slider).toHaveAttribute('aria-disabled', 'true');
    fireEvent.keyDown(slider, { key: 'ArrowLeft' });
    fireEvent.click(screen.getByRole('radio', { name: 'low' }));
    expect(onChange).not.toHaveBeenCalled();

    // Unsupported model: no slider rendered, clear reason shown.
    rerender(
      <ThinkingEffortSlider
        options={HARNESS_OPTIONS}
        unsupported
        unsupportedReason="当前轻量模型不支持扩展思考"
        onChange={onChange}
      />,
    );
    expect(screen.queryByRole('slider')).not.toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('当前轻量模型不支持扩展思考');

    // Single-option model: readout only, never renders a dead 0->0 track.
    rerender(
      <ThinkingEffortSlider
        options={[{ value: 'medium', label: 'medium', description: '固定均衡档位' }]}
        value="medium"
        onChange={onChange}
      />,
    );
    expect(screen.queryByRole('slider')).not.toBeInTheDocument();
    expect(screen.getByTestId('thinking-effort-value')).toHaveTextContent('medium');
    expect(screen.getByText('固定均衡档位')).toBeVisible();
  });

  it('wires inline ThinkingEffortSlider inside ComposerSelectors and inserts /btw from quick-insert pill in ChatComposer', () => {
    const onSelectEffort = vi.fn();
    render(
      <ComposerSelectors
        instance={{ ...instances[0], model: 'gpt-5.4', reasoning_effort: 'medium' }}
        disabled={false}
        effortOptions={HARNESS_OPTIONS}
        onSelectEffort={onSelectEffort}
        onAgent={vi.fn()}
        onModel={vi.fn()}
      />,
    );

    const effortPill = screen.getByRole('button', { name: '思考深度：medium' });
    expect(effortPill).toHaveAttribute('aria-expanded', 'false');
    fireEvent.click(effortPill);
    expect(effortPill).toHaveAttribute('aria-expanded', 'true');

    const dialog = screen.getByRole('dialog', { name: '分析实例 思考深度' });
    fireEvent.click(within(dialog).getByRole('radio', { name: 'high' }));
    expect(onSelectEffort).toHaveBeenCalledWith('high');
    expect(screen.queryByRole('dialog', { name: '分析实例 思考深度' })).not.toBeInTheDocument();

    // Quick-insert `/btw` pill inside standalone ChatComposer inserts `/btw ` and focuses the input.
    const onChangeDraft = vi.fn();
    render(
      <ChatComposer
        value=""
        onChange={onChangeDraft}
        onSend={vi.fn()}
        onStop={vi.fn()}
        canSend
        canStop={false}
        slashCommands={{
          resources: [],
          status: 'ready',
          onOpen: vi.fn(),
          onRunCommand: vi.fn(),
          onPickResource: vi.fn(),
        }}
      />,
    );
    const btwQuickBtn = screen.getByRole('button', { name: '插入旁路提问 /btw' });
    fireEvent.click(btwQuickBtn);
    expect(onChangeDraft).toHaveBeenCalledWith('/btw ', {
      start: 0,
      end: 0,
      inputType: 'insertText',
    });
  });

  it('enforces strict CSP: zero inline style attributes, zero <style> tags, zero CSS imports in TSX', () => {
    const tsx = readFileSync(sourcePath('ThinkingEffortSlider.tsx'), 'utf8');
    const css = readFileSync(sourcePath('composer-selectors.css'), 'utf8');

    expect(tsx).not.toMatch(/(?<![A-Za-z0-9_$-])style\s*=/);
    expect(tsx).not.toMatch(/<style/i);
    expect(tsx).not.toMatch(/\.css['"]/);
    expect(css).not.toMatch(/#[0-9a-fA-F]{3,8}\b/);
    expect(css).not.toMatch(/font-weight\s*:\s*(?:600|700|800|900|bold)\b/i);
  });
});
