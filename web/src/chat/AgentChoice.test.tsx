import { fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { CoordinatorChoice, ExecutorChoices, type AgentChoiceOption } from './AgentChoice';
import { selectAgent } from '../test/agentSelect';

const options: AgentChoiceOption[] = ['claude', 'codex', 'pi', 'opencode', 'gemini'].map(runtime => ({ id: runtime, name: `${runtime} 实例`, runtime, runtimeLabel: runtime, detail: '沿用原生模型' }));
describe('agent role choices', () => {
  it('allows removing an unavailable selected executor but never adding it or bypassing a roster lock', () => {
    const change = vi.fn(); function Editor() { const [selected, setSelected] = useState(['claude']); return <ExecutorChoices options={[{ ...options[0], disabled: true, unavailableReason: '未安装' }]} selected={selected} onChange={next => { setSelected(next); change(next); }}/>; }
    const view = render(<Editor/>); const selected = screen.getByRole('checkbox');
    expect(selected).toBeEnabled(); fireEvent.click(selected); expect(change).toHaveBeenCalledWith([]);
    expect(screen.getByRole('checkbox')).not.toBeChecked(); expect(screen.getByRole('checkbox')).toBeDisabled();
    view.rerender(<ExecutorChoices options={[{ ...options[0], disabled: true }]} selected={['claude']} disabled onChange={change}/>);
    expect(screen.getByRole('checkbox')).toBeChecked(); expect(screen.getByRole('checkbox')).toBeDisabled();
  });
  it('uses brands in both the selected trigger and each independent executor while preserving selection through search', () => {
    const change = vi.fn(); function Editor() { const [selected, setSelected] = useState(['claude']); return <ExecutorChoices options={options} selected={selected} onChange={next => { setSelected(next); change(next); }}/>; }
    render(<Editor/>); expect(screen.getByRole('checkbox', { name: /claude 实例/ }).closest('label')?.querySelector('img')).not.toBeNull();
    fireEvent.change(screen.getByRole('searchbox', { name: '搜索执行者' }), { target: { value: 'pi' } }); fireEvent.click(screen.getByRole('checkbox', { name: /pi 实例/ })); expect(change).toHaveBeenLastCalledWith(['claude', 'pi']);
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'none' } }); expect(screen.getByText('没有匹配的执行者。')).toBeVisible();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: '' } }); expect(screen.getByRole('checkbox', { name: /claude 实例/ })).toBeChecked(); expect(screen.getByRole('checkbox', { name: /pi 实例/ })).toBeChecked();
  });
  it('keeps no-coordinator choice explicit and does not change disabled role eligibility', () => {
    const change = vi.fn(); const view = render(<CoordinatorChoice options={options} value="claude" onChange={change} noneLabel="用户直接派发"/>);
    expect(screen.getByRole('combobox').querySelector('img')).not.toBeNull(); selectAgent('主控', ''); expect(change).toHaveBeenCalledWith('');
    view.rerender(<ExecutorChoices options={[{ ...options[0], disabled: true, unavailableReason: '未安装' }]} selected={['claude']} disabled onChange={change}/>); expect(screen.getByRole('checkbox')).toBeDisabled(); expect(screen.getByText(/未安装/)).toBeVisible();
  });
  it('shows the selection count while searching and can inspect only chosen assistants without changing the roster', () => {
    const change = vi.fn(); render(<ExecutorChoices options={options} selected={['claude', 'pi']} onChange={change}/>);
    expect(screen.getAllByRole('checkbox')).toHaveLength(options.length); expect(screen.getByRole('button', { name: '只看已选' })).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByRole('status')).toHaveTextContent('已选 2 位'); fireEvent.click(screen.getByRole('button', { name: '只看已选' }));
    expect(screen.getAllByRole('checkbox')).toHaveLength(2); expect(change).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'pi' } }); expect(screen.getByRole('status')).toHaveTextContent('已选 2 位 · 匹配 1 位');
    expect(screen.getByRole('checkbox', { name: /pi 实例/ })).toBeChecked(); fireEvent.click(screen.getByRole('button', { name: '查看全部' }));
    expect(screen.getByRole('searchbox')).toHaveValue('pi'); expect(change).not.toHaveBeenCalled();
  });
  it('keeps the full diagnosis expandable and configuration separate from selecting a member', () => {
    const change = vi.fn(); const configure = vi.fn();
    render(<ExecutorChoices options={[{ ...options[0], disabled: true, statusLabel: '未安装', unavailableReason: '未安装 · 找不到程序，请按官方指引安装后重新检测。' }]} selected={['claude']} onChange={change} onConfigure={configure}/>);
    const selected = screen.getByRole('checkbox', { name: /claude 实例/ });
    expect(selected).toBeChecked(); expect(selected).toBeEnabled();
    const diagnosis = screen.getByText('未安装 · 找不到程序，请按官方指引安装后重新检测。'); expect(diagnosis).not.toBeVisible();
    fireEvent.click(screen.getByText('未安装 · 可取消选择')); expect(diagnosis).toBeVisible(); expect(change).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '配置执行者 claude 实例' })); expect(configure).toHaveBeenCalledWith('claude'); expect(change).not.toHaveBeenCalled();
    expect(selected).toBeChecked();
  });
  it('allows inspection and configuration during a roster lock while respecting an independent configuration lock', () => {
    const change = vi.fn(); const configure = vi.fn();
    const props = { options, selected: ['claude'], onChange: change, onConfigure: configure, disabled: true };
    const view = render(<ExecutorChoices {...props} configurationDisabled={false}/>);
    fireEvent.click(screen.getByRole('button', { name: '只看已选' }));
    expect(screen.getAllByRole('checkbox')).toHaveLength(1); expect(screen.getByRole('checkbox')).toBeDisabled();
    expect(screen.getByRole('searchbox')).toBeEnabled(); fireEvent.click(screen.getByRole('button', { name: '配置执行者 claude 实例' }));
    expect(configure).toHaveBeenCalledWith('claude'); expect(change).not.toHaveBeenCalled();
    view.rerender(<ExecutorChoices {...props} configurationDisabled/>);
    expect(screen.getByRole('button', { name: '配置执行者 claude 实例' })).toBeDisabled();
  });
  it('keeps the coordinator lock and its separate configuration diagnosis available together', () => {
    const configure = vi.fn(); const change = vi.fn();
    const props = { options: [{ ...options[0], statusLabel: '需配置授权', unavailableReason: '需配置授权 · 请明确确认本机配置来源。' }], value: 'claude', onChange: change, onConfigure: configure };
    const view = render(<CoordinatorChoice {...props} reason="仍有进行中的工作"/>);
    expect(screen.getByText('仍有进行中的工作')).toBeVisible(); expect(screen.getByText('需配置授权')).toBeVisible();
    const diagnosis = screen.getByText('需配置授权 · 请明确确认本机配置来源。'); expect(diagnosis).not.toBeVisible();
    fireEvent.click(screen.getByText('需配置授权')); expect(diagnosis).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '配置主控 claude 实例' })); expect(configure).toHaveBeenCalledWith('claude'); expect(change).not.toHaveBeenCalled();
    view.rerender(<CoordinatorChoice {...props} value=""/>); expect(screen.queryByRole('button', { name: /配置主控/ })).not.toBeInTheDocument();
  });
});
