import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances } from '../test/chatFixtures';
import RuleEditor from './RuleEditor';
import { rule } from './testSupport';
import { selectAgent } from '../test/agentSelect';

const directory = [...instances, { ...instances[0], instance_id: 'pi-one', label: '实验助手', runtime: 'pi' }];
describe('versioned dispatch rule editor', () => {
  it('saves ordered fallbacks without duplicates or local availability substitution', async () => {
    const api = new ApiClient('key'); const save = vi.spyOn(api, 'saveDispatchRule').mockResolvedValue(rule());
    render(<RuleEditor api={api} projectId="p" instances={directory} connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    expect(screen.getByRole('button', { name: '保存并选用' })).toBeDisabled();
    fireEvent.change(screen.getByLabelText('规则名称'), { target: { value: '代码实现' } }); selectAgent('首选助手', 'codex-one');
    fireEvent.click(screen.getByRole('button', { name: '添加备选助手' })); selectAgent('备选 1', 'claude-one');
    fireEvent.click(screen.getByRole('button', { name: '添加备选助手' })); selectAgent('备选 2', 'pi-one');
    fireEvent.click(screen.getByRole('combobox', { name: '备选 2' })); const duplicate = within(screen.getByRole('listbox', { name: '备选 2' })).getByRole('option', { name: /分析实例/ }); expect(duplicate).toBeDisabled(); expect(duplicate).toHaveTextContent('已用作首选或其他备选'); fireEvent.click(duplicate); expect(screen.getByRole('combobox', { name: '备选 2', hidden: true })).toHaveValue('pi-one'); fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'Escape' }); expect(screen.getByRole('button', { name: '添加备选助手' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '上移备选 2' })); expect(screen.getByLabelText('备选 1')).toHaveValue('pi-one'); fireEvent.click(screen.getByLabelText(/执行前首选不可用时/));
    fireEvent.click(screen.getByRole('button', { name: '保存并选用' })); await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls[0]).toEqual(['p', expect.any(String), { command_id: expect.any(String), expected_version: '0', definition: { name: '代码实现', primary_instance_id: 'codex-one', fallback_instance_ids: ['pi-one', 'claude-one'], allow_pre_start_fallback: false } }]);
  });
  it('removes and moves entries while retaining one primary and versioned edits', async () => {
    const api = new ApiClient('key'); const save = vi.spyOn(api, 'saveDispatchRule').mockResolvedValue(rule());
    render(<RuleEditor api={api} projectId="p" instances={directory} initial={rule({ definition: { ...rule().definition, fallback_instance_ids: ['claude-one', 'pi-one'] } })} connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: '下移备选 1' })); fireEvent.click(screen.getByRole('button', { name: '移除备选 2' })); fireEvent.click(screen.getByRole('button', { name: '保存并选用' }));
    await waitFor(() => expect(save).toHaveBeenCalled()); expect(save.mock.calls[0][2]).toMatchObject({ expected_version: '4', definition: { fallback_instance_ids: ['pi-one'] } });
  });
  it('keeps the original rule id and command after an ambiguous write', async () => {
    const api = new ApiClient('key'); const save = vi.spyOn(api, 'saveDispatchRule').mockRejectedValueOnce(new ApiError('network_error', '结果未知')).mockResolvedValue(rule());
    render(<RuleEditor api={api} projectId="p" instances={directory} initial={rule()} connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.click(screen.getByRole('button', { name: '保存并选用' })); await screen.findByRole('alert'); expect(screen.getByLabelText('首选助手')).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(save).toHaveBeenCalledTimes(2)); expect(save.mock.calls[1]).toEqual(save.mock.calls[0]);
  });
  it('reviews changed rule contents before a new CAS write and keeps the draft', async () => {
    const api = new ApiClient('key'); const save = vi.spyOn(api, 'saveDispatchRule').mockRejectedValueOnce(new ApiError('version_conflict', '规则已变化', 409)).mockResolvedValue(rule());
    vi.spyOn(api, 'dispatchRules').mockResolvedValue({ items: [rule({ version: '8', definition: { ...rule().definition, name: '已保存新名' } })] });
    render(<RuleEditor api={api} projectId="p" instances={directory} initial={rule()} connected onClose={vi.fn()} onSaved={vi.fn()} onFailure={vi.fn()}/>);
    fireEvent.change(screen.getByLabelText('规则名称'), { target: { value: '我的编辑' } }); fireEvent.click(screen.getByRole('button', { name: '保存并选用' })); await screen.findByRole('alert');
    fireEvent.click(screen.getByRole('button', { name: '载入最新状态并重新核对' })); await screen.findByText('当前规则 v8 · 已保存新名'); expect(screen.getByRole('button', { name: '保存并选用' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '保留当前编辑' })); expect(screen.getByLabelText('规则名称')).toHaveValue('我的编辑'); fireEvent.click(screen.getByRole('button', { name: '保存并选用' }));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2)); expect(save.mock.calls[1][2]).toMatchObject({ expected_version: '8', definition: { name: '我的编辑' } });
  });
});
