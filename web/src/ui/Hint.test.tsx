import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { RefreshCw } from 'lucide-react';
import { describe, expect, it, vi } from 'vitest';
import { HintProvider, IconButton, Modal } from '.';

describe('icon hints', () => {
  it('opens on keyboard focus, dismisses on Escape, and lets a single Escape close an enclosing dialog', async () => {
    const action = vi.fn(); const user = userEvent.setup();
    const standalone = render(<HintProvider><IconButton label="重新读取资料" title="重新读取这个版本" icon={<RefreshCw/>} onClick={action}/></HintProvider>);
    await user.tab();
    expect(await screen.findByRole('tooltip')).toHaveTextContent('重新读取这个版本');
    expect(screen.getByRole('button', { name: '重新读取资料' })).toHaveFocus();
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('tooltip')).not.toBeInTheDocument());
    await user.keyboard('{Enter}'); expect(action).toHaveBeenCalledOnce();
    standalone.unmount();

    const close = vi.fn();
    render(<HintProvider><Modal title="资料" onClose={close}><IconButton label="重新读取资料" title="重新读取这个版本" icon={<RefreshCw/>} onClick={action}/></Modal></HintProvider>);
    await user.tab();
    expect(await screen.findByRole('tooltip')).toHaveTextContent('重新读取这个版本');
    expect(screen.getByRole('button', { name: '重新读取资料' })).toHaveFocus();
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('tooltip')).not.toBeInTheDocument());
    expect(close).toHaveBeenCalledOnce();
  });

  it('uses a delayed hover hint and removes it on pointer exit or unmount', async () => {
    const view = render(<IconButton label="刷新列表" icon={<RefreshCw/>}/>);
    const button = screen.getByRole('button', { name: '刷新列表' });
    vi.spyOn(button, 'getBoundingClientRect').mockReturnValue(new DOMRect(10, 10, 32, 32));
    fireEvent.pointerMove(button, { pointerType: 'mouse' });
    expect(await screen.findByRole('tooltip')).toHaveTextContent('刷新列表');
    fireEvent(button, new MouseEvent('pointerleave', { clientX: 42, clientY: 26 }));
    fireEvent(document, new MouseEvent('pointermove', { clientX: 1000, clientY: 1000 }));
    await waitFor(() => expect(screen.queryByRole('tooltip')).not.toBeInTheDocument());
    button.focus(); await screen.findByRole('tooltip'); view.unmount();
    expect(screen.queryByRole('tooltip')).not.toBeInTheDocument();
  });

  it('does not intercept Escape sent to another control in the dialog', async () => {
    const close = vi.fn();
    render(<Modal title="快速切换" onClose={close}><IconButton label="刷新" icon={<RefreshCw/>}/><input aria-label="搜索"/></Modal>);
    screen.getByRole('button', { name: '刷新' }).focus(); await screen.findByRole('tooltip');
    fireEvent.keyDown(screen.getByRole('textbox', { name: '搜索' }), { key: 'Escape' });
    expect(close).toHaveBeenCalledOnce();
  });
});
