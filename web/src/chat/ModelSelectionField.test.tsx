import { useState } from 'react';
import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { Modal } from '../ui';
import ModelSelectionField from './ModelSelectionField';
import { PRESERVED_MODEL_HINT } from './labels';
import type { RuntimeOption } from './types';

const choices = ['provider/sonnet-full-model-name', 'provider/opus-full-model-name'];
function Draft({ initial = '', modelAllowed, disabled = false, autoFocus = true, onSubmit = vi.fn(), modelResume }: {
  initial?: string; modelAllowed?: boolean; disabled?: boolean; autoFocus?: boolean; onSubmit?: () => void; modelResume?: RuntimeOption['model_resume'];
}) {
  const [value, setValue] = useState(initial);
  return <form onSubmit={event => { event.preventDefault(); onSubmit(); }}><ModelSelectionField value={value} onChange={setValue} choices={[...choices, choices[0]]} modelAllowed={modelAllowed} disabled={disabled} autoFocus={autoFocus} modelResume={modelResume}/></form>;
}

describe('shared model selection draft', () => {
  it('labels Amp choices as modes and clears an override to the bridge default', () => {
    const onChange = vi.fn(); render(<ModelSelectionField runtime="amp" value="high" choices={['medium', 'high']} onChange={onChange}/>);
    const trigger = screen.getByLabelText('运行档位名称');
    expect(trigger).toHaveTextContent('high');
    expect(screen.getByText(/底层模型由 Amp 决定/)).toBeVisible();
    expect(screen.queryByText('默认模型')).not.toBeInTheDocument();
    fireEvent.click(trigger);
    expect(screen.getByRole('dialog', { name: '选择运行档位' })).toBeVisible();
    fireEvent.click(screen.getByRole('option', { name: /桥接默认档位/ })); expect(onChange).toHaveBeenCalledWith('');
  });
  it('keeps full configured names, deduplicates choices and changes only the draft', () => {
    const onSubmit = vi.fn(); render(<Draft onSubmit={onSubmit}/>);
    const trigger = screen.getByLabelText('模型名称');
    expect(trigger).toHaveTextContent('默认模型');
    fireEvent.click(trigger);
    const listbox = screen.getByRole('listbox', { name: '可选模型' });
    const native = within(listbox).getByRole('option', { name: /默认模型/ });
    expect(native).toHaveAttribute('aria-selected', 'true');
    expect(within(listbox).getAllByRole('option')).toHaveLength(3);
    fireEvent.click(within(listbox).getByRole('option', { name: choices[1] }));
    expect(trigger).toHaveTextContent(choices[1]); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    fireEvent.click(trigger);
    expect(screen.getByRole('option', { name: /默认模型/ })).toHaveAttribute('aria-selected', 'false');
    expect(screen.getByRole('option', { name: choices[1] })).toHaveAttribute('aria-selected', 'true');
    fireEvent.click(screen.getByRole('option', { name: /默认模型/ }));
    expect(trigger).toHaveTextContent('默认模型'); expect(onSubmit).not.toHaveBeenCalled();
  });
  it('filters saved names while typing and keeps unmatched custom input usable', () => {
    render(<Draft initial={choices[0]}/>); const trigger = screen.getByLabelText('模型名称');
    fireEvent.click(trigger);
    const search = screen.getByRole('searchbox', { name: '搜索模型' });
    expect(screen.getByRole('option', { name: choices[1] })).toBeVisible();
    fireEvent.change(search, { target: { value: 'SONNET' } });
    expect(screen.getByRole('option', { name: choices[0] })).toBeVisible(); expect(screen.queryByRole('option', { name: choices[1] })).not.toBeInTheDocument();
    fireEvent.change(search, { target: { value: 'custom/exact-name' } });
    expect(screen.getByText('没有匹配的模型。')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '自定义模型 ID' }));
    const customInput = screen.getByLabelText('模型 ID');
    expect(customInput).toHaveValue('custom/exact-name'); expect(customInput).toHaveAttribute('maxLength', '512');
    fireEvent.click(screen.getByRole('button', { name: '采用此模型' }));
    expect(trigger).toHaveTextContent('custom/exact-name');
    fireEvent.click(trigger);
    fireEvent.click(screen.getByRole('option', { name: /默认模型/ }));
    expect(trigger).toHaveTextContent('默认模型');
    fireEvent.click(trigger);
    expect(screen.getByRole('option', { name: choices[1] })).toBeVisible();
  });
  it('moves from the input through visible choices with arrow keys and selects without submitting', async () => {
    const user = userEvent.setup(); const onSubmit = vi.fn(); render(<Draft onSubmit={onSubmit}/>);
    const trigger = screen.getByLabelText('模型名称');
    trigger.focus(); await user.keyboard('{ArrowDown}');
    const search = screen.getByRole('searchbox', { name: '搜索模型' }); expect(search).toHaveFocus();
    await user.keyboard('{ArrowDown}'); expect(screen.getByRole('option', { name: /默认模型/ })).toHaveFocus();
    await user.keyboard('{ArrowDown}'); expect(screen.getByRole('option', { name: choices[0] })).toHaveFocus();
    await user.keyboard('{ArrowUp}{ArrowUp}'); expect(search).toHaveFocus();
    await user.keyboard('{ArrowUp}'); expect(screen.getByRole('option', { name: choices[1] })).toHaveFocus();
    await user.keyboard('{Home}'); expect(screen.getByRole('option', { name: /默认模型/ })).toHaveFocus();
    await user.keyboard('{End}{Enter}'); expect(trigger).toHaveTextContent(choices[1]); expect(onSubmit).not.toHaveBeenCalled();
  });
  it('allows clearing an old override when model arguments are explicitly unavailable', () => {
    const { rerender } = render(<Draft initial="old-model" modelAllowed={false}/>);
    const trigger = screen.getByLabelText('模型名称');
    expect(trigger).toBeEnabled(); expect(trigger).toHaveTextContent('old-model');
    expect(screen.getByText('此 Agent 当前使用 默认模型；打开选择可清除已有覆盖值。')).toBeVisible();
    fireEvent.click(trigger);
    expect(screen.queryByRole('searchbox', { name: '搜索模型' })).not.toBeInTheDocument();
    expect(screen.queryByRole('option', { name: choices[0] })).not.toBeInTheDocument();
    const native = screen.getByRole('option', { name: /默认模型/ }); expect(native).toBeEnabled(); expect(native).toHaveAttribute('data-autofocus');
    fireEvent.click(native); expect(trigger).toHaveTextContent('默认模型');
    rerender(<Draft modelAllowed={false} disabled/>); expect(trigger).toBeDisabled();
  });
  it('supports native-only drafts without inventing a model catalog', () => {
    render(<ModelSelectionField value="" onChange={vi.fn()} choices={[]}/>);
    const trigger = screen.getByLabelText('模型名称');
    expect(trigger).toBeEnabled(); expect(trigger).toHaveTextContent('默认模型');
    fireEvent.click(trigger);
    expect(screen.getAllByRole('option')).toHaveLength(1);
    expect(screen.getByRole('option', { name: /默认模型/ })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByText('暂无已配置模型。')).toBeVisible();
  });
  it('displays the concrete instance configured_model directly on trigger, hint and native default option', () => {
    render(
      <ModelSelectionField
        runtime="claude"
        value=""
        onChange={vi.fn()}
        choices={[]}
        modelAllowed={false}
        instance={{ instance_id: 'claude-one', version: '1', configured_model: 'claude-sonnet-4-5' }}
      />,
    );
    const trigger = screen.getByLabelText('模型名称');
    expect(trigger).toHaveTextContent('claude-sonnet-4-5');
    expect(screen.getByText('此 Agent 当前使用 claude-sonnet-4-5。')).toBeVisible();
    fireEvent.click(trigger);
    const defaultOption = screen.getByRole('option', { name: /claude-sonnet-4-5.*本机默认/ });
    expect(defaultOption).toHaveAttribute('aria-selected', 'true');
  });
  it('explains preserved-session models only when declared without changing or submitting the draft', () => {
    const onSubmit = vi.fn(); const { rerender } = render(<Draft initial="chosen/model" modelResume="preserve" onSubmit={onSubmit}/>);
    expect(screen.getByText(PRESERVED_MODEL_HINT)).toBeVisible(); expect(screen.getByLabelText('模型名称')).toBeEnabled();
    fireEvent.click(screen.getByLabelText('模型名称'));
    fireEvent.click(screen.getByRole('button', { name: '自定义模型 ID' }));
    fireEvent.change(screen.getByLabelText('模型 ID'), { target: { value: 'draft/next' } });
    fireEvent.click(screen.getByRole('button', { name: '采用此模型' }));
    rerender(<Draft modelResume={null} onSubmit={onSubmit}/>); expect(screen.queryByText(PRESERVED_MODEL_HINT)).not.toBeInTheDocument();
    expect(screen.getByLabelText('模型名称')).toHaveTextContent('draft/next');
    rerender(<Draft onSubmit={onSubmit}/>); expect(screen.queryByText(PRESERVED_MODEL_HINT)).not.toBeInTheDocument();
    expect(screen.getByLabelText('模型名称')).toHaveTextContent('draft/next'); expect(onSubmit).not.toHaveBeenCalled();
  });
  it('keeps IME acceptance and cancellation inside the field rather than dismissing the dialog', () => {
    const onClose = vi.fn(); render(<Modal title="模型草稿" onClose={onClose}><Draft/></Modal>);
    const input = screen.getByLabelText('模型名称');
    fireEvent.compositionStart(input);
    expect(fireEvent.keyDown(input, { key: 'Enter' })).toBe(false);
    fireEvent.keyDown(input, { key: 'Escape' }); fireEvent.keyDown(input, { key: 'ArrowDown' });
    expect(onClose).not.toHaveBeenCalled(); expect(input).toHaveFocus();
    fireEvent.compositionEnd(input); fireEvent.keyDown(input, { key: 'Escape', isComposing: true });
    fireEvent.keyDown(input, { key: 'Escape', keyCode: 229 }); expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: 'Escape' }); expect(onClose).toHaveBeenCalledOnce();
  });
  it('uses an optional caller label and confirms with Ctrl+Enter only after composition, without confirming list choices', async () => {
    const user = userEvent.setup(); const confirm = vi.fn(); const change = vi.fn();
    const props = { runtime: 'codex', label: '阅读助手 的模型', value: 'draft-model', onChange: change, choices, onConfirm: confirm };
    const view = render(<ModelSelectionField {...props}/>); const trigger = screen.getByLabelText('阅读助手 的模型');
    fireEvent.compositionStart(trigger); fireEvent.keyDown(trigger, { key: 'Enter', ctrlKey: true }); expect(confirm).not.toHaveBeenCalled(); fireEvent.compositionEnd(trigger);
    fireEvent.keyDown(trigger, { key: 'Enter', ctrlKey: true }); expect(confirm).toHaveBeenCalledOnce();
    trigger.focus(); await user.keyboard('{ArrowDown}{ArrowDown}{Home}{ArrowDown}{Enter}'); expect(change).toHaveBeenCalledWith(choices[0]); expect(confirm).toHaveBeenCalledOnce();
    view.rerender(<ModelSelectionField {...props} disabled/>); fireEvent.keyDown(trigger, { key: 'Enter', ctrlKey: true }); expect(confirm).toHaveBeenCalledOnce();
  });
});
