import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { instances, project, runtimeCatalog } from '../test/chatFixtures';
import ChatAgentPicker from './ChatAgentPicker';
import ChatModelPicker from './ChatModelPicker';
import type { AgentInstance, NativeProfileState, ProjectSnapshot } from './types';

const people: AgentInstance[] = [
  { ...instances[1], instance_id: 'current', label: '当前助手', availability: 'available', model: 'current-model' },
  { ...instances[1], instance_id: 'candidate', label: '候选助手', availability: 'available', model: 'candidate-model' },
];
const profile: NativeProfileState = { configured: true, selection: null, consent: { copy_configuration: false, copy_file_credentials: false }, suggested_source: null, capabilities: { automatic: true, fine: true, summary_only: true, reason: null } };
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
function assistant() {
  const api = new ApiClient('key');
  const currentProject = project({ version: '5', coordinator: { instance_id: 'current', session_id: 'registered-session' }, executor_ids: [] });
  vi.spyOn(api, 'nativeProfile').mockResolvedValue(profile);
  vi.spyOn(api, 'project').mockResolvedValue(currentProject);
  const save = vi.spyOn(api, 'selectCoordinator').mockResolvedValue(project({ version: '6', coordinator: { instance_id: 'candidate', session_id: null } }));
  const props = { api, project: currentProject, instances: people, connected: true, onClose: vi.fn(), onSaved: vi.fn(), onCreate: vi.fn(), onConfigure: vi.fn(), onManage: vi.fn(), onRefresh: vi.fn().mockResolvedValue(undefined), onFailure: vi.fn() };
  render(<ChatAgentPicker {...props}/>);
  return { api, props, save };
}

describe('compact picker exit protection', () => {
  it('cannot close through the current assistant while a coordinator switch is in flight', async () => {
    const { props, save } = assistant(); const pending = deferred<ProjectSnapshot>(); save.mockReturnValueOnce(pending.promise);
    fireEvent.click(screen.getByRole('option', { name: /候选助手/ }));
    await waitFor(() => expect(screen.getByRole('option', { name: /候选助手/ })).toHaveAttribute('aria-busy', 'true'));
    const current = screen.getByRole('option', { name: /当前助手/ });
    fireEvent.click(current); fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    expect(props.onClose).not.toHaveBeenCalled(); expect(current).toHaveAttribute('aria-disabled', 'true'); expect(save).toHaveBeenCalledTimes(1);
    await act(async () => pending.resolve(project({ version: '6', coordinator: { instance_id: 'candidate', session_id: null } })));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledTimes(1));
  });

  it('keeps an uncertain assistant command available for an exact retry instead of closing through the current row', async () => {
    const { props, save } = assistant(); save.mockRejectedValueOnce(new ApiError('network_error', '回执丢失'));
    fireEvent.click(screen.getByRole('option', { name: /候选助手/ }));
    await screen.findByText('尚未确认请求结果');
    const original = save.mock.calls[0];
    const current = screen.getByRole('option', { name: /当前助手/ });
    fireEvent.click(current); fireEvent.click(screen.getByRole('option', { name: /候选助手/ }));
    expect(props.onClose).not.toHaveBeenCalled(); expect(current).toHaveAttribute('aria-disabled', 'true'); expect(save).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: '重试原请求' }));
    await waitFor(() => expect(props.onSaved).toHaveBeenCalledTimes(1));
    expect(save.mock.calls[1]).toEqual(original);
  });

  it('announces the current model as disabled when an unknown write prevents closing', async () => {
    const api = new ApiClient('key');
    vi.spyOn(api, 'agentModels').mockResolvedValue({ runtime: runtimeCatalog.items[0], items: [], default_model: null, notices: [] });
    const save = vi.spyOn(api, 'saveInstance').mockRejectedValueOnce(new ApiError('network_error', '回执丢失'));
    const onClose = vi.fn();
    render(<ChatModelPicker api={api} projectId="project-research" instance={people[0]} instances={people} connected onClose={onClose} onSaved={vi.fn()} onRefresh={vi.fn().mockResolvedValue(undefined)} onFailure={vi.fn()}/>);
    fireEvent.click(await screen.findByRole('option', { name: /^candidate-model/ }));
    await screen.findByText('尚未确认请求结果');
    const current = screen.getByRole('option', { name: /^current-model/ }); fireEvent.click(current);
    expect(onClose).not.toHaveBeenCalled(); expect(save).toHaveBeenCalledTimes(1); expect(current).toHaveAttribute('aria-disabled', 'true');
  });
});
