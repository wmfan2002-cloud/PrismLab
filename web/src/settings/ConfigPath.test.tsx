import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ConfigPath } from './ConfigPath';

describe('native configuration paths', () => {
  it('shows the file name, expands the complete path and copies it without truncation', async () => {
    const copy = vi.fn().mockResolvedValue(undefined); Object.defineProperty(navigator, 'clipboard', { value: { writeText: copy }, configurable: true });
    const path = 'C:\\users\\researcher\\a-very-long-project-directory\\.claude\\settings.json';
    render(<ConfigPath path={path}/>);
    expect(screen.getByText('settings.json')).toBeVisible();
    const toggle = screen.getByRole('button', { name: '查看完整路径' }); fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true'); expect(screen.getByText(path)).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: '复制完整路径' }));
    expect(await screen.findByRole('status')).toHaveTextContent('已复制完整路径'); expect(copy).toHaveBeenCalledWith(path);
  });
  it('keeps the full path available when the clipboard fails, and resets feedback for another target', async () => {
    Object.defineProperty(navigator, 'clipboard', { value: { writeText: vi.fn().mockRejectedValue(new Error('denied')) }, configurable: true });
    const view = render(<ConfigPath path="/home/researcher/.codex/config.toml"/>);
    fireEvent.click(screen.getByRole('button', { name: '复制完整路径' }));
    expect(await screen.findByRole('status')).toHaveTextContent('请选择完整路径复制');
    expect(screen.getByText('/home/researcher/.codex/config.toml')).toBeVisible();
    view.rerender(<ConfigPath path="C:\\Lab\\settings.json"/>);
    expect(screen.queryByRole('status')).not.toBeInTheDocument(); expect(screen.getByRole('button', { name: '查看完整路径' })).toHaveAttribute('aria-expanded', 'false');
  });
});
