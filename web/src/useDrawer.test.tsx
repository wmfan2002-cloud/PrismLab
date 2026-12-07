import { act, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { useDrawer } from './useDrawer';
import { ChatLayout } from './chat/ChatLayout';
import { requestWorkspaceLayout } from './chat/workspaceLayout';
import { IconButton } from './ui/Button';

function Harness() {
  const [open, setOpen] = useState(false); const drawer = useDrawer(open, () => setOpen(false));
  return <><button ref={drawer.trigger} onClick={() => setOpen(true)}>展开导航</button><aside ref={drawer.panel} inert={drawer.hidden} aria-hidden={drawer.hidden || undefined} aria-label="导航"><IconButton label="关闭导航" icon={<span aria-hidden>×</span>} onClick={() => setOpen(false)}/><button>最后操作</button></aside></>;
}
function PinnedChat({ readingPane = false }: { readingPane?: boolean }) {
  const [open, setOpen] = useState(false); const [view, setView] = useState<'collaboration' | 'material'>('collaboration');
  return <ChatLayout title="讨论" conversation={<p>聊天</p>} composer={<input aria-label="聊天输入"/>} collaboration={<button>处理本组任务</button>} material={readingPane ? <div className="material-dock-reading" role="region" aria-label="固定资料阅读区" tabIndex={0}><button>阅读固定版本</button></div> : <button>阅读固定版本</button>} collaborationOpen={open} onToggleCollaboration={() => setOpen(value => !value)} sideView={view} onSideView={setView}/>;
}
describe('responsive drawer keyboard boundaries', () => {
  it('closes a drawer with one Escape even when its focused icon has an open hint', async () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    render(<Harness/>); const trigger = screen.getByRole('button', { name: '展开导航' }); fireEvent.click(trigger);
    const close = screen.getByRole('button', { name: '关闭导航' }); expect(close).toHaveFocus(); await screen.findByRole('tooltip');
    fireEvent.keyDown(close, { key: 'Escape' });
    expect(document.querySelector('aside')).toHaveAttribute('inert'); expect(trigger).toHaveFocus();
  });
  it('closes the auxiliary menu locally, then restores it after closing the narrow drawer', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    render(<PinnedChat/>);
    const menu = screen.getByRole('button', { name: '对话工具' }); fireEvent.click(menu);
    fireEvent.keyDown(screen.getByRole('button', { name: '专注聊天' }), { key: 'Escape' });
    expect(menu).toHaveFocus(); expect(menu).toHaveAttribute('aria-expanded', 'false'); expect(screen.queryByRole('complementary', { name: '协作与固定资料' })).not.toBeInTheDocument();
    const toggle = screen.getByRole('button', { name: '打开右栏' }); fireEvent.click(toggle);
    const close = screen.getByRole('button', { name: '关闭右栏' }); close.focus();
    fireEvent.keyDown(close, { key: 'Escape' }); expect(screen.queryByRole('complementary', { name: '协作与固定资料' })).not.toBeInTheDocument(); expect(toggle).toHaveFocus();
  });
  it('honors the reading target chosen by the owner instead of moving focus back to the first tab', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    render(<PinnedChat readingPane/>);
    const toggle = screen.getByRole('button', { name: '打开右栏' }); fireEvent.click(toggle);
    fireEvent.click(screen.getByRole('button', { name: '继续阅读' }));
    expect(screen.getByRole('region', { name: '固定资料阅读区' })).toHaveFocus();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(toggle).toHaveFocus();
  });
  it('cycles only visible controls when switching between collaboration and a cached material panel', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    render(<PinnedChat/>); fireEvent.click(screen.getByRole('button', { name: '打开右栏' }));
    const first = screen.getByRole('button', { name: '继续阅读' }); const task = screen.getByRole('button', { name: '处理本组任务' });
    first.focus(); fireEvent.keyDown(document, { key: 'Tab', shiftKey: true }); expect(task).toHaveFocus(); fireEvent.keyDown(document, { key: 'Tab' }); expect(first).toHaveFocus();
    fireEvent.click(first);
    // Single-panel reading adds a real return action before the context actions. It is now the first visible control.
    const back = screen.getByRole('button', { name: '返回对话' }); const read = screen.getByRole('button', { name: '阅读固定版本' });
    expect(screen.getByRole('button', { name: '关闭右栏' })).toBeVisible(); expect(task).not.toBeVisible(); expect(screen.getByLabelText('聊天输入').closest('.chat-main')).toHaveAttribute('inert');
    back.focus(); fireEvent.keyDown(document, { key: 'Tab', shiftKey: true }); expect(read).toHaveFocus();
    fireEvent.keyDown(document, { key: 'Tab' }); expect(back).toHaveFocus();
    fireEvent.click(back); act(() => { requestWorkspaceLayout('tasks'); }); expect(screen.queryByRole('button', { name: '返回对话' })).not.toBeInTheDocument(); expect(screen.queryByRole('button', { name: '阅读固定版本' })).not.toBeInTheDocument(); expect(screen.getByLabelText('聊天输入').closest('.chat-main')).not.toHaveAttribute('inert');
    const reopenedFirst = screen.getByRole('button', { name: '继续阅读' }); reopenedFirst.focus(); fireEvent.keyDown(document, { key: 'Tab', shiftKey: true }); expect(screen.getByRole('button', { name: '处理本组任务' })).toHaveFocus(); fireEvent.keyDown(document, { key: 'Tab' }); expect(reopenedFirst).toHaveFocus();
  });
  it('traps narrow-drawer Tab, defers to modal dialogs, and restores the trigger on Escape', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() } as unknown as MediaQueryList);
    render(<Harness/>); const trigger = screen.getByRole('button', { name: '展开导航' }); fireEvent.click(trigger); const first = screen.getByRole('button', { name: '关闭导航' }); const last = screen.getByRole('button', { name: '最后操作' });
    expect(first).toHaveFocus(); fireEvent.keyDown(document, { key: 'Tab', shiftKey: true }); expect(last).toHaveFocus(); fireEvent.keyDown(document, { key: 'Tab' }); expect(first).toHaveFocus();
    const modal = document.createElement('div'); modal.setAttribute('role', 'dialog'); modal.setAttribute('aria-modal', 'true'); document.body.append(modal); fireEvent.keyDown(document, { key: 'Escape' }); expect(first).toHaveFocus(); modal.remove();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(trigger).toHaveFocus(); expect(screen.queryByRole('complementary', { name: '导航' })).not.toBeInTheDocument();
  });
  it('updates hidden keyboard state when the viewport crosses the navigation breakpoint', () => {
    let changed: ((event: MediaQueryListEvent) => void) | undefined; const remove = vi.fn();
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: false, addEventListener: (_event: string, callback: (event: MediaQueryListEvent) => void) => { changed = callback; }, removeEventListener: remove } as unknown as MediaQueryList);
    const { unmount } = render(<Harness/>); expect(screen.getByRole('complementary', { name: '导航' })).not.toHaveAttribute('inert');
    act(() => changed?.({ matches: true } as MediaQueryListEvent)); expect(screen.queryByRole('complementary', { name: '导航' })).not.toBeInTheDocument();
    act(() => changed?.({ matches: false } as MediaQueryListEvent)); expect(screen.getByRole('complementary', { name: '导航' })).not.toHaveAttribute('inert'); unmount(); expect(remove).toHaveBeenCalled();
  });
  it('does not steal modal focus when an underlying drawer closes at a breakpoint', () => {
    let changed: ((event: MediaQueryListEvent) => void) | undefined;
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener: (_event: string, callback: (event: MediaQueryListEvent) => void) => { changed = callback; }, removeEventListener: vi.fn() } as unknown as MediaQueryList);
    render(<Harness/>); fireEvent.click(screen.getByRole('button', { name: '展开导航' }));
    const modal = document.createElement('div'); modal.setAttribute('role', 'dialog'); modal.setAttribute('aria-modal', 'true');
    const control = document.createElement('button'); control.textContent = '对话框操作'; modal.append(control); document.body.append(modal); control.focus();
    act(() => changed?.({ matches: false } as MediaQueryListEvent)); expect(control).toHaveFocus(); modal.remove();
  });
  it('does not steal an open dialog when a desktop panel becomes a narrow drawer', () => {
    let changed: ((event: MediaQueryListEvent) => void) | undefined;
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: false, addEventListener: (_event: string, callback: (event: MediaQueryListEvent) => void) => { changed = callback; }, removeEventListener: vi.fn() } as unknown as MediaQueryList);
    render(<Harness/>); fireEvent.click(screen.getByRole('button', { name: '展开导航' }));
    const modal = document.createElement('div'); modal.setAttribute('role', 'dialog'); modal.setAttribute('aria-modal', 'true'); const control = document.createElement('button'); modal.append(control); document.body.append(modal); control.focus();
    try { act(() => changed?.({ matches: true } as MediaQueryListEvent)); expect(control).toHaveFocus(); } finally { modal.remove(); }
  });
});
