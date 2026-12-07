import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Modal } from './Modal';

afterEach(() => { vi.unstubAllGlobals(); });

it('traps focus on visible controls and summaries, not controls inside a collapsed section', () => {
  render(<Modal title="索引" onClose={vi.fn()}><button>查看任务</button><details><summary>更多记录</summary><button>隐藏记录</button></details></Modal>);
  const close = screen.getByRole('button', { name: '关闭对话框' }); close.focus();
  fireEvent.keyDown(document, { key: 'Tab', shiftKey: true }); expect(screen.getByText('更多记录')).toHaveFocus();
  fireEvent.keyDown(document, { key: 'Tab' }); expect(close).toHaveFocus();
});

it('suspends nested forms without losing inputs, scroll state or their original return focus', () => {
  const opener = document.createElement('button'); document.body.append(opener); opener.focus(); document.body.style.overflow = 'auto';
  const close = vi.fn();
  const form = (active: boolean, child: boolean) => <Modal active={active} title="运行详情" onClose={close}><input aria-label="运行草稿" defaultValue="继续核对"/><Modal active={active && child} title="派发配置" onClose={close}><input data-autofocus aria-label="派发草稿" defaultValue="本次选择"/></Modal></Modal>;
  const view = render(form(true, true)); expect(screen.getByRole('textbox', { name: '派发草稿' })).toHaveFocus();
  expect(document.body).toHaveAttribute('data-modal-scroll-lock', 'true');
  fireEvent.change(screen.getByRole('textbox', { name: '派发草稿' }), { target: { value: '修改后的草稿' } });
  view.rerender(form(false, true)); expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  expect(document.querySelector('[role="dialog"]')).toBeNull(); expect(document.body).not.toHaveAttribute('data-modal-scroll-lock'); expect(document.body.style.overflow).toBe('auto');
  fireEvent.keyDown(document, { key: 'Escape' }); expect(close).not.toHaveBeenCalled();
  view.rerender(form(true, true)); expect(screen.getByRole('textbox', { name: '派发草稿' })).toHaveValue('修改后的草稿'); expect(screen.getByRole('textbox', { name: '派发草稿' })).toHaveFocus();
  expect(document.body).toHaveAttribute('data-modal-scroll-lock', 'true'); view.rerender(form(true, false)); expect(document.body).toHaveAttribute('data-modal-scroll-lock', 'true');
  view.unmount(); expect(document.body).not.toHaveAttribute('data-modal-scroll-lock'); expect(document.body.style.overflow).toBe('auto'); expect(opener).toHaveFocus(); opener.remove(); document.body.style.overflow = '';
});

describe('anchored choices using the shared dialog', () => {
  it('keeps its title as the accessible name with subtitle and header actions', () => {
    const refresh = vi.fn(); const close = vi.fn();
    render(<Modal title="项目资料" subtitle="主要对话 · 4 份资料" actions={<button onClick={refresh}>刷新资料</button>} onClose={close}><button>阅读资料</button></Modal>);
    expect(screen.getByRole('dialog', { name: '项目资料' })).toBeVisible();
    expect(screen.getByText('主要对话 · 4 份资料')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '刷新资料' })); expect(refresh).toHaveBeenCalledOnce();
    fireEvent.keyDown(document, { key: 'Escape' }); expect(close).toHaveBeenCalledOnce();
  });
  it('keeps the old outside-click contract for ordinary dialogs and honors unresolved writes', () => {
    const close = vi.fn(); const { rerender } = render(<Modal title="普通设置" onClose={close}><input aria-label="名称"/></Modal>);
    fireEvent.mouseDown(screen.getByRole('dialog').parentElement!); expect(close).not.toHaveBeenCalled();
    rerender(<Modal title="普通设置" onClose={close} anchor={document.body} closeDisabled><input aria-label="名称"/></Modal>);
    fireEvent.mouseDown(screen.getByRole('dialog').parentElement!); fireEvent.keyDown(document, { key: 'Escape' }); expect(close).not.toHaveBeenCalled();
    rerender(<Modal title="普通设置" onClose={close} anchor={document.body}><input aria-label="名称"/></Modal>);
    fireEvent.mouseDown(screen.getByRole('dialog').parentElement!); expect(close).toHaveBeenCalledOnce();
  });
  it('places a menu above a bottom trigger, clamps its horizontal edge and restores focus', () => {
    vi.stubGlobal('innerWidth', 1280); vi.stubGlobal('innerHeight', 800);
    const disconnect = vi.fn(); vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() { disconnect(); } });
    const anchor = document.createElement('button'); anchor.textContent = '选择模型'; document.body.append(anchor); anchor.focus();
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return (this === anchor ? { left: 1100, top: 720, right: 1200, bottom: 760, width: 100, height: 40 } : { left: 0, top: 0, right: 420, bottom: 360, width: 420, height: 360 }) as DOMRect;
    });
    const { unmount, rerender } = render(<Modal title="选择模型" anchor={anchor} onClose={vi.fn()}><input aria-label="模型名称" data-autofocus/></Modal>);
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveAttribute('data-anchor-slot', '1');
    expect(dialog).toHaveAttribute('data-anchor-side', 'above');
    expect(dialog).toHaveAttribute('data-anchor-align', 'end');
    expect(dialog).toHaveAttribute('data-anchor-max-h', '680');
    expect(anchor).toHaveAttribute('data-modal-anchor', '1');
    expect(screen.getByRole('textbox')).toHaveFocus();
    rerender(<Modal title="选择模型" onClose={vi.fn()}><input aria-label="模型名称" data-autofocus/></Modal>);
    expect(screen.getByRole('dialog')).not.toHaveAttribute('data-anchor-slot');
    expect(screen.getByRole('dialog')).not.toHaveAttribute('data-anchor-side');
    expect(anchor).not.toHaveAttribute('data-modal-anchor');
    unmount(); expect(disconnect).toHaveBeenCalled(); expect(anchor).toHaveFocus(); anchor.remove();
  });
  it('uses a sheet rather than desktop placement at a narrow viewport', () => {
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true, addEventListener() {}, removeEventListener() {} } as unknown as MediaQueryList);
    render(<Modal title="选择模型" anchor={document.body} onClose={vi.fn()}><input aria-label="模型名称"/></Modal>);
    const dialog = screen.getByRole('dialog');
    expect(dialog).not.toHaveAttribute('data-anchor-slot');
    expect(dialog).not.toHaveAttribute('data-anchor-side');
    expect(dialog).toHaveAttribute('aria-modal', 'true');
  });
  it('lets a long choice list use the desktop height when neither side of its trigger can fit it', () => {
    vi.stubGlobal('innerWidth', 1280); vi.stubGlobal('innerHeight', 720);
    vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
    const anchor = document.createElement('button'); document.body.append(anchor); anchor.focus();
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      return new DOMRect(this === anchor ? 364 : 0, this === anchor ? 269 : 0, this === anchor ? 552 : 380, this === anchor ? 56 : 534);
    });
    const { unmount } = render(<Modal title="Agent 目录" anchor={anchor} anchorMinHeight={520} onClose={vi.fn()}><input aria-label="搜索 Agent" data-autofocus/><button>第六项</button></Modal>);
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveAttribute('data-anchor-slot', '1');
    expect(dialog).toHaveAttribute('data-anchor-side', 'overlap');
    expect(dialog).toHaveAttribute('data-anchor-align', 'start');
    expect(dialog).toHaveAttribute('data-anchor-max-h', 'full');
    expect(screen.getByRole('textbox')).toHaveFocus(); screen.getByRole('button', { name: '第六项' }).focus(); fireEvent.keyDown(document, { key: 'Tab' }); expect(screen.getByRole('button', { name: '关闭对话框' })).toHaveFocus();
    unmount(); expect(anchor).toHaveFocus(); anchor.remove();
  });
  it('bounds a tall choice list in a shorter desktop viewport and keeps narrow-screen sheet placement', () => {
    vi.stubGlobal('innerWidth', 900); vi.stubGlobal('innerHeight', 420);
    vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
    const anchor = document.createElement('button'); document.body.append(anchor);
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) { return this === anchor ? new DOMRect(750, 190, 100, 56) : new DOMRect(0, 0, 380, 534); });
    const { unmount, rerender } = render(<Modal title="Agent 目录" anchor={anchor} anchorMinHeight={520} onClose={vi.fn()}><input aria-label="搜索 Agent"/></Modal>);
    const dialog = screen.getByRole('dialog');
    expect(dialog).toHaveAttribute('data-anchor-slot', '1');
    expect(dialog).toHaveAttribute('data-anchor-side', 'overlap');
    expect(dialog).toHaveAttribute('data-anchor-align', 'end');
    expect(dialog).toHaveAttribute('data-anchor-max-h', 'full');
    vi.spyOn(window, 'matchMedia').mockReturnValue({ matches: true } as MediaQueryList); fireEvent(window, new Event('resize'));
    expect(screen.getByRole('dialog')).not.toHaveAttribute('data-anchor-side');
    expect(screen.getByRole('dialog')).not.toHaveAttribute('data-anchor-max-h');
    rerender(<Modal title="Agent 目录" anchor={anchor} onClose={vi.fn()}><input aria-label="搜索 Agent"/></Modal>);
    expect(screen.getByRole('dialog')).not.toHaveAttribute('data-anchor-side'); unmount(); anchor.remove();
  });
});
