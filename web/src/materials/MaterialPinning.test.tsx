import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError } from '../api';
import { material } from '../test/materialFixtures';
import MaterialDetail from './MaterialDetail';
import MaterialWorkspace from './MaterialWorkspace';
import type { MaterialView } from './types';

function backend(value = material(), latest = value) {
  const api = new ApiClient('test'); const pin = vi.fn(); const close = vi.fn(); const failure = vi.fn();
  const read = vi.spyOn(api, 'material').mockImplementation(async (_project, _id, version) => version === value.version ? value : latest);
  vi.spyOn(api, 'materials').mockResolvedValue({ items: [latest], total: 1, next_after: null });
  vi.spyOn(api, 'materialVersions').mockResolvedValue({ items: value.version === latest.version ? [value] : [latest, value], total: value.version === latest.version ? 1 : 2, next_after: null });
  vi.spyOn(api, 'materialComments').mockReturnValue({ list: vi.fn(async ref => ({ material: ref, latest_material_version: ref.version, items: [], total: 0, open: 0, next_after: null, max_text_bytes: 16000 })) } as unknown as ReturnType<ApiClient['materialComments']>);
  const initial = { material_id: value.material_id, version: value.version };
  const props = { api, projectId: 'p', connected: true, onClose: close, onFailure: failure, onPin: pin, initial };
  return { api, read, pin, close, failure, initial, props, detail: { api, projectId: 'p', connected: true, target: initial, materials: [value], onBack: close, onEdit: vi.fn(), onOpenMaterial: vi.fn(), onFailure: failure, onPin: pin } };
}

describe('pinning a saved material from its guarded workspace', () => {
  it('passes only the currently displayed old version and leaves closing to its caller', async () => {
    const old = material({ version: '9007199254740993', latest_version: '9007199254740994' }); const latest = material({ version: '9007199254740994', latest_version: '9007199254740994' });
    const b = backend(old, latest); render(<MaterialWorkspace {...b.props}/>);
    const pin = await screen.findByRole('button', { name: '固定在聊天旁' }); await waitFor(() => expect(pin).toBeEnabled()); fireEvent.click(pin);
    expect(b.pin).toHaveBeenCalledExactlyOnceWith(b.initial); expect(b.close).not.toHaveBeenCalled(); expect(b.read).toHaveBeenCalledWith('p', old.material_id, old.version);
  });

  it('keeps old callers without a pin callback unchanged', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props} onPin={undefined}/>);
    expect(await screen.findByRole('button', { name: '编辑资料' })).toBeVisible(); expect(screen.queryByRole('button', { name: '固定在聊天旁' })).not.toBeInTheDocument();
  });

  it('does not pin list metadata until the exact read succeeds, or while that read is uncertain', async () => {
    const b = backend(); let fail!: (error: ApiError) => void; b.read.mockImplementationOnce(() => new Promise((_resolve, reject) => { fail = reject; }));
    render(<MaterialDetail {...b.detail}/>); const pin = screen.getByRole('button', { name: '固定在聊天旁' }); expect(pin).toBeDisabled(); fireEvent.click(pin); expect(b.pin).not.toHaveBeenCalled();
    await act(async () => fail(new ApiError('storage', '版本读取未完成。', 503))); expect(await screen.findByRole('alert')).toHaveTextContent('版本读取未完成。'); expect(pin).toBeDisabled();
    fireEvent.click(screen.getByRole('button', { name: '重新读取' })); await waitFor(() => expect(pin).toBeEnabled()); fireEvent.click(pin); expect(b.pin).toHaveBeenCalledWith(b.initial);
  });

  it('does not pin when the server returned a different saved version', async () => {
    const b = backend(); b.read.mockResolvedValue(material({ version: '2', latest_version: '2' }));
    render(<MaterialDetail {...b.detail}/>); expect(await screen.findByRole('alert')).toHaveTextContent('返回的资料与所选版本不一致');
    fireEvent.click(screen.getByRole('button', { name: '固定在聊天旁' })); expect(b.pin).not.toHaveBeenCalled();
  });

  it('does not leave an in-flight edit or pin an unconfirmed offline version', async () => {
    const old = material({ latest_version: '2' }); const b = backend(old); let deliver!: (value: MaterialView) => void;
    const view = render(<MaterialDetail {...b.detail}/>); await waitFor(() => expect(screen.getByRole('button', { name: '固定在聊天旁' })).toBeEnabled());
    b.read.mockImplementationOnce(() => new Promise(resolve => { deliver = resolve; })); fireEvent.click(screen.getByRole('button', { name: '编辑最新版本' }));
    expect(screen.getByRole('button', { name: '固定在聊天旁' })).toBeDisabled(); fireEvent.click(screen.getByRole('button', { name: '固定在聊天旁' })); expect(b.pin).not.toHaveBeenCalled();
    await act(async () => deliver(material({ version: '2', latest_version: '2' }))); expect(b.detail.onEdit).toHaveBeenCalledOnce();
    view.rerender(<MaterialDetail {...b.detail} connected={false}/>); expect(screen.getByRole('button', { name: '固定在聊天旁' })).toBeDisabled(); expect(b.pin).not.toHaveBeenCalled();
  });

  it('keeps dirty editor content behind the existing discard guard and offers pin only after returning', async () => {
    const b = backend(); render(<MaterialWorkspace {...b.props}/>); fireEvent.click(await screen.findByRole('button', { name: '编辑资料' }));
    fireEvent.change(screen.getByLabelText('记录正文'), { target: { value: '尚未保存的补充实验安排。' } });
    expect(screen.queryByRole('button', { name: '固定在聊天旁' })).not.toBeInTheDocument(); fireEvent.click(screen.getByRole('button', { name: '取消编辑' }));
    expect(screen.getByRole('dialog', { name: '放弃未保存的编辑？' })).toBeVisible(); fireEvent.click(screen.getByRole('button', { name: '继续编辑' }));
    expect(screen.getByLabelText('记录正文')).toHaveValue('尚未保存的补充实验安排。'); expect(b.pin).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: '取消编辑' })); fireEvent.click(screen.getByRole('button', { name: '放弃编辑' }));
    await waitFor(() => expect(screen.getByRole('button', { name: '固定在聊天旁' })).toBeEnabled()); fireEvent.click(screen.getByRole('button', { name: '固定在聊天旁' }));
    expect(b.pin).toHaveBeenCalledWith(b.initial); expect(screen.getByText('先核对基线，再做对照实验。')).toBeVisible();
  });
});
