import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { Modal, Prism, RequirementView, StatusBadge, errorText, splitLines } from './ui';
import { requirements } from './test/fixtures';

describe('accessible shared UI', () => {
  it('renders requirements as ordinary text, including hostile text and duplicate list values', () => {
    const hostile = '<img src=x onerror=alert(1)>';
    const { container } = render(<><Prism/><Prism small/><StatusBadge status="running"/><RequirementView value={{ ...requirements, goal: hostile, deliverables: ['same', 'same'] }}/></>);
    expect(screen.getByText(hostile)).toBeVisible(); expect(container.querySelector('img')).toBeNull(); expect(screen.getAllByText('same')).toHaveLength(2);
    expect(screen.getByText('执行中')).toBeVisible();
    expect(splitLines(' a\r\n\n b ')).toEqual(['a', 'b']); expect(errorText('unknown', 'original')).toBe('original');
  });
  it('focuses a labeled modal, traps Tab, handles Escape, and restores focus', async () => {
    const user = userEvent.setup(); const close = vi.fn();
    const trigger = document.createElement('button'); document.body.append(trigger); trigger.focus();
    const { unmount } = render(<Modal title="编辑" onClose={close}><input aria-label="内容" data-autofocus/><button>保存</button></Modal>);
    expect(screen.getByRole('textbox')).toHaveFocus();
    await user.tab(); expect(screen.getByText('保存')).toHaveFocus(); await user.tab(); expect(screen.getByLabelText('关闭对话框')).toHaveFocus();
    await user.tab({ shift: true }); expect(screen.getByText('保存')).toHaveFocus();
    await user.keyboard('{Escape}'); expect(close).toHaveBeenCalledTimes(1);
    unmount(); expect(trigger).toHaveFocus(); trigger.remove();
  });
  it('does not dismiss an unresolved request with Escape and handles no focusable controls', () => {
    const close = vi.fn(); render(<Modal title="保存中" onClose={close} closeDisabled><p>等待回执</p></Modal>);
    fireEvent.keyDown(document, { key: 'Escape' }); expect(close).not.toHaveBeenCalled();
    fireEvent.keyDown(document, { key: 'Tab' }); expect(screen.getByRole('dialog')).toHaveFocus();
  });
});
