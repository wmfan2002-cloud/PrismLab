import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from '../api';
import { instances, project } from '../test/chatFixtures';
import CoordinatorWakeupCard from './CoordinatorWakeupCard';
import CoordinatorWakeupSwitch from './CoordinatorWakeupSwitch';

describe('CoordinatorWakeupSwitch', () => {
  it('switches between auto and confirm wakeup modes via click and keyboard without inline styles', async () => {
    const api = new ApiClient('key');
    const initial = project({ coordinator: { instance_id: 'codex-one', session_id: null }, coordinator_wakeup_mode: 'auto' });
    const nextConfirm = { ...initial, version: '2', coordinator_wakeup_mode: 'confirm' as const };
    const wakeup = vi.spyOn(api, 'coordinatorWakeup').mockResolvedValue(nextConfirm);
    const onUpdated = vi.fn();

    const { container, rerender } = render(
      <CoordinatorWakeupSwitch api={api} project={initial} connected onUpdated={onUpdated}/>,
    );

    const autoBtn = screen.getByRole('radio', { name: '自动回流唤醒主控' });
    const confirmBtn = screen.getByRole('radio', { name: '主控自动唤醒前先询问' });
    expect(autoBtn).toHaveAttribute('aria-checked', 'true');
    expect(confirmBtn).toHaveAttribute('aria-checked', 'false');
    expect(container.querySelector('[style]')).toBeNull();

    fireEvent.click(confirmBtn);
    await waitFor(() => expect(onUpdated).toHaveBeenCalledWith(nextConfirm));
    expect(wakeup).toHaveBeenCalledWith('project-research', {
      action: 'set_mode',
      command_id: expect.any(String),
      mode: 'confirm',
    });

    rerender(
      <CoordinatorWakeupSwitch
        api={api}
        project={{
          ...nextConfirm,
          pending_coordinator_wakeup: {
            max_sequence: 12,
            count: 1,
            items: [{ message_id: 'fb-12', sequence: 12, instance_id: 'claude-one', task_id: 'task-1', run_id: 'run-1', kind: 'submitted', summary: '已完成分析' }],
          },
        }}
        connected
        onUpdated={onUpdated}
      />,
    );
    expect(container.querySelector('.composer-wakeup-dot')).not.toBeNull();
    expect(container.querySelector('[style]')).toBeNull();
  });
});

describe('CoordinatorWakeupCard', () => {
  it('sends, dismisses, or switches back to auto cleanly for pending automatic returns', async () => {
    const api = new ApiClient('key');
    const pending = {
      max_sequence: 24,
      count: 2,
      items: [
        { message_id: 'fb-23', sequence: 23, instance_id: 'claude-one', task_id: 'task-1', run_id: 'run-1', kind: 'submitted', summary: '已输出实验复核报告' },
        { message_id: 'fb-24', sequence: 24, instance_id: 'codex-one', task_id: 'task-2', run_id: 'run-2', kind: 'failed', summary: '执行异常退出（修订 1）' },
      ],
    };
    const initial = project({ coordinator_wakeup_mode: 'confirm', pending_coordinator_wakeup: pending });
    const cleared = { ...initial, version: '2', pending_coordinator_wakeup: null };
    const wakeup = vi.spyOn(api, 'coordinatorWakeup').mockResolvedValue(cleared);
    const onUpdated = vi.fn();

    const { container } = render(
      <CoordinatorWakeupCard api={api} project={initial} pending={pending} instances={instances} connected onUpdated={onUpdated}/>,
    );

    expect(screen.getByText('待确认唤醒主控')).toBeVisible();
    expect(screen.getByText('2 条回流')).toBeVisible();
    expect(screen.getByText('已输出实验复核报告')).toBeVisible();
    expect(container.querySelector('[style]')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '暂不唤醒' }));
    await waitFor(() => expect(wakeup).toHaveBeenCalledWith('project-research', {
      action: 'dismiss',
      command_id: expect.any(String),
      up_to_sequence: 24,
    }));

    fireEvent.click(screen.getByRole('button', { name: '发送给主控' }));
    await waitFor(() => expect(wakeup).toHaveBeenCalledWith('project-research', {
      action: 'send',
      command_id: expect.any(String),
      up_to_sequence: 24,
    }));

    fireEvent.click(screen.getByRole('button', { name: '切回自动' }));
    await waitFor(() => expect(wakeup).toHaveBeenCalledWith('project-research', {
      action: 'set_mode',
      command_id: expect.any(String),
      mode: 'auto',
    }));
  });
});
