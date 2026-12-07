import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, type DirectoryPickerResult } from '../api';
import ProjectSwitcher from './ProjectSwitcher';

const projects = [
  { id: 'a', name: '论文复核', workspace: 'D:\\research\\paper' },
  { id: 'b', name: '实验对照', workspace: 'D:\\research\\experiments' },
];
function setup(overrides: Partial<Parameters<typeof ProjectSwitcher>[0]> = {}) {
  const props = { current: projects[0], projects, disabled: false, ready: true, onSelect: vi.fn(), onRegister: vi.fn(), onManualPath: vi.fn(), onCreate: vi.fn(), onAllProjects: vi.fn(), onPickerStateChange: vi.fn(), onPickerFailure: vi.fn(), ...overrides };
  const view = render(<ProjectSwitcher {...props}/>);
  return { ...view, props };
}
function open() { const trigger = screen.getByRole('button', { name: /论文复核 切换项目/ }); fireEvent.click(trigger); return trigger; }
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

describe('sidebar project menu', () => {
  it('searches registered projects and selects the exact project without stopping anything', () => {
    const { props } = setup(); const trigger = open();
    expect(screen.queryByRole('textbox', { name: '搜索项目' })).not.toBeInTheDocument();
    const input = screen.getByRole('searchbox', { name: '搜索项目' }); expect(input).toHaveFocus();
    fireEvent.change(input, { target: { value: 'experiments' } });
    expect(screen.queryByRole('button', { name: /论文复核 D:/ })).not.toBeInTheDocument();
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(props.onSelect).toHaveBeenCalledOnce(); expect(props.onSelect).toHaveBeenCalledWith('b'); expect(props.onRegister).not.toHaveBeenCalled();
    expect(screen.queryByRole('group', { name: '项目菜单' })).not.toBeInTheDocument(); expect(trigger).toHaveFocus();
  });

  it('closes the current project choice without opening a new project', () => {
    const { props } = setup(); const trigger = open(); fireEvent.keyDown(screen.getByRole('searchbox'), { key: 'Enter' });
    expect(props.onSelect).not.toHaveBeenCalled(); expect(trigger).toHaveFocus(); expect(trigger).toHaveAttribute('aria-expanded', 'false');
  });

  it('keeps composition keys inside the IME instead of choosing or dismissing', () => {
    const { props } = setup(); open(); const input = screen.getByRole('searchbox');
    fireEvent.change(input, { target: { value: '实验' } }); fireEvent.compositionStart(input);
    fireEvent.keyDown(input, { key: 'Enter' }); fireEvent.keyDown(input, { key: 'ArrowDown' }); fireEvent.keyDown(input, { key: 'Escape' });
    expect(props.onSelect).not.toHaveBeenCalled(); expect(input).toHaveFocus(); expect(screen.getByRole('group', { name: '项目菜单' })).toBeVisible();
    fireEvent.compositionEnd(input); fireEvent.keyDown(input, { key: 'Enter', isComposing: true }); fireEvent.keyDown(input, { key: 'Escape', keyCode: 229 });
    expect(props.onSelect).not.toHaveBeenCalled(); expect(screen.getByRole('group', { name: '项目菜单' })).toBeVisible();
    fireEvent.keyDown(input, { key: 'Enter' }); expect(props.onSelect).toHaveBeenCalledOnce(); expect(props.onSelect).toHaveBeenCalledWith('b');
  });

  it('supports arrows and Escape and exposes a useful empty search', async () => {
    const user = userEvent.setup(); const { props } = setup(); const trigger = open();
    await user.keyboard('{ArrowDown}'); expect(screen.getByRole('button', { name: /论文复核 D:/ })).toHaveFocus();
    await user.keyboard('{ArrowDown}{Enter}'); expect(props.onSelect).toHaveBeenCalledOnce(); expect(props.onSelect).toHaveBeenCalledWith('b');
    fireEvent.click(trigger); fireEvent.change(screen.getByRole('searchbox'), { target: { value: 'nothing-matches' } });
    expect(screen.getByRole('status')).toHaveTextContent('没有匹配的项目');
    await user.keyboard('{Escape}'); expect(trigger).toHaveFocus(); expect(trigger).toHaveAttribute('aria-expanded', 'false');
  });

  it('closes when another operation locks the shell, and cannot choose while offline', () => {
    const { props, rerender } = setup(); open();
    rerender(<ProjectSwitcher {...props} ready={false}/>);
    const next = screen.getByRole('button', { name: /实验对照/ }); expect(next).toBeDisabled(); fireEvent.click(next); expect(props.onSelect).not.toHaveBeenCalled();
    rerender(<ProjectSwitcher {...props} disabled/>);
    expect(screen.queryByRole('group', { name: '项目菜单' })).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: /切换项目/ })).toBeDisabled();
  });

  it('uses the manual path route when native folder picking is unsupported', async () => {
    const api = new ApiClient('key'); vi.spyOn(api, 'directoryPickerSupport').mockResolvedValue({ supported: false }); const start = vi.spyOn(api, 'startDirectoryPicker');
    const { props } = setup({ directoryPicker: api }); open();
    const choose = await screen.findByRole('button', { name: /打开文件夹/ }); await waitFor(() => expect(choose).toBeEnabled()); fireEvent.click(choose);
    expect(props.onManualPath).toHaveBeenCalledOnce(); expect(start).not.toHaveBeenCalled(); expect(props.onRegister).not.toHaveBeenCalled();
  });

  it('treats a cancelled system dialog as no registration and releases the pending lock', async () => {
    const api = new ApiClient('key'); vi.spyOn(api, 'directoryPickerSupport').mockResolvedValue({ supported: true });
    const completion = deferred<DirectoryPickerResult>(); const start = vi.spyOn(api, 'startDirectoryPicker').mockReturnValueOnce(completion.promise);
    const { props, rerender } = setup({ directoryPicker: api }); const trigger = open();
    const choose = screen.getByRole('button', { name: /打开文件夹/ }); await waitFor(() => expect(choose).toBeEnabled()); fireEvent.click(choose);
    await waitFor(() => expect(props.onPickerStateChange).toHaveBeenLastCalledWith(true));
    rerender(<ProjectSwitcher {...props} disabled/>);
    // jsdom does not blur a disabled button like Chrome does; removing a temporary focus target matches that state.
    const focusSink = document.createElement('button'); document.body.append(focusSink); focusSink.focus(); focusSink.remove();
    expect(document.activeElement).toBe(document.body);
    await act(async () => completion.resolve({ request_id: start.mock.calls[0][0].request_id, state: 'cancelled', directory: null, message: null }));
    rerender(<ProjectSwitcher {...props}/>);
    expect(props.onRegister).not.toHaveBeenCalled(); expect(props.onSelect).not.toHaveBeenCalled(); expect(props.onPickerStateChange).toHaveBeenLastCalledWith(false); expect(trigger).toHaveFocus();
  });

  it('retries an unknown native result using the same request and registers the selected directory once', async () => {
    const api = new ApiClient('key'); vi.spyOn(api, 'directoryPickerSupport').mockResolvedValue({ supported: true });
    const start = vi.spyOn(api, 'startDirectoryPicker').mockRejectedValueOnce(new ApiError('network_error', '回执丢失')).mockImplementation(async ({ request_id }) => ({ request_id, state: 'selected', directory: 'D:\\qa\\selected', message: null }));
    const { props } = setup({ directoryPicker: api }); open();
    const choose = screen.getByRole('button', { name: /打开文件夹/ }); await waitFor(() => expect(choose).toBeEnabled()); fireEvent.click(choose);
    fireEvent.click(await screen.findByRole('button', { name: '重试目录选择' }));
    await waitFor(() => expect(props.onRegister).toHaveBeenCalledOnce()); expect(props.onRegister).toHaveBeenCalledWith('D:\\qa\\selected');
    expect(start).toHaveBeenCalledTimes(2); expect(start.mock.calls[1]).toEqual(start.mock.calls[0]); expect(props.onPickerStateChange).toHaveBeenLastCalledWith(false);
  });
});
