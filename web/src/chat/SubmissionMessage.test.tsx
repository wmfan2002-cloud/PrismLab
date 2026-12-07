import { render, screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { structuredMessages } from '../test/structuredMessages';
import SubmissionMessage, { submissionMessage } from './SubmissionMessage';

const record = structuredMessages.find(item => item.kind === 'submission')!;
describe('structured executor results', () => {
  it('preserves submitted fields and distinguishes a saved submission awaiting evidence', () => {
    const value = submissionMessage(record)!;
    expect(value).toMatchObject({ revision: 1, applied: true, artifacts: ['synthetic-qa-notes.md'] });
    const { container } = render(<SubmissionMessage submission={{ ...value, applied: false, summary: '<script>literal</script>' }}/>);
    expect(screen.getByText('提交已保存 · 等待运行证据')).toBeVisible();
    expect(container.querySelector('script')).toBeNull();
    const detail = screen.getByRole('region', { name: '提交结果 · r1' });
    expect(within(detail).getByText('<script>literal</script>')).toBeVisible();
    expect(within(detail).getByText('synthetic-qa-notes.md')).toBeVisible();
    expect(screen.queryByText('任务已完成')).not.toBeInTheDocument();
  });
  it('does not infer completion or checks from empty result lists', () => {
    render(<SubmissionMessage submission={{ summary: '记录结果', revision: 2, applied: true, artifacts: [], checks: [], remaining_work: [] }}/>);
    const detail = screen.getByRole('region', { name: '提交结果 · r2' });
    expect(detail).toBeVisible();
    expect(within(detail).getByText('记录结果')).toBeVisible();
    expect(screen.getByText('r2')).toBeVisible();
    expect(screen.queryByText('提交已保存 · 等待运行证据')).not.toBeInTheDocument();
    expect(screen.queryByText('检查')).not.toBeInTheDocument(); expect(screen.queryByText('全部完成')).not.toBeInTheDocument();
  });
  it.each([
    { author: 'user' as const }, { kind: 'text' as const }, { display_text: null }, { text: 'not-json' }, { text: '[]' }, { text: 'null' },
    { text: JSON.stringify({ ...JSON.parse(record.text), revision: 0 }) },
    { text: JSON.stringify({ ...JSON.parse(record.text), checks: [3] }) },
    { text: JSON.stringify({ ...JSON.parse(record.text), future_field: true }) },
  ])('leaves an unrecognized record to the existing text presentation: %j', change => {
    expect(submissionMessage({ ...record, ...change })).toBeNull();
  });
});
