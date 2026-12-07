import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import CoordinatorStatus from './CoordinatorStatus';
import type { CoordinatorProcess } from './types';

const process: CoordinatorProcess = { state: 'running', session_id: 'session', native_confirmed: true, reason: null };

describe('conversation header status', () => {
  it('shows the conversation fact without repeating the native process line until requested', () => {
    render(<CoordinatorStatus label="等待问题答复" process={process}/>);
    expect(screen.getByText('等待问题答复')).toBeVisible();
    expect(screen.getByText('主控执行中')).not.toBeVisible();
    fireEvent.click(screen.getByLabelText('查看主控状态：等待问题答复'));
    expect(screen.getByText('主控执行中')).toBeVisible();
  });
  it('keeps warning status visible in the header and reveals the actionable process reason on demand', () => {
    render(<CoordinatorStatus label="运行待核对" explain process={{ ...process, state: 'needs_attention', reason: '旧进程退出尚未确认' }}/>);
    const statusBadge = screen.getByText('运行待核对');
    expect(statusBadge).toBeVisible();
    expect(statusBadge).toHaveAttribute('role', 'status');
    expect(statusBadge).toHaveAttribute('data-tone', 'warning');
    expect(screen.getByText('主控进程待核对 · 旧进程退出尚未确认')).not.toBeVisible();
    fireEvent.click(screen.getByLabelText('查看主控状态：运行待核对'));
    expect(screen.getByText('主控进程待核对 · 旧进程退出尚未确认')).toBeVisible();
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });
  it('does not invent a native process while metadata is absent', () => {
    const { rerender } = render(<CoordinatorStatus label="输入已保存 · 等待原生确认"/>);
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    rerender(<CoordinatorStatus label="输入已保存 · 等待原生确认" compact={false}/>);
    expect(screen.getByRole('status')).toHaveTextContent('输入已保存 · 等待原生确认');
    expect(screen.queryByText('原生进程')).not.toBeInTheDocument();
    rerender(<CoordinatorStatus label="输入结果尚未确认"/>);
    expect(screen.getByRole('status')).toHaveTextContent('输入结果尚未确认');
    expect(screen.getByRole('status')).toHaveAttribute('data-tone', 'warning');
    expect(screen.queryByText('原生进程')).not.toBeInTheDocument();
  });
});
