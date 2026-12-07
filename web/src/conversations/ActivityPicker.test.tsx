import { fireEvent, render, screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import ActivityPicker, { ACTIVITIES } from './ActivityPicker';

describe('editable activity starting points', () => {
  it('offers eight independent starts and a blank task, with no fixed runtime or stage progression', () => {
    const onSelect = vi.fn(); render(<ActivityPicker onSelect={onSelect} onClose={vi.fn()}/>);
    expect(ACTIVITIES).toHaveLength(8);
    for (const activity of ACTIVITIES) expect(screen.getByRole('button', { name: new RegExp(activity.name) })).toBeVisible();
    expect(screen.getByText('找清值得解决的问题和关键未知项')).toBeVisible();
    fireEvent.click(screen.getByRole('button', { name: /写作与修订/ }));
    const value = onSelect.mock.calls[0][0]; expect(value.goal).toBe(''); expect(value.deliverables).toContain('稿件新版本');
    expect(value).not.toHaveProperty('instance_id'); expect(value).not.toHaveProperty('depends_on');
    value.deliverables.push('自由追加'); expect(ACTIVITIES.find(item => item.id === 'writing')!.requirements.deliverables).not.toContain('自由追加');
    fireEvent.click(screen.getByRole('button', { name: '空白任务' }));
    expect(onSelect).toHaveBeenLastCalledWith({ goal: '', work_scope: '', deliverables: [], acceptance_criteria: [] });
  });
});
