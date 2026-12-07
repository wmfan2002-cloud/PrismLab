import { useState } from 'react';
import { fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ChatLayout } from '../chat/ChatLayout';

afterEach(() => { vi.restoreAllMocks(); window.localStorage.clear(); });

function Layout() {
  const [open, setOpen] = useState(true); const [draft, setDraft] = useState('尚未发送的草稿');
  return <ChatLayout title="方法探索" conversation={<p>已有对话正文</p>} composer={<textarea aria-label="对话草稿" value={draft} onChange={event => setDraft(event.target.value)}/>} collaboration={<p>协作任务</p>} collaborationOpen={open} onToggleCollaboration={() => setOpen(value => !value)} material={<div className="material-dock-reading" tabIndex={0} aria-label="资料阅读区">准确版本的成果</div>} sideView="material" onSideView={vi.fn()}/>;
}
function measuredWidth(initial: number) {
  const measurement = { width: initial };
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const width = this.classList?.contains('collaboration-sidebar') ? 0 : measurement.width;
    return { width, right: width, left: 0, top: 0, bottom: 800, height: 800, x: 0, y: 0, toJSON() {} };
  });
  return measurement;
}

describe('material reading layout', () => {
  it('resizes with keyboard and pointer without taking the chat below its readable width', () => {
    measuredWidth(1200); const { container } = render(<Layout/>);
    const divider = screen.getByRole('separator', { name: '调整右栏宽度' }); expect(divider).toHaveAttribute('aria-valuenow', '400');
    fireEvent.keyDown(divider, { key: 'ArrowLeft' }); expect(divider).toHaveAttribute('aria-valuenow', '420');
    fireEvent.keyDown(divider, { key: 'ArrowRight' }); expect(divider).toHaveAttribute('aria-valuenow', '400');
    fireEvent.keyDown(divider, { key: 'End' }); expect(divider).toHaveAttribute('aria-valuenow', '860');
    fireEvent.keyDown(divider, { key: 'ArrowLeft' }); expect(divider).toHaveAttribute('aria-valuenow', '860');
    fireEvent.keyDown(divider, { key: 'Home' }); expect(divider).toHaveAttribute('aria-valuenow', '280');
    Object.assign(divider, { setPointerCapture: vi.fn(), hasPointerCapture: () => true, releasePointerCapture: vi.fn() });
    const pointer = (name: string, x: number) => { const event = new MouseEvent(name, { bubbles: true, button: 0, clientX: x }); Object.defineProperty(event, 'pointerId', { value: 1 }); fireEvent(divider, event); };
    pointer('pointerdown', 840); pointer('pointermove', 700); expect(divider).toHaveAttribute('aria-valuenow', '420'); pointer('pointermove', 100); expect(divider).toHaveAttribute('aria-valuenow', '860'); pointer('pointerup', 100);
    fireEvent.doubleClick(divider); expect(divider).toHaveAttribute('aria-valuenow', '400'); expect(container.querySelector('.chat-workspace')).toHaveAttribute('data-pane-size', '400');
  });
  it('enlarges and restores the same mounted content and ordinary chat draft', () => {
    measuredWidth(1200); render(<Layout/>);
    const draft = screen.getByLabelText('对话草稿'); const reader = screen.getByLabelText('资料阅读区'); reader.scrollTop = 185;
    fireEvent.click(screen.getByRole('button', { name: '放大阅读' })); expect(draft).not.toBeVisible(); expect(reader).toHaveFocus(); expect(reader.scrollTop).toBe(185);
    fireEvent.keyDown(reader, { key: 'Escape' }); expect(draft).toBeVisible(); expect(draft).toHaveValue('尚未发送的草稿'); expect(screen.getByLabelText('资料阅读区')).toBe(reader);
    fireEvent.click(screen.getByRole('button', { name: '放大阅读' })); fireEvent.click(screen.getByRole('button', { name: '恢复并排阅读' })); expect(draft).toBeVisible(); expect(screen.getByRole('separator')).toBeVisible();
  });
  it('switches a narrow actual content area to one reading panel with a return path', () => {
    const width = measuredWidth(1200); render(<Layout/>); const draft = screen.getByLabelText('对话草稿');
    width.width = 790; fireEvent(window, new Event('resize'));
    expect(screen.queryByRole('separator')).not.toBeInTheDocument(); expect(draft).not.toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '返回对话' })); expect(draft).toBeVisible(); expect(draft).toHaveValue('尚未发送的草稿');
    expect(screen.getByLabelText('资料阅读区')).not.toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '打开右栏' })); expect(screen.getByLabelText('资料阅读区')).toBeVisible();
    width.width = 1200; fireEvent(window, new Event('resize')); expect(draft).toBeVisible(); expect(screen.getByRole('separator')).toBeVisible();
  });
});
