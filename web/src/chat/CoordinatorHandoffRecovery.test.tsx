import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import App from '../App';
import { ApiClient, ApiError, saveToken } from '../api';
import { chatBackend, instances, project } from '../test/chatFixtures';
import { coordinatorPreview } from '../test/projectEntryFixtures';
import CoordinatorHandoffRecovery from './CoordinatorHandoffRecovery';
import type { CoordinatorWrite } from './types';

function original(): CoordinatorWrite { const preview = coordinatorPreview(); return { command_id: 'original-handoff', expected_version: preview.version, instance_id: preview.to!.instance_id, executor_ids: preview.executor_ids, mode: preview.mode, handoff: { expected_preview: preview, note: '已确认的补充' } }; }
describe('persisted handoff recovery', () => {
  it('replays the complete stored command after page reopening, without obtaining a new preview or changing its note', async () => {
    const request = original(); request.mode = 'automatic'; request.executor_ids = ['codex-one']; request.handoff!.expected_preview.mode = 'automatic'; request.handoff!.expected_preview.executor_ids = ['codex-one']; const { state } = chatBackend(project({ coordinator: { instance_id: 'claude-one', session_id: 'old-session' }, handoff_pending: true, handoff_recovery: request }));
    const select = vi.spyOn(ApiClient.prototype, 'selectCoordinator').mockImplementation(async () => { state.project = { ...state.project, version: '9', handoff_pending: false, handoff_recovery: null, coordinator: { instance_id: 'codex-one', session_id: null } }; return state.project; }); const preview = vi.spyOn(ApiClient.prototype, 'previewCoordinator'); const send = vi.spyOn(ApiClient.prototype, 'sendMessage');
    saveToken('key'); render(<App/>); fireEvent.click(await screen.findByRole('button', { name: '查看待处理事项' })); await waitFor(() => expect(screen.getByRole('button', { name: /继续原已确认交接/ })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: /继续原已确认交接/ })); expect(screen.getByRole('textbox', { name: /交接补充/ })).toHaveValue('已确认的补充'); expect(screen.getByRole('textbox', { name: /交接补充/ })).toBeDisabled(); expect(screen.getByText('控制模式：自动模式 · 执行者：分析实例')).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '重试原交接' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument()); expect(select.mock.calls[0]).toEqual(['project-research', request]); expect(preview).not.toHaveBeenCalled(); expect(send).not.toHaveBeenCalled(); expect(await screen.findByRole('heading', { name: '分析实例' })).toBeVisible();
  });
  it('keeps repeated uncertain recovery requests identical and does not claim the handoff succeeded', async () => {
    const api = new ApiClient('key'); const request = original(); const saved = vi.fn(); const select = vi.spyOn(api, 'selectCoordinator').mockRejectedValueOnce(new ApiError('storage_error', '交接写入结果未知', 500)).mockResolvedValue(project()); const current = project({ handoff_pending: true, handoff_recovery: request });
    render(<CoordinatorHandoffRecovery api={api} project={current} instances={instances} connected onClose={vi.fn()} onSaved={saved} onFailure={vi.fn()}/>); fireEvent.click(screen.getByRole('button', { name: '重试原交接' })); await screen.findByText('交接写入结果未知'); expect(saved).not.toHaveBeenCalled(); expect(screen.getByRole('button', { name: '重试原交接' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '重试原请求' })); await waitFor(() => expect(saved).toHaveBeenCalled()); expect(select.mock.calls[1]).toEqual(select.mock.calls[0]);
  });
  it('retains the original request after a deterministic process-recovery block and explains the existing recovery path', async () => {
    const api = new ApiClient('key'); const request = original(); const select = vi.spyOn(api, 'selectCoordinator').mockRejectedValue(new ApiError('invalid_transition', '旧主控进程需要核对', 409)); const current = project({ handoff_pending: true, handoff_recovery: request, recovery_items: [{ session_id: 'old-session', instance_id: 'old', role: 'coordinator', task_id: null, run_id: null, revision: null, can_resume: false, can_end: true, can_start_new: false, reason: '确认原进程是否退出' }] }); const close = vi.fn();
    const view = render(<CoordinatorHandoffRecovery api={api} project={current} instances={instances} connected onClose={close} onSaved={vi.fn()} onFailure={vi.fn()}/>); fireEvent.click(screen.getByRole('button', { name: '重试原交接' })); await screen.findByText('旧主控进程需要核对'); expect(screen.getByText(/确认结束后再重试原交接/)).toBeVisible(); expect(screen.getByRole('button', { name: '返回' })).toBeEnabled(); fireEvent.click(screen.getByRole('button', { name: '返回' })); expect(close).toHaveBeenCalled();
    view.rerender(<CoordinatorHandoffRecovery api={api} project={{ ...current, handoff_pending: false, handoff_recovery: null }} instances={instances} connected onClose={close} onSaved={vi.fn()} onFailure={vi.fn()}/>); expect(screen.getByRole('button', { name: '重试原交接' })).toBeDisabled(); expect(screen.getByText(/已不再等待恢复/)).toBeVisible();
  });
});
