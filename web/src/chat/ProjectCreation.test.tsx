import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import App from '../App';
import { ApiClient, ApiError, saveToken } from '../api';
import { chatBackend, project } from '../test/chatFixtures';
import type { ProjectCreateResult } from './types';

function setup() {
  const { state, transport } = chatBackend(); state.projects = []; const created = project({ project_id: 'created-project', name: 'new-lab', workspace: 'D:\\work\\new-lab', open: false, status: 'closed' });
  const create = vi.spyOn(ApiClient.prototype, 'createProject').mockImplementation(async body => { state.projects.push(created); return { command_id: body.command_id, workspace: created.workspace, status: 'registered', project: created }; });
  const originalOpen = ApiClient.prototype.openProject; const open = vi.spyOn(ApiClient.prototype, 'openProject').mockImplementation(originalOpen); const register = vi.spyOn(ApiClient.prototype, 'registerProject'); const send = vi.spyOn(ApiClient.prototype, 'sendMessage');
  saveToken('key'); render(<App/>); return { state, transport, created, create, open, register, send };
}
async function createDirectory() {
  fireEvent.click(await screen.findByRole('radio', { name: '新建目录' })); fireEvent.change(screen.getByLabelText('父目录路径'), { target: { value: 'D:\\work' } }); fireEvent.change(screen.getByLabelText('新目录名称'), { target: { value: 'new-lab' } }); fireEvent.click(screen.getByRole('button', { name: '创建并进入项目' }));
}

describe('create directory and enter the Project', () => {
  it('creates one explicit leaf directory and enters the returned identity without starting an Agent', async () => {
    const { create, open, register, send } = setup(); await createDirectory(); await screen.findByRole('heading', { name: '新对话' }); expect(create.mock.calls[0][0]).toEqual({ command_id: expect.any(String), parent: 'D:\\work', directory_name: 'new-lab', name: 'new-lab' }); expect(open.mock.calls[0]).toEqual(['created-project', { command_id: expect.any(String) }]); expect(open.mock.calls[0][1].command_id).not.toBe(create.mock.calls[0][0].command_id); expect(register).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled(); expect(within(screen.getByLabelText('主控、模型与思考深度')).getByRole('button', { name: '选择主控' })).toBeEnabled();
  });
  it('retains a successfully created Project when opening fails and retries only its original open command', async () => {
    const { create, open } = setup(); open.mockRejectedValueOnce(new ApiError('invalid_transition', '项目正由另一个服务持有', 409)); await createDirectory(); await screen.findByText('项目正由另一个服务持有'); expect(screen.getByText('目录已登记，正在等待进入项目')).toBeVisible(); expect(screen.getByRole('button', { name: '创建并进入项目' })).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '进入已创建项目' })); await screen.findByRole('heading', { name: '新对话' }); expect(create).toHaveBeenCalledTimes(1); expect(open).toHaveBeenCalledTimes(2); expect(open.mock.calls[1]).toEqual(open.mock.calls[0]);
  });
  it('allows entering a registered creation later without losing its catalog identity', async () => {
    const { create, open } = setup(); open.mockRejectedValueOnce(new ApiError('invalid_transition', '等待释放工作区', 409)); await createDirectory(); await screen.findByText('等待释放工作区'); fireEvent.click(screen.getByRole('button', { name: '稍后进入' })); expect(screen.queryByRole('region', { name: '新建目录处理状态' })).not.toBeInTheDocument(); fireEvent.click(within(screen.getByRole('region', { name: '项目列表' })).getByRole('button', { name: /new-lab.*D:\\work\\new-lab/ })); await screen.findByRole('heading', { name: '新对话' }); expect(create).toHaveBeenCalledTimes(1); expect(open.mock.calls[1][0]).toBe('created-project');
  });
  it('does not silently adopt an existing directory and requires an independent explicit reconciliation', async () => {
    const { create, open, register, created, state } = setup(); create.mockImplementationOnce(async body => ({ command_id: body.command_id, workspace: 'D:\\canonical-work\\new-lab', status: 'needs_confirmation', project: null }));
    const reconcile = vi.spyOn(ApiClient.prototype, 'reconcileProjectCreation').mockImplementation(async original => { state.projects.push(created); return { command_id: original, workspace: created.workspace, status: 'registered', project: created }; });
    await createDirectory(); await screen.findByText('目录已存在，创建结果待核对'); expect(open).not.toHaveBeenCalled(); expect(register).not.toHaveBeenCalled(); expect(screen.getByRole('button', { name: '确认采用此目录' })).toBeDisabled();
    fireEvent.click(screen.getByRole('checkbox', { name: '我已核对该目录，同意将它用于这个项目' })); fireEvent.click(screen.getByRole('button', { name: '确认采用此目录' })); await screen.findByRole('heading', { name: '新对话' });
    expect(reconcile.mock.calls[0]).toEqual([create.mock.calls[0][0].command_id, { command_id: expect.any(String), expected_workspace: 'D:\\canonical-work\\new-lab', confirm_existing: true }]); expect(reconcile.mock.calls[0][1].command_id).not.toBe(create.mock.calls[0][0].command_id); expect(register).not.toHaveBeenCalled();
  });
  it('replays an unknown creation exactly instead of generating another creation identity', async () => {
    const { create, open } = setup(); create.mockRejectedValueOnce(new ApiError('network_error', '创建结果未知')); await createDirectory(); await screen.findByText('创建结果未知'); expect(screen.getByLabelText('父目录路径')).toBeDisabled(); expect(open).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '重新检查' })); fireEvent.click(await screen.findByRole('button', { name: '重试原请求' })); await screen.findByRole('heading', { name: '新对话' }); expect(create).toHaveBeenCalledTimes(2); expect(create.mock.calls[1]).toEqual(create.mock.calls[0]); expect(open).toHaveBeenCalledTimes(1);
  });
  it('retains the confirmation request across an unknown result and a later authentication failure', async () => {
    const { create, state, created } = setup(); create.mockImplementationOnce(async body => ({ command_id: body.command_id, workspace: created.workspace, status: 'needs_confirmation', project: null }));
    const reconcile = vi.spyOn(ApiClient.prototype, 'reconcileProjectCreation').mockRejectedValueOnce(new ApiError('network_error', '核对结果未知')).mockRejectedValueOnce(new ApiError('authentication_required', '密钥失效', 401)).mockImplementation(async original => { state.projects.push(created); return { command_id: original, workspace: created.workspace, status: 'registered', project: created } as ProjectCreateResult; });
    await createDirectory(); fireEvent.click(await screen.findByRole('checkbox', { name: '我已核对该目录，同意将它用于这个项目' })); fireEvent.click(screen.getByRole('button', { name: '确认采用此目录' })); await screen.findByText('核对结果未知'); fireEvent.click(screen.getByRole('button', { name: '重新检查' })); fireEvent.click(await screen.findByRole('button', { name: '重试原请求' })); await screen.findByRole('dialog', { name: '重新连接本地服务' });
    fireEvent.change(screen.getByLabelText('启动密钥'), { target: { value: 'new-token' } }); fireEvent.click(screen.getByRole('button', { name: '连接工作区' })); await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await screen.findByRole('heading', { name: '新对话' }); expect(reconcile.mock.calls[2]).toEqual(reconcile.mock.calls[0]); expect(reconcile.mock.calls[1]).toEqual(reconcile.mock.calls[0]); expect(create).toHaveBeenCalledTimes(1);
  });
  it('keeps target-exists failures recoverable without treating them as implicit registration', async () => {
    const { create, register, open } = setup(); create.mockRejectedValueOnce(new ApiError('workspace_target_exists', '目标目录已存在，请使用打开已有目录', 409)); await createDirectory(); await screen.findByText('目标目录已存在，请使用打开已有目录'); expect(register).not.toHaveBeenCalled(); expect(open).not.toHaveBeenCalled(); expect(screen.getByLabelText('父目录路径')).toHaveValue('D:\\work'); fireEvent.click(screen.getByRole('radio', { name: '打开已有目录' })); expect(screen.getByLabelText('已有目录路径')).toBeEnabled();
  });
});
