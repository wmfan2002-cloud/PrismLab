import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import AgentCombobox from './AgentCombobox';

const options = [{ id: 'claude', name: '研究统筹', runtime: 'claude', detail: 'Claude Code · sonnet' }, { id: 'codex', name: '实现助手', runtime: 'codex', detail: 'Codex · 原生模型' }, { id: 'pi', name: '未安装的 Pi', runtime: 'pi', disabled: true, unavailableReason: '请先安装 Pi' }];
function Picker() { const [value, setValue] = useState('claude'); return <AgentCombobox label="测试助手" value={value} options={options} onChange={setValue}/>; }
describe('branded controlled combobox', () => {
  it('shows the full catalog when no primary choice is available and reserves no-match text for a search', async () => {
    const user = userEvent.setup(); const change = vi.fn();
    render(<AgentCombobox label="测试助手" value="" onChange={change} options={options.map(option => ({ ...option, deferred: true }))}/>);
    await user.click(screen.getByRole('combobox')); expect(screen.getAllByRole('option')).toHaveLength(3);
    expect(screen.queryByText('没有匹配项，试试名称或运行时。')).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: /其他 Agent/ })).not.toBeInTheDocument();
    await user.type(screen.getByRole('searchbox'), 'not-in-catalog'); expect(screen.getByText('没有匹配项，试试名称或运行时。')).toBeVisible();
    await user.clear(screen.getByRole('searchbox')); await user.keyboard('{ArrowDown}{Enter}'); expect(change).toHaveBeenCalledWith('claude');
  });
  it('searches runtime/model without changing value, selects by keyboard and restores trigger focus', async () => {
    const user = userEvent.setup(); render(<Picker/>); const trigger = screen.getByRole('combobox', { name: '测试助手' });
    await user.click(trigger); const search = screen.getByRole('searchbox'); expect(search).toHaveFocus();
    await user.type(search, 'codex'); expect(screen.getAllByRole('option')).toHaveLength(1); expect(trigger).toHaveAttribute('data-value', 'claude');
    await user.keyboard('{ArrowDown}{Enter}'); expect(trigger).toHaveAttribute('data-value', 'codex'); expect(trigger).toHaveFocus(); expect(screen.queryByRole('listbox')).not.toBeInTheDocument();
  });
  it('keeps unavailable reasons, supports Home/End and Escape, and does not submit during IME', async () => {
    const user = userEvent.setup(); const change = vi.fn(); render(<AgentCombobox label="测试助手" options={options} value="claude" onChange={change}/>);
    await user.click(screen.getByRole('combobox')); expect(screen.getByRole('option', { name: /未安装的 Pi/ })).toBeDisabled();
    const search = screen.getByRole('searchbox'); fireEvent.compositionStart(search); fireEvent.keyDown(search, { key: 'Escape' }); fireEvent.keyDown(search, { key: 'Enter' }); expect(screen.getByRole('listbox')).toBeVisible(); expect(change).not.toHaveBeenCalled(); fireEvent.compositionEnd(search);
    await user.keyboard('{ArrowUp}'); expect(screen.getByRole('option', { name: /实现助手/ })).toHaveFocus(); await user.keyboard('{Home}'); expect(screen.getByRole('option', { name: /研究统筹/ })).toHaveFocus(); await user.keyboard('{End}'); expect(screen.getByRole('option', { name: /实现助手/ })).toHaveFocus(); await user.keyboard('{Escape}'); expect(change).not.toHaveBeenCalled(); expect(screen.getByRole('combobox')).toHaveFocus();
  });
  it('handles no matches, missing stored values, disabled state and arrow-key opening', () => {
    const view = render(<AgentCombobox label="测试助手" options={options} value="retired" onChange={vi.fn()}/>); const trigger = screen.getByRole('combobox'); expect(trigger).toHaveTextContent('retired'); fireEvent.keyDown(trigger, { key: 'ArrowDown' });
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'missing' } }); expect(screen.getByText('没有匹配项，试试名称或运行时。')).toBeVisible(); fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'ArrowDown' });
    view.rerender(<AgentCombobox label="测试助手" options={options} value="retired" disabled onChange={vi.fn()}/>); expect(trigger).toBeDisabled(); expect(screen.queryByRole('listbox')).not.toBeInTheDocument();
  });
  it('keeps Tab focus inside the open choice dialog rather than behind it', async () => {
    const user = userEvent.setup(); render(<><Picker/><button type="button">后方操作</button></>);
    await user.click(screen.getByRole('combobox')); expect(screen.getByRole('searchbox')).toHaveFocus();
    await user.tab(); expect(screen.getByRole('button', { name: '关闭对话框' })).toHaveFocus();
    await user.tab({ shift: true }); expect(screen.getByRole('searchbox')).toHaveFocus();
    await user.keyboard('{ArrowDown}'); expect(screen.getByRole('option', { name: /研究统筹/ })).toHaveFocus();
    await user.tab(); expect(screen.getByRole('button', { name: '关闭对话框' })).toHaveFocus();
    await user.tab(); expect(screen.getByRole('searchbox')).toHaveFocus();
  });
  it('uses desktop space for six choices and returns to compact placement after filtering', async () => {
    const user = userEvent.setup(); vi.stubGlobal('innerWidth', 1280); vi.stubGlobal('innerHeight', 720);
    vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return this.getAttribute('role') === 'combobox' ? new DOMRect(364, 269, 552, 56) : new DOMRect(0, 0, 380, 534);
    });
    render(<AgentCombobox label="全部 Agent" value="" onChange={vi.fn()} options={Array.from({ length: 8 }, (_, index) => ({ id: String(index), name: `助手 ${index + 1}`, deferred: true }))}/>);
    await user.click(screen.getByRole('combobox')); const search = screen.getByRole('searchbox');
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveAttribute('data-anchor-side', 'overlap'); expect(dialog).toHaveAttribute('data-anchor-max-h', 'full'); expect(dialog).not.toHaveAttribute('style'); expect(search).toHaveFocus();
    await user.keyboard('{ArrowDown}{End}'); expect(screen.getByRole('option', { name: '助手 8' })).toHaveFocus();
    await user.type(search, '助手 8'); expect(screen.getAllByRole('option')).toHaveLength(1);
    expect(dialog).toHaveAttribute('data-anchor-side', 'below'); expect(dialog).toHaveAttribute('data-anchor-max-h', '360'); expect(dialog).not.toHaveAttribute('style');
    vi.unstubAllGlobals();
  });
});
